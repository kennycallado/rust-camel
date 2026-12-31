//! Camel Container Component
//!
//! This component provides integration with Docker containers, allowing Camel routes
//! to manage container lifecycle (create, start, stop, remove) and consume container events.

pub mod bundle;
pub mod health;

pub use bundle::ContainerBundle;
pub use health::ContainerHealthCheck;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use async_trait::async_trait;
use bollard::Docker;
use bollard::models::{
    ContainerCreateBody, NetworkConnectRequest, NetworkCreateRequest, NetworkDisconnectRequest,
};
use bollard::query_parameters::{
    CreateContainerOptions, CreateImageOptions, EventsOptions, ListContainersOptions,
    ListImagesOptions, ListNetworksOptions, LogsOptions, RemoveContainerOptions,
    StartContainerOptions,
};
use bollard::service::{HostConfig, PortBinding};
use camel_component_api::parse_uri;
use camel_component_api::retry_async_cancelable;
use camel_component_api::{
    Body, BoxProcessor, CamelError, ComponentMetadata, Exchange, Message, NetworkRetryPolicy,
    UriOption,
};
use camel_component_api::{
    Component, Consumer, ConsumerContext, Endpoint, ProducerContext, RuntimeObservability,
    UriConfig,
};
use tower::Service;

/// Global tracker for containers created by this component.
/// Used for cleanup on shutdown (especially important for hot-reload scenarios).
static CONTAINER_TRACKER: once_cell::sync::Lazy<Arc<Mutex<HashSet<String>>>> =
    once_cell::sync::Lazy::new(|| Arc::new(Mutex::new(HashSet::new())));

/// Registers a container ID for tracking (will be cleaned up on shutdown).
fn track_container(id: String) {
    if let Ok(mut tracker) = CONTAINER_TRACKER.lock() {
        tracker.insert(id);
    }
}

/// Removes a container ID from tracking (when it's been removed naturally).
fn untrack_container(id: &str) {
    if let Ok(mut tracker) = CONTAINER_TRACKER.lock() {
        tracker.remove(id);
    }
}

/// Validates a Docker host string, accepting `unix://`, `npipe://`, or
/// schemeless paths. Returns the host as-is on success.
fn validate_docker_host(host: &str) -> Result<&str, CamelError> {
    if host.starts_with("unix://") || host.starts_with("npipe://") {
        return Ok(host);
    }
    if host.contains("://") {
        return Err(CamelError::ProcessorError(format!(
            "Unsupported Docker host scheme: {} (only unix:// and npipe:// are supported)",
            host
        )));
    }
    Ok(host)
}

/// Creates a Docker client connection, optionally using a custom host.
///
/// When `docker_host` is `Some`, validates the scheme (accepts `unix://`,
/// `npipe://`, or schemeless paths) and connects via the given socket.  When
/// `None`, connects using Docker's local-defaults resolution.
fn connect_docker_from_host(docker_host: Option<&str>) -> Result<Docker, CamelError> {
    match docker_host {
        Some(host) => {
            validate_docker_host(host)?;
            Docker::connect_with_socket(
                host,
                DOCKER_CONNECT_TIMEOUT_SECS,
                bollard::API_DEFAULT_VERSION,
            )
            .map_err(|e| {
                CamelError::ProcessorError(format!("Failed to connect to docker daemon: {}", e))
            })
        }
        None => Docker::connect_with_local_defaults().map_err(|e| {
            CamelError::ProcessorError(format!("Failed to connect to docker daemon: {}", e))
        }),
    }
}

/// Cleans up all tracked containers. Call this on application shutdown.
///
/// `docker_host` allows cleanup to use a non-default Docker socket (e.g. for
/// hot-reload scenarios where the host was configured).  Pass `None` to use
/// Docker's local defaults.
pub async fn cleanup_tracked_containers(docker_host: Option<&str>) {
    let ids: Vec<String> = {
        match CONTAINER_TRACKER.lock() {
            Ok(tracker) => tracker.iter().cloned().collect(),
            Err(_) => return,
        }
    };

    if ids.is_empty() {
        return;
    }

    tracing::info!("Cleaning up {} tracked container(s)", ids.len());

    let docker = match connect_docker_from_host(docker_host) {
        Ok(d) => d,
        Err(e) => {
            // log-policy: system-broken
            tracing::error!("Failed to connect to Docker for cleanup: {}", e);
            return;
        }
    };

    for id in ids {
        match docker
            .remove_container(
                &id,
                Some(RemoveContainerOptions {
                    force: true,
                    ..Default::default()
                }),
            )
            .await
        {
            Ok(_) => {
                tracing::debug!("Cleaned up container {}", id);
                untrack_container(&id);
            }
            Err(e) => {
                tracing::warn!("Failed to cleanup container {}: {}", id, e);
            }
        }
    }
}

// Header constants for container operations

/// Timeout (seconds) for connecting to the Docker daemon.
const DOCKER_CONNECT_TIMEOUT_SECS: u64 = 120;

/// Header key for specifying the container action (e.g., "list", "run", "start", "stop", "remove").
pub const HEADER_ACTION: &str = "CamelContainerAction";

/// Header key for specifying the container image to use for "run" operations.
pub const HEADER_IMAGE: &str = "CamelContainerImage";

/// Header key for specifying or receiving the container ID.
pub const HEADER_CONTAINER_ID: &str = "CamelContainerId";

/// Header key for the log stream type (stdout or stderr).
pub const HEADER_LOG_STREAM: &str = "CamelContainerLogStream";

/// Header key for the log timestamp.
pub const HEADER_LOG_TIMESTAMP: &str = "CamelContainerLogTimestamp";

/// Header key for specifying the container name for "run" operations.
pub const HEADER_CONTAINER_NAME: &str = "CamelContainerName";

/// Header key for the result status of a container operation (e.g., "success").
pub const HEADER_ACTION_RESULT: &str = "CamelContainerActionResult";

/// Header key for specifying the command to execute in a container.
pub const HEADER_CMD: &str = "CamelContainerCmd";

/// Header key for specifying the network name for network operations.
pub const HEADER_NETWORK: &str = "CamelContainerNetwork";

/// Header key for the exit code of an exec operation.
pub const HEADER_EXIT_CODE: &str = "CamelContainerExitCode";

/// Header key for specifying volume mounts.
pub const HEADER_VOLUMES: &str = "CamelContainerVolumes";

/// Header key for the exec instance ID.
pub const HEADER_EXEC_ID: &str = "CamelContainerExecId";

const GATED_HEADER_OVERRIDES: [&str; 7] = [
    HEADER_ACTION,
    HEADER_IMAGE,
    HEADER_VOLUMES,
    HEADER_CMD,
    HEADER_CONTAINER_ID,
    HEADER_NETWORK,
    HEADER_CONTAINER_NAME,
];

// ---------------------------------------------------------------------------
// ContainerGlobalConfig
// ---------------------------------------------------------------------------

/// Per-component reconnect default: unlimited retries (max_attempts=0)
/// with a fixed 5s delay, preserving the old infinite-reconnect behavior.
/// Operators can opt into bounded retry via TOML `[reconnect]`.
fn container_reconnect_default() -> NetworkRetryPolicy {
    NetworkRetryPolicy {
        enabled: true,
        max_attempts: 0, // unlimited
        initial_delay: std::time::Duration::from_secs(5),
        multiplier: 1.0, // fixed delay (old behavior was no backoff)
        max_delay: std::time::Duration::from_secs(5),
        jitter_factor: 0.0,
        max_attempts_absolute: None,
    }
}

/// Global configuration for Container component.
/// Supports serde deserialization with defaults and builder methods.
/// These are the fallback defaults when URI params are not set.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct ContainerGlobalConfig {
    /// The Docker host URL (default: "unix:///var/run/docker.sock").
    pub docker_host: String,
    /// Reconnection policy for events/logs consumers (default: unlimited, 5s fixed delay).
    #[serde(default = "container_reconnect_default")]
    pub reconnect: NetworkRetryPolicy,
}

impl Default for ContainerGlobalConfig {
    fn default() -> Self {
        Self {
            docker_host: "unix:///var/run/docker.sock".to_string(),
            reconnect: container_reconnect_default(),
        }
    }
}

impl ContainerGlobalConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_docker_host(mut self, v: impl Into<String>) -> Self {
        self.docker_host = v.into();
        self
    }
}

// ---------------------------------------------------------------------------
// ContainerConfig (endpoint configuration)
// ---------------------------------------------------------------------------

/// Configuration for the container component endpoint.
///
/// This struct holds the parsed URI configuration including the operation type,
/// optional container image, and Docker host connection details.
#[derive(Debug, Clone)]
pub struct ContainerConfig {
    /// The operation to perform (e.g., "list", "run", "start", "stop", "remove", "events").
    pub operation: String,
    /// The container image to use for "run" operations (can be overridden via header).
    pub image: Option<String>,
    /// The container name to use for "run" operations (can be overridden via header).
    pub name: Option<String>,
    /// The Docker host URL (defaults to "unix:///var/run/docker.sock").
    pub host: Option<String>,
    /// Command to run in the container (e.g., "sleep 30").
    pub cmd: Option<String>,
    /// Port mappings in format "hostPort:containerPort" (e.g., "8080:80,8443:443").
    pub ports: Option<String>,
    /// Environment variables in format "KEY=value,KEY2=value2".
    pub env: Option<String>,
    /// Network mode (e.g., "bridge", "host", "none"). Default: "bridge".
    pub network: Option<String>,
    /// Container ID or name for logs consumer.
    pub container_id: Option<String>,
    /// Follow log output (default: true for consumer).
    pub follow: bool,
    /// Include timestamps in logs (default: false).
    pub timestamps: bool,
    /// Number of lines to show from the end of logs (default: all).
    pub tail: Option<String>,
    /// Automatically pull the image if not present (default: true).
    pub auto_pull: bool,
    /// Automatically remove the container when it exits (default: true).
    pub auto_remove: bool,
    /// Volume mounts in format "host:container:ro" (e.g., "./html:/usr/share/nginx/html:ro").
    pub volumes: Option<String>,
    /// User to run the container or exec command as (e.g., "root").
    pub user: Option<String>,
    /// Working directory inside the container.
    pub workdir: Option<String>,
    /// Whether to detach from the exec process (default: false).
    pub detach: bool,
    /// Network driver for network-create (e.g., "bridge", "overlay").
    pub driver: Option<String>,
    /// Whether to force the operation (default: false).
    pub force: bool,
    /// Allow exchange headers to override endpoint configuration (default: false).
    pub allow_header_overrides: bool,
    /// Normalized absolute host paths allowed as header-sourced bind sources,
    /// parsed from the `allowedBindSources` URI parameter.
    pub allowed_bind_sources: Vec<String>,
    /// Reconnection policy for events/logs consumers (applied from global config).
    pub reconnect: NetworkRetryPolicy,
}

/// Private container for macro-derived `uri_options()` and `metadata()`.
///
/// Mirrors `ContainerConfig`'s URI-parsed fields exactly. `ContainerConfig`
/// holds the public struct with non-URI fields (`reconnect`) appended;
/// metadata delegation targets this inner type.
#[derive(Debug, Clone, UriConfig)]
#[allow(dead_code)]
#[uri_scheme = "container"]
#[uri_config(
    skip_impl,
    metadata(
        scheme = "container",
        description = "Container lifecycle management endpoint",
        producer,
        consumer
    ),
    crate = "camel_component_api"
)]
struct ContainerUriConfig {
    /// The operation to perform (e.g., "list", "run", "start", "stop", "remove", "events").
    pub operation: String,
    /// The container image to use for "run" operations (can be overridden via header).
    #[uri_param(desc = "Container image to use for run operations")]
    pub image: Option<String>,
    /// The container name to use for "run" operations (can be overridden via header).
    #[uri_param(desc = "Container name for run operations")]
    pub name: Option<String>,
    /// The Docker host URL (defaults to "unix:///var/run/docker.sock").
    #[uri_param(desc = "Docker host URL")]
    pub host: Option<String>,
    /// Command to run in the container (e.g., "sleep 30").
    #[uri_param(desc = "Command to run in the container")]
    pub cmd: Option<String>,
    /// Port mappings in format "hostPort:containerPort" (e.g., "8080:80,8443:443").
    #[uri_param(desc = "Port mappings in hostPort:containerPort format")]
    pub ports: Option<String>,
    /// Environment variables in format "KEY=value,KEY2=value2".
    #[uri_param(desc = "Environment variables in KEY=value format")]
    pub env: Option<String>,
    /// Network mode (e.g., "bridge", "host", "none"). Default: "bridge".
    #[uri_param(default = "bridge", desc = "Network mode (bridge, host, none)")]
    pub network: Option<String>,
    /// Container ID or name for logs consumer.
    #[uri_param(name = "containerId", desc = "Container ID or name for logs consumer")]
    pub container_id: Option<String>,
    /// Follow log output (default: true for consumer).
    #[uri_param(default = "true", desc = "Follow log output")]
    pub follow: bool,
    /// Include timestamps in logs (default: false).
    #[uri_param(default = "false", desc = "Include timestamps in logs")]
    pub timestamps: bool,
    /// Number of lines to show from the end of logs (default: all).
    #[uri_param(desc = "Number of lines to show from end of logs")]
    pub tail: Option<String>,
    /// Automatically pull the image if not present (default: true).
    #[uri_param(
        name = "autoPull",
        default = "true",
        desc = "Automatically pull the image if not present"
    )]
    pub auto_pull: bool,
    /// Automatically remove the container when it exits (default: true).
    #[uri_param(
        name = "autoRemove",
        default = "true",
        desc = "Automatically remove container when it exits"
    )]
    pub auto_remove: bool,
    /// Volume mounts in format "host:container:ro" (e.g., "./html:/usr/share/nginx/html:ro").
    #[uri_param(desc = "Volume mounts in host:container:ro format")]
    pub volumes: Option<String>,
    /// User to run the container or exec command as (e.g., "root").
    #[uri_param(desc = "User to run the container or exec command as")]
    pub user: Option<String>,
    /// Working directory inside the container.
    #[uri_param(desc = "Working directory inside the container")]
    pub workdir: Option<String>,
    /// Whether to detach from the exec process (default: false).
    #[uri_param(default = "false", desc = "Whether to detach from the exec process")]
    pub detach: bool,
    /// Network driver for network-create (e.g., "bridge", "overlay").
    #[uri_param(desc = "Network driver for network-create")]
    pub driver: Option<String>,
    /// Whether to force the operation (default: false).
    #[uri_param(default = "false", desc = "Whether to force the operation")]
    pub force: bool,
    /// Allow exchange headers to override endpoint configuration (default: false).
    #[uri_param(
        name = "allowHeaderOverrides",
        default = "false",
        desc = "Allow exchange headers to override endpoint configuration"
    )]
    pub allow_header_overrides: bool,
    /// Comma-separated absolute host paths allowed as header-sourced bind sources.
    #[uri_param(
        name = "allowedBindSources",
        desc = "Comma-separated absolute host paths allowed as header-sourced bind sources"
    )]
    pub allowed_bind_sources: Option<String>,
}

impl ContainerConfig {
    /// Parses a container URI into a `ContainerConfig`.
    ///
    /// # Arguments
    /// * `uri` - The URI to parse (e.g., "container:run?image=alpine")
    ///
    /// # Errors
    /// Returns an error if the URI scheme is not "container".
    pub fn from_uri(uri: &str) -> Result<Self, CamelError> {
        let parts = parse_uri(uri)?;
        if parts.scheme != "container" {
            return Err(CamelError::InvalidUri(format!(
                "expected scheme 'container', got '{}'",
                parts.scheme
            )));
        }

        let image = parts.params.get("image").cloned();
        let name = parts.params.get("name").cloned();
        let cmd = parts.params.get("cmd").cloned();
        let ports = parts.params.get("ports").cloned();
        let env = parts.params.get("env").cloned();
        let network = parts.params.get("network").cloned();
        let container_id = parts.params.get("containerId").cloned();
        let follow = parts
            .params
            .get("follow")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        let timestamps = parts
            .params
            .get("timestamps")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let tail = parts.params.get("tail").cloned();
        let auto_pull = parts
            .params
            .get("autoPull")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        let auto_remove = parts
            .params
            .get("autoRemove")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        // host is only set from URI param; global config defaults are applied later
        let host = parts.params.get("host").cloned();
        let volumes = parts.params.get("volumes").cloned();
        let user = parts.params.get("user").cloned();
        let workdir = parts.params.get("workdir").cloned();
        let detach = parts
            .params
            .get("detach")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let driver = parts.params.get("driver").cloned();
        let force = parts
            .params
            .get("force")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let allow_header_overrides = match parts.params.get("allowHeaderOverrides") {
            Some(value) => parse_strict_bool_param("allowHeaderOverrides", value)?,
            None => false,
        };
        let allowed_bind_sources =
            parse_allowed_bind_sources(parts.params.get("allowedBindSources").map(String::as_str))?;

        Ok(Self {
            operation: parts.path,
            image,
            name,
            host,
            cmd,
            ports,
            env,
            network,
            container_id,
            follow,
            timestamps,
            tail,
            auto_pull,
            auto_remove,
            volumes,
            user,
            workdir,
            detach,
            driver,
            force,
            allow_header_overrides,
            allowed_bind_sources,
            reconnect: NetworkRetryPolicy::default(),
        })
    }

    /// Apply global config defaults to this endpoint config.
    /// Only sets values that are currently `None`.
    fn apply_global_defaults(&mut self, global: &ContainerGlobalConfig) {
        if self.host.is_none() {
            self.host = Some(global.docker_host.clone());
        }
        self.reconnect = global.reconnect.clone();
    }

    #[cfg(test)]
    fn docker_socket_path(&self) -> Result<&str, CamelError> {
        let host = self.host.as_deref().unwrap_or(if cfg!(windows) {
            "npipe:////./pipe/docker_engine"
        } else {
            "unix:///var/run/docker.sock"
        });

        validate_docker_host(host)
    }

    pub fn connect_docker_client(&self) -> Result<Docker, CamelError> {
        connect_docker_from_host(self.host.as_deref())
    }

    /// Connects to the Docker daemon using the configured host.
    ///
    /// This method establishes a Unix socket connection to Docker and verifies
    /// the connection by sending a ping request.
    ///
    /// # Errors
    /// Returns an error if the connection fails or the ping request fails.
    pub async fn connect_docker(&self) -> Result<Docker, CamelError> {
        let docker = self.connect_docker_client()?;
        docker
            .ping()
            .await
            .map_err(|e| CamelError::ProcessorError(format!("Docker ping failed: {}", e)))?;
        Ok(docker)
    }

    #[allow(clippy::type_complexity)]
    fn parse_ports(
        &self,
    ) -> Result<(Vec<String>, HashMap<String, Option<Vec<PortBinding>>>), CamelError> {
        let ports_str = match self.ports.as_ref() {
            Some(s) => s,
            None => return Ok((Vec::new(), HashMap::new())),
        };

        let mut exposed_ports: Vec<String> = Vec::new();
        let mut port_bindings: HashMap<String, Option<Vec<PortBinding>>> = HashMap::new();

        for mapping in ports_str.split(',') {
            let mapping = mapping.trim();
            if mapping.is_empty() {
                continue;
            }

            let (host_port, container_spec) = mapping.split_once(':').ok_or_else(|| {
                CamelError::ProcessorError(format!(
                    "malformed port mapping '{}': expected hostPort:containerPort",
                    mapping
                ))
            })?;

            let (container_port, protocol) = if container_spec.contains('/') {
                let parts: Vec<&str> = container_spec.split('/').collect();
                (parts[0], parts[1])
            } else {
                (container_spec, "tcp")
            };

            let container_key = format!("{}/{}", container_port, protocol);

            exposed_ports.push(container_key.clone());

            port_bindings.insert(
                container_key,
                Some(vec![PortBinding {
                    host_ip: None,
                    host_port: Some(host_port.to_string()),
                }]),
            );
        }

        Ok((exposed_ports, port_bindings))
    }

    fn parse_env(&self) -> Option<Vec<String>> {
        let env_str = self.env.as_ref()?;

        let env_vars: Vec<String> = env_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        if env_vars.is_empty() {
            None
        } else {
            Some(env_vars)
        }
    }

    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    fn parse_volumes(&self) -> Option<(Vec<String>, Vec<String>)> {
        self.volumes.as_deref().and_then(parse_volume_str)
    }

    /// Component metadata for the container scheme, generated by the
    /// `#[derive(UriConfig)]` macro on the private `ContainerUriConfig`.
    pub fn metadata() -> ComponentMetadata {
        ContainerUriConfig::metadata()
    }

    /// Generated URI option definitions for the container scheme, derived
    /// from `#[uri_param]` annotations on `ContainerUriConfig`.
    pub fn uri_options() -> Vec<UriOption> {
        ContainerUriConfig::uri_options()
    }
}

/// Parses a strict boolean URL parameter (`true`/`false`, case-insensitive).
fn parse_strict_bool_param(name: &str, value: &str) -> Result<bool, CamelError> {
    if value.eq_ignore_ascii_case("true") {
        Ok(true)
    } else if value.eq_ignore_ascii_case("false") {
        Ok(false)
    } else {
        Err(CamelError::InvalidUri(format!(
            "{name} must be 'true' or 'false', got '{value}'"
        )))
    }
}

/// Validates an absolute Unix path and normalizes it lexically.
///
/// Rejects relative paths, the root path `/`, and any `..` component.
/// Collapses repeated `/`, drops `.` components, and strips any trailing `/`.
fn normalize_absolute_path(path: &str) -> Result<String, CamelError> {
    if !path.starts_with('/') {
        return Err(CamelError::InvalidUri(format!(
            "invalid bind source '{path}': must be an absolute path"
        )));
    }

    let mut components: Vec<&str> = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => continue,
            ".." => {
                return Err(CamelError::InvalidUri(format!(
                    "invalid bind source '{path}': contains '..' component"
                )));
            }
            c => components.push(c),
        }
    }

    if components.is_empty() {
        return Err(CamelError::InvalidUri(format!(
            "invalid bind source '{path}': root path '/' is not allowed"
        )));
    }

    Ok(format!("/{}", components.join("/")))
}

/// Parses the comma-separated `allowedBindSources` parameter into normalized
/// absolute paths. Empty entries are skipped.
fn parse_allowed_bind_sources(raw: Option<&str>) -> Result<Vec<String>, CamelError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };

    let mut sources = Vec::new();
    for entry in raw.split(',').map(str::trim) {
        if entry.is_empty() {
            continue;
        }
        match normalize_absolute_path(entry) {
            Ok(normalized) => sources.push(normalized),
            Err(CamelError::InvalidUri(reason)) => {
                return Err(CamelError::InvalidUri(format!(
                    "allowedBindSources entry '{entry}': {reason}"
                )));
            }
            Err(e) => return Err(e),
        }
    }

    Ok(sources)
}

/// Parses a volume specification string into bind mounts and anonymous volumes.
///
/// Format: `host:container:ro|rw` for bind mounts, `path` for anonymous volumes,
/// `path:ro|rw` for anonymous volumes with mode, or `name:container` for named volumes.
#[allow(clippy::type_complexity)]
fn parse_volume_str(volumes_str: &str) -> Option<(Vec<String>, Vec<String>)> {
    let mut binds: Vec<String> = Vec::new();
    let mut anonymous_volumes: Vec<String> = Vec::new();

    for entry in volumes_str.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }

        let segments: Vec<&str> = entry.split(':').collect();

        match segments.len() {
            3 => {
                let source = segments[0];
                let target = segments[1];
                let mode = segments[2];
                if mode != "ro" && mode != "rw" {
                    continue;
                }
                binds.push(format!("{}:{}:{}", source, target, mode));
            }
            2 => {
                let a = segments[0];
                let b = segments[1];
                if b == "ro" || b == "rw" {
                    anonymous_volumes.push(a.to_string());
                } else {
                    binds.push(format!("{}:{}", a, b));
                }
            }
            1 => {
                anonymous_volumes.push(segments[0].to_string());
            }
            _ => continue,
        }
    }

    if binds.is_empty() && anonymous_volumes.is_empty() {
        None
    } else {
        Some((binds, anonymous_volumes))
    }
}

/// Returns true when `source` matches Docker's volume-name rule: at least two
/// characters, first byte ASCII alphanumeric, remaining bytes ASCII
/// alphanumeric or `_`, `.`, `-`, and not exactly `..`.
fn is_valid_volume_name(source: &str) -> bool {
    if source.len() < 2 || source == ".." {
        return false;
    }
    let bytes = source.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Derives the header-volume rejection reason directly from the bind source,
/// returning `None` when the source is eligible for normalization.
fn bind_source_rejection_reason(source: &str) -> Option<&'static str> {
    if source == "/" {
        return Some("root source / is not allowed");
    }
    if source.split('/').any(|component| component == "..") {
        return Some("source contains '..'");
    }
    if source.starts_with('/')
        && source
            .split('/')
            .all(|component| component.is_empty() || component == ".")
    {
        return Some("root source / is not allowed");
    }
    if !source.starts_with('/') {
        return Some("relative or invalid bind source");
    }
    None
}

/// Validates a header-sourced bind mount source against the named-volume rule
/// and the configured `allowedBindSources` prefixes.
fn validate_header_bind_source(
    entry: &str,
    source: &str,
    allowed_bind_sources: &[String],
) -> Result<(), CamelError> {
    if is_valid_volume_name(source) {
        return Ok(());
    }
    if let Some(reason) = bind_source_rejection_reason(source) {
        return Err(CamelError::ProcessorError(format!(
            "CamelContainerVolumes entry '{entry}': {reason}"
        )));
    }
    let normalized = normalize_absolute_path(source).map_err(|_| {
        CamelError::ProcessorError(format!(
            "CamelContainerVolumes entry '{entry}': relative or invalid bind source"
        ))
    })?;
    let allowed = allowed_bind_sources.iter().any(|allowed_entry| {
        normalized == *allowed_entry || normalized.starts_with(&format!("{allowed_entry}/"))
    });
    if allowed {
        Ok(())
    } else {
        Err(CamelError::ProcessorError(format!(
            "CamelContainerVolumes entry '{entry}': host bind source is outside allowedBindSources"
        )))
    }
}

/// Parses header-sourced volume entries, enforcing the host-bind allowlist.
///
/// Unlike `parse_volume_str`, malformed entries and invalid modes fail with
/// `ProcessorError`. Returns `(binds, anonymous_volumes)`.
fn parse_header_volumes(
    volumes_str: &str,
    allowed_bind_sources: &[String],
) -> Result<(Vec<String>, Vec<String>), CamelError> {
    let mut binds: Vec<String> = Vec::new();
    let mut anonymous_volumes: Vec<String> = Vec::new();

    for raw_entry in volumes_str.split(',') {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }

        let segments: Vec<&str> = entry.split(':').collect();
        match segments.len() {
            3 => {
                let source = segments[0];
                let target = segments[1];
                let mode = segments[2];
                if mode != "ro" && mode != "rw" {
                    return Err(CamelError::ProcessorError(format!(
                        "CamelContainerVolumes entry '{entry}': invalid mode '{mode}'"
                    )));
                }
                validate_header_bind_source(entry, source, allowed_bind_sources)?;
                binds.push(format!("{source}:{target}:{mode}"));
            }
            2 => {
                let first = segments[0];
                let second = segments[1];
                if second == "ro" || second == "rw" {
                    anonymous_volumes.push(first.to_string());
                } else {
                    validate_header_bind_source(entry, first, allowed_bind_sources)?;
                    binds.push(format!("{first}:{second}"));
                }
            }
            1 => anonymous_volumes.push(segments[0].to_string()),
            _ => {
                return Err(CamelError::ProcessorError(format!(
                    "CamelContainerVolumes entry '{entry}': malformed volume specification"
                )));
            }
        }
    }

    Ok((binds, anonymous_volumes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProducerOperation {
    List,
    Run,
    Start,
    Stop,
    Remove,
    Exec,
    NetworkCreate,
    NetworkConnect,
    NetworkDisconnect,
    NetworkRemove,
    NetworkList,
}

fn parse_producer_operation(operation: &str) -> Result<ProducerOperation, CamelError> {
    match operation {
        "list" => Ok(ProducerOperation::List),
        "run" => Ok(ProducerOperation::Run),
        "start" => Ok(ProducerOperation::Start),
        "stop" => Ok(ProducerOperation::Stop),
        "remove" => Ok(ProducerOperation::Remove),
        "exec" => Ok(ProducerOperation::Exec),
        "network-create" => Ok(ProducerOperation::NetworkCreate),
        "network-connect" => Ok(ProducerOperation::NetworkConnect),
        "network-disconnect" => Ok(ProducerOperation::NetworkDisconnect),
        "network-remove" => Ok(ProducerOperation::NetworkRemove),
        "network-list" => Ok(ProducerOperation::NetworkList),
        _ => Err(CamelError::ProcessorError(format!(
            "Unknown container operation: {}",
            operation
        ))),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum DispatchOutcome {
    Handled,
    Deferred(ProducerOperation),
}

async fn dispatch_producer<D: ContainerDockerClient + ?Sized>(
    docker: &D,
    config: &ContainerConfig,
    exchange: &mut Exchange,
) -> Result<DispatchOutcome, CamelError> {
    enforce_header_override_gate(exchange, config)?;

    let operation_name = exchange
        .input
        .header(HEADER_ACTION)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| config.operation.clone());

    let operation = parse_producer_operation(&operation_name)?;

    match operation {
        ProducerOperation::Run => {
            handle_run(docker, config, exchange).await?;
        }
        ProducerOperation::Start | ProducerOperation::Stop | ProducerOperation::Remove => {
            handle_lifecycle(docker, config, exchange, operation, &operation_name).await?;
        }
        ProducerOperation::Exec => {
            handle_exec(docker, config, exchange).await?;
        }
        ProducerOperation::List
        | ProducerOperation::NetworkCreate
        | ProducerOperation::NetworkConnect
        | ProducerOperation::NetworkDisconnect
        | ProducerOperation::NetworkRemove
        | ProducerOperation::NetworkList => {
            return Ok(DispatchOutcome::Deferred(operation));
        }
    }

    Ok(DispatchOutcome::Handled)
}

fn resolve_container_name(exchange: &Exchange, config: &ContainerConfig) -> Option<String> {
    exchange
        .input
        .header(HEADER_CONTAINER_NAME)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or_else(|| config.name.clone())
}

fn enforce_header_override_gate(
    exchange: &Exchange,
    config: &ContainerConfig,
) -> Result<(), CamelError> {
    if config.allow_header_overrides {
        return Ok(());
    }
    for name in GATED_HEADER_OVERRIDES {
        if exchange.input.header(name).is_some() {
            return Err(CamelError::ProcessorError(format!(
                "{} header override is disabled; set allowHeaderOverrides=true on the endpoint to accept it",
                name
            )));
        }
    }
    Ok(())
}

fn resolve_lifecycle_container_id(
    exchange: &Exchange,
    config: &ContainerConfig,
    operation_name: &str,
) -> Result<String, CamelError> {
    exchange
        .input
        .header(HEADER_CONTAINER_ID)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or_else(|| config.container_id.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(format!(
                "{} header or containerId param is required for {} operation",
                HEADER_CONTAINER_ID, operation_name
            ))
        })
}

#[derive(Debug, PartialEq, Eq)]
enum ExecRunOutcome {
    Detached,
    Completed { output: String, exit_code: i64 },
}

#[async_trait]
trait ContainerDockerClient: Send + Sync {
    async fn image_exists(&self, image: &str) -> Result<bool, CamelError>;
    async fn pull_image(&self, image: &str, timeout_secs: u64) -> Result<(), CamelError>;
    async fn create_container(
        &self,
        name: &str,
        body: ContainerCreateBody,
    ) -> Result<String, CamelError>;
    async fn start_container(&self, id: &str) -> Result<(), CamelError>;
    async fn stop_container(&self, id: &str) -> Result<(), CamelError>;
    async fn remove_container(&self, id: &str) -> Result<(), CamelError>;
    async fn create_exec(
        &self,
        container_id: &str,
        config: bollard::exec::CreateExecOptions<String>,
    ) -> Result<String, CamelError>;
    async fn run_exec(&self, exec_id: &str, detach: bool) -> Result<ExecRunOutcome, CamelError>;
}

#[async_trait]
impl ContainerDockerClient for Docker {
    async fn image_exists(&self, image: &str) -> Result<bool, CamelError> {
        image_exists_locally(self, image).await
    }

    async fn pull_image(&self, image: &str, timeout_secs: u64) -> Result<(), CamelError> {
        pull_image_with_progress(self, image, timeout_secs).await
    }

    async fn create_container(
        &self,
        name: &str,
        body: ContainerCreateBody,
    ) -> Result<String, CamelError> {
        let create_options = CreateContainerOptions {
            name: Some(name.to_string()),
            ..Default::default()
        };
        let create_response = self
            .create_container(Some(create_options), body)
            .await
            .map_err(|e| {
                let err_str = e.to_string().to_lowercase();
                if err_str.contains("409") || err_str.contains("conflict") {
                    CamelError::ProcessorError(format!(
                        "Container name '{}' already exists. Use a unique name or remove the existing container first",
                        name
                    ))
                } else {
                    CamelError::ProcessorError(format!("Failed to create container: {}", e))
                }
            })?;
        Ok(create_response.id)
    }

    async fn start_container(&self, id: &str) -> Result<(), CamelError> {
        self.start_container(id, None::<StartContainerOptions>)
            .await
            .map_err(|e| CamelError::ProcessorError(format!("Failed to start container: {}", e)))
    }

    async fn stop_container(&self, id: &str) -> Result<(), CamelError> {
        self.stop_container(id, None)
            .await
            .map_err(|e| CamelError::ProcessorError(format!("Failed to stop container: {}", e)))
    }

    async fn remove_container(&self, id: &str) -> Result<(), CamelError> {
        self.remove_container(id, None)
            .await
            .map_err(|e| CamelError::ProcessorError(format!("Failed to remove container: {}", e)))
    }

    async fn create_exec(
        &self,
        container_id: &str,
        config: bollard::exec::CreateExecOptions<String>,
    ) -> Result<String, CamelError> {
        let create_result = self.create_exec(container_id, config).await.map_err(|e| {
            let err_str = e.to_string().to_lowercase();
            if err_str.contains("404") || err_str.contains("no such") {
                CamelError::ProcessorError(format!(
                    "Container '{}' not found for exec",
                    container_id
                ))
            } else {
                CamelError::ProcessorError(format!("Failed to create exec: {}", e))
            }
        })?;
        Ok(create_result.id)
    }

    async fn run_exec(&self, exec_id: &str, detach: bool) -> Result<ExecRunOutcome, CamelError> {
        if detach {
            self.start_exec(
                exec_id,
                Some(bollard::exec::StartExecOptions {
                    detach: true,
                    ..Default::default()
                }),
            )
            .await
            .map_err(|e| {
                CamelError::ProcessorError(format!("Failed to start exec (detached): {}", e))
            })?;
            return Ok(ExecRunOutcome::Detached);
        }

        let start_result = self
            .start_exec(exec_id, None)
            .await
            .map_err(|e| CamelError::ProcessorError(format!("Failed to start exec: {}", e)))?;

        let mut output = String::new();
        match start_result {
            bollard::exec::StartExecResults::Attached {
                output: mut stream, ..
            } => {
                use futures::StreamExt;
                while let Some(msg) = stream.next().await {
                    match msg {
                        Ok(bollard::container::LogOutput::StdOut { message }) => {
                            output.push_str(&String::from_utf8_lossy(&message));
                        }
                        Ok(bollard::container::LogOutput::StdErr { message }) => {
                            output.push_str(&String::from_utf8_lossy(&message));
                        }
                        Ok(_) => {}
                        Err(e) => {
                            output.push_str(&format!("[error reading stream: {}]", e));
                        }
                    }
                }
            }
            bollard::exec::StartExecResults::Detached => {}
        }

        let inspect = self
            .inspect_exec(exec_id)
            .await
            .map_err(|e| CamelError::ProcessorError(format!("Failed to inspect exec: {}", e)))?;
        let exit_code: i64 = inspect.exit_code.ok_or_else(|| {
            CamelError::ProcessorError("container exec returned no exit code".into())
        })?;

        Ok(ExecRunOutcome::Completed {
            output: output.trim_end().to_string(),
            exit_code,
        })
    }
}

async fn image_exists_locally(docker: &Docker, image: &str) -> Result<bool, CamelError> {
    let images = docker
        .list_images(None::<ListImagesOptions>)
        .await
        .map_err(|e| CamelError::ProcessorError(format!("Failed to list images: {}", e)))?;

    Ok(images.iter().any(|img| {
        img.repo_tags
            .iter()
            .any(|tag| tag == image || tag.starts_with(&format!("{}:", image)))
    }))
}

async fn pull_image_with_progress(
    docker: &Docker,
    image: &str,
    timeout_secs: u64,
) -> Result<(), CamelError> {
    use futures::StreamExt;

    tracing::info!("Pulling image: {}", image);

    let mut stream = docker.create_image(
        Some(CreateImageOptions {
            from_image: Some(image.to_string()),
            ..Default::default()
        }),
        None,
        None,
    );

    let start = std::time::Instant::now();
    let mut last_progress = std::time::Instant::now();

    while let Some(item) = stream.next().await {
        if start.elapsed().as_secs() > timeout_secs {
            return Err(CamelError::ProcessorError(format!(
                "Image pull timeout after {}s. Try manually: docker pull {}",
                timeout_secs, image
            )));
        }

        match item {
            Ok(update) => {
                // Log progress every 2 seconds
                if last_progress.elapsed().as_secs() >= 2 {
                    if let Some(status) = update.status {
                        tracing::debug!("Pull progress: {}", status);
                    }
                    last_progress = std::time::Instant::now();
                }
            }
            Err(e) => {
                let err_str = e.to_string().to_lowercase();
                if err_str.contains("unauthorized") || err_str.contains("401") {
                    return Err(CamelError::ProcessorError(format!(
                        "Authentication required for image '{}'. Configure Docker credentials: docker login",
                        image
                    )));
                }
                if err_str.contains("not found") || err_str.contains("404") {
                    return Err(CamelError::ProcessorError(format!(
                        "Image '{}' not found in registry. Check the image name and tag",
                        image
                    )));
                }
                return Err(CamelError::ProcessorError(format!(
                    "Failed to pull image '{}': {}",
                    image, e
                )));
            }
        }
    }

    tracing::info!("Successfully pulled image: {}", image);
    Ok(())
}

async fn ensure_image_available<D: ContainerDockerClient + ?Sized>(
    docker: &D,
    image: &str,
    auto_pull: bool,
    timeout_secs: u64,
) -> Result<(), CamelError> {
    if docker.image_exists(image).await? {
        tracing::debug!("Image '{}' already available locally", image);
        return Ok(());
    }

    if !auto_pull {
        return Err(CamelError::ProcessorError(format!(
            "Image '{}' not found locally. Set autoPull=true to pull automatically, or run: docker pull {}",
            image, image
        )));
    }

    docker.pull_image(image, timeout_secs).await
}

fn format_docker_event(event: &bollard::models::EventMessage) -> String {
    let action = event.action.as_deref().unwrap_or("unknown");
    let actor = event.actor.as_ref();

    let container_name = actor
        .and_then(|a| a.attributes.as_ref())
        .and_then(|attrs| attrs.get("name"))
        .map(|s| s.as_str())
        .unwrap_or("unknown");

    let image = actor
        .and_then(|a| a.attributes.as_ref())
        .and_then(|attrs| attrs.get("image"))
        .map(|s| s.as_str())
        .unwrap_or("");

    let exit_code = actor
        .and_then(|a| a.attributes.as_ref())
        .and_then(|attrs| attrs.get("exitCode"))
        .map(|s| s.as_str());

    match action {
        "create" => {
            if image.is_empty() {
                format!("[CREATE] Container {}", container_name)
            } else {
                format!("[CREATE] Container {} ({})", container_name, image)
            }
        }
        "start" => format!("[START]  Container {}", container_name),
        "die" => {
            if let Some(code) = exit_code {
                format!("[DIE]    Container {} (exit: {})", container_name, code)
            } else {
                format!("[DIE]    Container {}", container_name)
            }
        }
        "destroy" => format!("[DESTROY] Container {}", container_name),
        "stop" => format!("[STOP]   Container {}", container_name),
        "pause" => format!("[PAUSE]  Container {}", container_name),
        "unpause" => format!("[UNPAUSE] Container {}", container_name),
        "restart" => format!("[RESTART] Container {}", container_name),
        _ => format!("[{}] Container {}", action.to_uppercase(), container_name),
    }
}

async fn run_container_with_cleanup<CreateFn, CreateFut, StartFn, StartFut, RemoveFn, RemoveFut>(
    create: CreateFn,
    start: StartFn,
    remove: RemoveFn,
) -> Result<String, CamelError>
where
    CreateFn: FnOnce() -> CreateFut,
    CreateFut: Future<Output = Result<String, CamelError>>,
    StartFn: FnOnce(String) -> StartFut,
    StartFut: Future<Output = Result<(), CamelError>>,
    RemoveFn: FnOnce(String) -> RemoveFut,
    RemoveFut: Future<Output = Result<(), CamelError>>,
{
    let container_id = create().await?;
    if let Err(start_err) = start(container_id.clone()).await {
        if let Err(remove_err) = remove(container_id.clone()).await {
            return Err(CamelError::ProcessorError(format!(
                "Failed to start container: {}. Cleanup failed: {}",
                start_err, remove_err
            )));
        }
        return Err(start_err);
    }

    Ok(container_id)
}

async fn handle_list(
    docker: Docker,
    _config: ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let containers = docker
        .list_containers(None::<ListContainersOptions>)
        .await
        .map_err(|e| CamelError::ProcessorError(format!("Failed to list containers: {}", e)))?;

    let json_value = serde_json::to_value(&containers).map_err(|e| {
        CamelError::ProcessorError(format!("Failed to serialize containers: {}", e))
    })?;

    exchange.input.body = Body::Json(json_value);
    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_run<D: ContainerDockerClient + ?Sized>(
    docker: &D,
    config: &ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let image = exchange
        .input
        .header(HEADER_IMAGE)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.image.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "missing image for run operation. Specify in URI (image=alpine) or header (CamelContainerImage)".to_string(),
            )
        })?;

    let image = if !image.contains(':') && !image.contains('@') {
        format!("{}:latest", image)
    } else {
        image
    };

    let pull_timeout = 300;
    ensure_image_available(docker, &image, config.auto_pull, pull_timeout)
        .await
        .map_err(|e| {
            CamelError::ProcessorError(format!("Image '{}' not available: {}", image, e))
        })?;

    let container_name = resolve_container_name(exchange, config);
    let container_name_ref = container_name.as_deref().unwrap_or("");
    let cmd_parts: Option<Vec<String>> = config
        .cmd
        .as_ref()
        .map(|c| c.split_whitespace().map(|s| s.to_string()).collect());
    let auto_remove = config.auto_remove;
    let (exposed_ports, port_bindings) = config.parse_ports()?;
    let env_vars = config.parse_env();
    let network_mode = config.network.clone();

    let (binds, anon_volumes) = if let Some(raw) = exchange
        .input
        .header(HEADER_VOLUMES)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
    {
        parse_header_volumes(&raw, &config.allowed_bind_sources)?
    } else {
        config
            .volumes
            .as_deref()
            .and_then(parse_volume_str)
            .unwrap_or_default()
    };

    let container_id = run_container_with_cleanup(
        move || {
            let container_config = ContainerCreateBody {
                image: Some(image),
                cmd: cmd_parts,
                env: env_vars,
                exposed_ports: if exposed_ports.is_empty() {
                    None
                } else {
                    Some(exposed_ports)
                },
                volumes: if anon_volumes.is_empty() {
                    None
                } else {
                    Some(anon_volumes)
                },
                host_config: Some(HostConfig {
                    auto_remove: Some(auto_remove),
                    port_bindings: if port_bindings.is_empty() {
                        None
                    } else {
                        Some(port_bindings)
                    },
                    network_mode,
                    binds: if binds.is_empty() { None } else { Some(binds) },
                    ..Default::default()
                }),
                ..Default::default()
            };
            async move {
                docker
                    .create_container(container_name_ref, container_config)
                    .await
            }
        },
        move |container_id| async move { docker.start_container(&container_id).await },
        move |container_id| async move {
            docker.remove_container(&container_id).await.map_err(|e| {
                CamelError::ProcessorError(format!(
                    "Failed to remove container after start failure: {}",
                    e
                ))
            })
        },
    )
    .await?;

    track_container(container_id.clone());

    exchange
        .input
        .set_header(HEADER_CONTAINER_ID, serde_json::Value::String(container_id));
    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_lifecycle<D: ContainerDockerClient + ?Sized>(
    docker: &D,
    config: &ContainerConfig,
    exchange: &mut Exchange,
    operation: ProducerOperation,
    operation_name: &str,
) -> Result<(), CamelError> {
    let container_id = resolve_lifecycle_container_id(exchange, config, operation_name)?;

    match operation {
        ProducerOperation::Start => {
            docker.start_container(&container_id).await?;
        }
        ProducerOperation::Stop => {
            docker.stop_container(&container_id).await?;
        }
        ProducerOperation::Remove => {
            docker.remove_container(&container_id).await?;
            untrack_container(&container_id);
        }
        _ => {}
    }

    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_exec<D: ContainerDockerClient + ?Sized>(
    docker: &D,
    config: &ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let container_id = exchange
        .input
        .header(HEADER_CONTAINER_ID)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.container_id.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(format!(
                "{} header or containerId param is required for exec operation",
                HEADER_CONTAINER_ID
            ))
        })?;

    let cmd = exchange
        .input
        .header(HEADER_CMD)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.cmd.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "CamelContainerCmd header or cmd param is required for exec operation".to_string(),
            )
        })?;

    let cmd_parts: Vec<String> = cmd.split_whitespace().map(|s| s.to_string()).collect();
    let env_vars = config.parse_env();

    let exec_config = bollard::exec::CreateExecOptions {
        cmd: Some(cmd_parts),
        env: env_vars,
        user: config.user.clone(),
        working_dir: config.workdir.clone(),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        ..Default::default()
    };

    let exec_id = docker.create_exec(&container_id, exec_config).await?;

    match docker.run_exec(&exec_id, config.detach).await? {
        ExecRunOutcome::Detached => {
            exchange
                .input
                .set_header(HEADER_EXEC_ID, serde_json::Value::String(exec_id));
            exchange
                .input
                .set_header(HEADER_CONTAINER_ID, serde_json::Value::String(container_id));
        }
        ExecRunOutcome::Completed { output, exit_code } => {
            exchange.input.body = Body::Text(output);
            exchange.input.set_header(
                HEADER_EXIT_CODE,
                serde_json::Value::Number(exit_code.into()),
            );
            exchange
                .input
                .set_header(HEADER_CONTAINER_ID, serde_json::Value::String(container_id));
        }
    }

    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_network_create(
    docker: Docker,
    config: ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let network_name = exchange
        .input
        .header(HEADER_CONTAINER_NAME)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.name.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "CamelContainerName header or name param is required for network-create"
                    .to_string(),
            )
        })?;

    let driver = config.driver.as_deref().unwrap_or("bridge");

    let options = NetworkCreateRequest {
        name: network_name.clone(),
        driver: Some(driver.to_string()),
        ..Default::default()
    };

    let result = docker.create_network(options).await.map_err(|e| {
        let err_str = e.to_string().to_lowercase();
        if err_str.contains("409") || err_str.contains("already exists") {
            CamelError::ProcessorError(format!("Network '{}' already exists", network_name))
        } else {
            CamelError::ProcessorError(format!("Failed to create network: {}", e))
        }
    })?;

    let network_id = result.id.clone();
    let json_value = serde_json::to_value(&result).map_err(|e| {
        CamelError::ProcessorError(format!("Failed to serialize network response: {}", e))
    })?;

    exchange.input.body = Body::Json(json_value);
    exchange
        .input
        .set_header(HEADER_NETWORK, serde_json::Value::String(network_id));
    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_network_connect(
    docker: Docker,
    config: ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let network = exchange
        .input
        .header(HEADER_NETWORK)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.network.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "CamelContainerNetwork header or network param is required for network-connect"
                    .to_string(),
            )
        })?;

    let container = exchange
        .input
        .header(HEADER_CONTAINER_ID)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.container_id.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "CamelContainerId header or container param is required for network-connect"
                    .to_string(),
            )
        })?;

    docker
        .connect_network(
            &network,
            NetworkConnectRequest {
                container,
                ..Default::default()
            },
        )
        .await
        .map_err(|e| {
            let err_str = e.to_string().to_lowercase();
            if err_str.contains("404") || err_str.contains("not found") {
                CamelError::ProcessorError(format!("Network '{}' or container not found", network))
            } else {
                CamelError::ProcessorError(format!("Failed to connect to network: {}", e))
            }
        })?;

    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_network_disconnect(
    docker: Docker,
    config: ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let network = exchange
        .input
        .header(HEADER_NETWORK)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.network.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "CamelContainerNetwork header or network param is required for network-disconnect"
                    .to_string(),
            )
        })?;

    let container = exchange
        .input
        .header(HEADER_CONTAINER_ID)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.container_id.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "CamelContainerId header or container param is required for network-disconnect"
                    .to_string(),
            )
        })?;

    docker
        .disconnect_network(
            &network,
            NetworkDisconnectRequest {
                container,
                force: Some(config.force),
            },
        )
        .await
        .map_err(|e| {
            let err_str = e.to_string().to_lowercase();
            if err_str.contains("404") || err_str.contains("not found") {
                CamelError::ProcessorError(format!("Network '{}' or container not found", network))
            } else {
                CamelError::ProcessorError(format!("Failed to disconnect from network: {}", e))
            }
        })?;

    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_network_remove(
    docker: Docker,
    config: ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let network = exchange
        .input
        .header(HEADER_NETWORK)
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .or(config.network.clone())
        .ok_or_else(|| {
            CamelError::ProcessorError(
                "CamelContainerNetwork header or network param is required for network-remove"
                    .to_string(),
            )
        })?;

    docker.remove_network(&network).await.map_err(|e| {
        let err_str = e.to_string().to_lowercase();
        if err_str.contains("404") || err_str.contains("not found") {
            CamelError::ProcessorError(format!("Network '{}' not found", network))
        } else if err_str.contains("409") || err_str.contains("in use") {
            CamelError::ProcessorError(format!(
                "Network '{}' is in use and cannot be removed",
                network
            ))
        } else {
            CamelError::ProcessorError(format!("Failed to remove network: {}", e))
        }
    })?;

    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

async fn handle_network_list(
    docker: Docker,
    _config: ContainerConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let networks = docker
        .list_networks(None::<ListNetworksOptions>)
        .await
        .map_err(|e| CamelError::ProcessorError(format!("Failed to list networks: {}", e)))?;

    let json_value = serde_json::to_value(&networks)
        .map_err(|e| CamelError::ProcessorError(format!("Failed to serialize networks: {}", e)))?;

    exchange.input.body = Body::Json(json_value);
    exchange.input.set_header(
        HEADER_ACTION_RESULT,
        serde_json::Value::String("success".to_string()),
    );
    Ok(())
}

/// Producer for executing container operations.
///
/// This producer handles synchronous container operations like listing,
/// creating, starting, stopping, and removing containers.
#[derive(Clone)]
pub struct ContainerProducer {
    config: ContainerConfig,
    docker: Docker,
}

impl Service<Exchange> for ContainerProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        let config = self.config.clone();
        let docker = self.docker.clone();
        Box::pin(async move {
            match dispatch_producer(&docker, &config, &mut exchange).await? {
                DispatchOutcome::Handled => {}
                DispatchOutcome::Deferred(operation) => match operation {
                    ProducerOperation::List => {
                        handle_list(docker, config, &mut exchange).await?;
                    }
                    ProducerOperation::NetworkCreate => {
                        handle_network_create(docker, config, &mut exchange).await?;
                    }
                    ProducerOperation::NetworkConnect => {
                        handle_network_connect(docker, config, &mut exchange).await?;
                    }
                    ProducerOperation::NetworkDisconnect => {
                        handle_network_disconnect(docker, config, &mut exchange).await?;
                    }
                    ProducerOperation::NetworkRemove => {
                        handle_network_remove(docker, config, &mut exchange).await?;
                    }
                    ProducerOperation::NetworkList => {
                        handle_network_list(docker, config, &mut exchange).await?;
                    }
                    ProducerOperation::Run
                    | ProducerOperation::Start
                    | ProducerOperation::Stop
                    | ProducerOperation::Remove
                    | ProducerOperation::Exec => {}
                },
            }

            Ok(exchange)
        })
    }
}

/// Consumer for receiving Docker container events or logs.
///
/// This consumer subscribes to Docker events or container logs and forwards them
/// to the route as exchanges. It implements automatic reconnection on connection failures.
pub struct ContainerConsumer {
    config: ContainerConfig,
    /// ADR-0012 observability handle: `rt.metrics().increment_errors(...)` and
    /// `rt.health().force_unhealthy_for_route(...)` calls.
    runtime: Arc<dyn RuntimeObservability>,
}

impl ContainerConsumer {
    pub fn new(config: ContainerConfig, runtime: Arc<dyn RuntimeObservability>) -> Self {
        Self { config, runtime }
    }
}

#[async_trait]
impl Consumer for ContainerConsumer {
    async fn start(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        match self.config.operation.as_str() {
            "events" => self.start_events_consumer(context).await,
            "logs" => self.start_logs_consumer(context).await,
            _ => Err(CamelError::EndpointCreationFailed(format!(
                "Consumer only supports 'events' or 'logs' operations, got '{}'",
                self.config.operation
            ))),
        }
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        Ok(())
    }

    fn concurrency_model(&self) -> camel_component_api::ConcurrencyModel {
        camel_component_api::ConcurrencyModel::Concurrent { max: None }
    }
}

impl ContainerConsumer {
    async fn start_events_consumer(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        use futures::StreamExt;

        let cancel = context.cancel_token();

        // Outer reconnect loop: when the inner event stream breaks, this loop
        // reconnects. The connect_docker() retry is now backed by
        // retry_async_cancelable (migrated from manual loop in rc-k9c).
        loop {
            let docker = match retry_async_cancelable(
                &self.config.reconnect,
                "container",
                "events-connect",
                || async { self.config.connect_docker().await },
                |_| true,
                &cancel,
                Some(self.runtime.metrics().as_ref()),
            )
            .await
            {
                Ok(d) => d,
                Err(_) if context.is_cancelled() => {
                    tracing::info!("Container events consumer shutting down");
                    return Ok(());
                }
                Err(e) => {
                    // Retry-exhaustion error accounting is owned by
                    // retry_async_cancelable (e:container:events-connect).
                    // log-policy: outside-contract
                    tracing::error!(error = %e, "Container events consumer exhausted reconnect attempts");
                    return Err(e);
                }
            };

            let mut event_stream = docker.events(None::<EventsOptions>);

            loop {
                tokio::select! {
                    _ = context.cancelled() => {
                        tracing::info!("Container events consumer shutting down");
                        return Ok(());
                    }

                    msg = event_stream.next() => {
                        match msg {
                            Some(Ok(event)) => {
                                let formatted = format_docker_event(&event);
                                let message = Message::new(Body::Text(formatted));
                                let exchange = Exchange::new(message);

                                if let Err(e) = context.send(exchange).await {
                                    // log-policy: system-broken
                                    tracing::error!("Failed to send exchange: {:?}", e);
                                    break;
                                }
                            }
                            Some(Err(e)) => {
                                self.runtime.metrics().increment_errors(context.route_id(), "e:container:events-stream");
                                // log-policy: outside-contract
                                tracing::error!("Docker event stream error: {}. Reconnecting...", e);
                                break;
                            }
                            None => {
                                tracing::info!("Docker event stream ended. Reconnecting...");
                                break;
                            }
                        }
                    }
                }
            }

            tokio::select! {
                _ = context.cancelled() => {
                    tracing::info!("Container events consumer shutting down");
                    return Ok(());
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
            }
        }
    }

    async fn start_logs_consumer(&mut self, context: ConsumerContext) -> Result<(), CamelError> {
        use futures::StreamExt;

        let container_id = self.config.container_id.clone().ok_or_else(|| {
            CamelError::EndpointCreationFailed(
                "containerId is required for logs consumer. Use container:logs?containerId=xxx"
                    .to_string(),
            )
        })?;

        let cancel = context.cancel_token();

        // Outer reconnect loop: when the inner log stream breaks, this loop
        // reconnects. The connect_docker() retry is now backed by
        // retry_async_cancelable (migrated from manual loop in rc-k9c).
        loop {
            let docker = match retry_async_cancelable(
                &self.config.reconnect,
                "container",
                "logs-connect",
                || async { self.config.connect_docker().await },
                |_| true,
                &cancel,
                Some(self.runtime.metrics().as_ref()),
            )
            .await
            {
                Ok(d) => d,
                Err(_) if context.is_cancelled() => {
                    tracing::info!("Container logs consumer shutting down");
                    return Ok(());
                }
                Err(e) => {
                    // Retry-exhaustion error accounting is owned by
                    // retry_async_cancelable (e:container:logs-connect).
                    // log-policy: outside-contract
                    tracing::error!(error = %e, "Container logs consumer exhausted reconnect attempts");
                    return Err(e);
                }
            };

            let tail = self
                .config
                .tail
                .clone()
                .unwrap_or_else(|| "all".to_string());

            let options = LogsOptions {
                follow: self.config.follow,
                stdout: true,
                stderr: true,
                timestamps: self.config.timestamps,
                tail,
                ..Default::default()
            };

            let mut log_stream = docker.logs(&container_id, Some(options));
            let container_id_header = container_id.clone();

            loop {
                tokio::select! {
                    _ = context.cancelled() => {
                        tracing::info!("Container logs consumer shutting down");
                        return Ok(());
                    }

                    msg = log_stream.next() => {
                        match msg {
                            Some(Ok(log_output)) => {
                                let (stream_type, content) = match log_output {
                                    bollard::container::LogOutput::StdOut { message } => {
                                        ("stdout", String::from_utf8_lossy(&message).into_owned())
                                    }
                                    bollard::container::LogOutput::StdErr { message } => {
                                        ("stderr", String::from_utf8_lossy(&message).into_owned())
                                    }
                                    bollard::container::LogOutput::Console { message } => {
                                        ("console", String::from_utf8_lossy(&message).into_owned())
                                    }
                                    bollard::container::LogOutput::StdIn { message } => {
                                        ("stdin", String::from_utf8_lossy(&message).into_owned())
                                    }
                                };

                                let content = content.trim_end();
                                if content.is_empty() {
                                    continue;
                                }

                                let mut message = Message::new(Body::Text(content.to_string()));
                                message.set_header(
                                    HEADER_CONTAINER_ID,
                                    serde_json::Value::String(container_id_header.clone()),
                                );
                                message.set_header(
                                    HEADER_LOG_STREAM,
                                    serde_json::Value::String(stream_type.to_string()),
                                );

                                if self.config.timestamps
                                    && let Some(ts) = extract_timestamp(content) {
                                        message.set_header(
                                            HEADER_LOG_TIMESTAMP,
                                            serde_json::Value::String(ts),
                                        );
                                    }

                                let exchange = Exchange::new(message);

                                if let Err(e) = context.send(exchange).await {
                                    // log-policy: system-broken
                                    tracing::error!("Failed to send log exchange: {:?}", e);
                                    break;
                                }
                            }
                            Some(Err(e)) => {
                                self.runtime.metrics().increment_errors(context.route_id(), "e:container:logs-stream");
                                // log-policy: outside-contract
                                tracing::error!("Docker log stream error: {}. Reconnecting...", e);
                                break;
                            }
                            None => {
                                if self.config.follow {
                                    tracing::info!("Docker log stream ended. Reconnecting...");
                                    break;
                                } else {
                                    tracing::info!("Container logs consumer finished (follow=false)");
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
            }

            tokio::select! {
                _ = context.cancelled() => {
                    tracing::info!("Container logs consumer shutting down");
                    return Ok(());
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
            }
        }
    }
}

fn extract_timestamp(log_line: &str) -> Option<String> {
    let parts: Vec<&str> = log_line.splitn(2, ' ').collect();
    if parts.len() > 1 && parts[0].contains('T') {
        Some(parts[0].to_string())
    } else {
        None
    }
}

/// Component for creating container endpoints.
///
/// This component handles URIs with the "container" scheme and creates
/// appropriate producer and consumer endpoints for Docker operations.
///
/// Containers created via `run` operation are tracked globally and can be
/// cleaned up on shutdown by calling
/// `cleanup_tracked_containers(docker_host: Option<&str>)`.
pub struct ContainerComponent {
    config: Option<ContainerGlobalConfig>,
}

impl ContainerComponent {
    /// Creates a new container component instance without global config.
    pub fn new() -> Self {
        Self { config: None }
    }

    /// Creates a container component with the given global config.
    pub fn with_config(config: ContainerGlobalConfig) -> Self {
        Self {
            config: Some(config),
        }
    }

    /// Creates a container component with optional global config.
    pub fn with_optional_config(config: Option<ContainerGlobalConfig>) -> Self {
        Self { config }
    }
}

impl Default for ContainerComponent {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for ContainerComponent {
    fn scheme(&self) -> &str {
        "container"
    }

    fn metadata(&self) -> ComponentMetadata {
        ContainerConfig::metadata()
    }

    fn create_endpoint(
        &self,
        uri: &str,
        ctx: &dyn camel_component_api::ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        let mut config = ContainerConfig::from_uri(uri)?;
        // Apply global defaults if present and URI didn't set them
        if let Some(ref global) = self.config {
            config.apply_global_defaults(global);
        }
        let health_check = ContainerHealthCheck::new(&config);
        ctx.register_current_route_health_check(Arc::new(health_check));
        Ok(Box::new(ContainerEndpoint {
            uri: uri.to_string(),
            config,
        }))
    }
}

/// Endpoint for container operations.
///
/// This endpoint creates producers for executing container operations
/// and consumers for receiving container events.
// TODO(CON-003): Forward container health status (inspect healthcheck / Health field) to
// Camel's health subsystem so the route can react to unhealthy containers.
pub struct ContainerEndpoint {
    uri: String,
    config: ContainerConfig,
}

impl ContainerEndpoint {
    /// Returns the Docker host configured for this endpoint.
    /// Returns `None` if not set (for testing purposes).
    pub fn docker_host(&self) -> Option<&str> {
        self.config.host.as_deref()
    }
}

impl Endpoint for ContainerEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        rt: Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        Ok(Box::new(ContainerConsumer::new(self.config.clone(), rt)))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn camel_component_api::RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        let docker = self.config.connect_docker_client()?;
        Ok(BoxProcessor::new(ContainerProducer {
            config: self.config.clone(),
            docker,
        }))
    }
}

#[cfg(test)]
mod tests {
    use camel_component_api::test_support::PanicRuntimeObservability;
    fn test_rt() -> std::sync::Arc<dyn camel_component_api::RuntimeObservability> {
        std::sync::Arc::new(PanicRuntimeObservability)
    }
    fn rt() -> std::sync::Arc<dyn camel_component_api::RuntimeObservability> {
        std::sync::Arc::new(PanicRuntimeObservability)
    }

    use super::*;
    use camel_api::MetricsCollector;
    use camel_component_api::HealthCheckRegistry;
    use camel_component_api::NoOpComponentContext;

    #[test]
    fn test_container_config() {
        let config = ContainerConfig::from_uri("container:run?image=alpine").unwrap();
        assert_eq!(config.operation, "run");
        assert_eq!(config.image.as_deref(), Some("alpine"));
        // host is None by default; global config applies it later
        assert!(config.host.is_none());
    }

    #[test]
    fn test_global_config_applied_to_endpoint() {
        // When global config is set and URI doesn't specify host,
        // apply_global_defaults should set host from global config.
        let global =
            ContainerGlobalConfig::default().with_docker_host("unix:///custom/docker.sock");
        let mut config = ContainerConfig::from_uri("container:run?image=alpine").unwrap();
        assert!(
            config.host.is_none(),
            "URI without ?host= should leave host as None"
        );
        config.apply_global_defaults(&global);
        assert_eq!(
            config.host.as_deref(),
            Some("unix:///custom/docker.sock"),
            "global docker_host must be applied when URI did not set host"
        );
    }

    #[test]
    fn test_uri_param_wins_over_global_config() {
        // When URI explicitly sets host param, apply_global_defaults must NOT override it.
        let global =
            ContainerGlobalConfig::default().with_docker_host("unix:///custom/docker.sock");
        let mut config =
            ContainerConfig::from_uri("container:run?image=alpine&host=unix:///override.sock")
                .unwrap();
        assert_eq!(
            config.host.as_deref(),
            Some("unix:///override.sock"),
            "URI-set host should be parsed correctly"
        );
        config.apply_global_defaults(&global);
        assert_eq!(
            config.host.as_deref(),
            Some("unix:///override.sock"),
            "global config must NOT override a host already set by URI"
        );
    }

    #[test]
    fn test_container_config_parses_name() {
        let config = ContainerConfig::from_uri("container:run?name=my-container").unwrap();
        assert_eq!(config.name.as_deref(), Some("my-container"));
    }

    #[test]
    fn test_parse_producer_operation_known() {
        assert_eq!(
            parse_producer_operation("list").unwrap(),
            ProducerOperation::List
        );
        assert_eq!(
            parse_producer_operation("run").unwrap(),
            ProducerOperation::Run
        );
        assert_eq!(
            parse_producer_operation("start").unwrap(),
            ProducerOperation::Start
        );
        assert_eq!(
            parse_producer_operation("stop").unwrap(),
            ProducerOperation::Stop
        );
        assert_eq!(
            parse_producer_operation("remove").unwrap(),
            ProducerOperation::Remove
        );
    }

    #[test]
    fn test_parse_producer_operation_unknown() {
        let err = parse_producer_operation("destruir_mundo").unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains("Unknown container operation"),
                    "Unexpected error message: {}",
                    msg
                );
            }
            _ => panic!("Expected ProcessorError for unknown operation"),
        }
    }

    #[test]
    fn test_parse_producer_operation_new_variants() {
        assert_eq!(
            parse_producer_operation("exec").unwrap(),
            ProducerOperation::Exec
        );
        assert_eq!(
            parse_producer_operation("network-create").unwrap(),
            ProducerOperation::NetworkCreate
        );
        assert_eq!(
            parse_producer_operation("network-connect").unwrap(),
            ProducerOperation::NetworkConnect
        );
        assert_eq!(
            parse_producer_operation("network-disconnect").unwrap(),
            ProducerOperation::NetworkDisconnect
        );
        assert_eq!(
            parse_producer_operation("network-remove").unwrap(),
            ProducerOperation::NetworkRemove
        );
        assert_eq!(
            parse_producer_operation("network-list").unwrap(),
            ProducerOperation::NetworkList
        );
    }

    #[test]
    fn test_resolve_container_name_header_overrides_config() {
        let config = ContainerConfig::from_uri("container:run?name=config-name").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_CONTAINER_NAME,
            serde_json::Value::String("header-name".to_string()),
        );

        let resolved = resolve_container_name(&exchange, &config);
        assert_eq!(resolved.as_deref(), Some("header-name"));
    }

    #[test]
    fn test_container_config_rejects_tcp_host() {
        let config = ContainerConfig::from_uri("container:list?host=tcp://localhost:2375").unwrap();
        let err = config.connect_docker_client().unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.to_lowercase().contains("tcp"),
                    "Expected TCP scheme error, got: {}",
                    msg
                );
            }
            _ => panic!("Expected ProcessorError for unsupported tcp host"),
        }
    }

    #[tokio::test]
    async fn test_run_container_with_cleanup_removes_on_start_failure() {
        let remove_called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let remove_called_clone = remove_called.clone();

        let result = run_container_with_cleanup(
            || async { Ok("container-123".to_string()) },
            |_id| async move {
                Err(CamelError::ProcessorError(
                    "Failed to start container".to_string(),
                ))
            },
            move |_id| {
                let remove_called_inner = remove_called_clone.clone();
                async move {
                    remove_called_inner.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                }
            },
        )
        .await;

        assert!(result.is_err(), "Expected start failure to bubble up");
        assert!(
            remove_called.load(std::sync::atomic::Ordering::SeqCst),
            "Expected cleanup to remove container"
        );
    }

    #[test]
    fn test_container_component_creates_endpoint() {
        let component = ContainerComponent::new();
        assert_eq!(component.scheme(), "container");
        let ctx = NoOpComponentContext;
        let endpoint = component
            .create_endpoint("container:run?image=alpine", &ctx)
            .unwrap();
        assert_eq!(endpoint.uri(), "container:run?image=alpine");
    }

    #[test]
    fn test_container_config_parses_ports() {
        let config =
            ContainerConfig::from_uri("container:run?image=nginx&ports=8080:80,8443:443").unwrap();
        assert_eq!(config.ports.as_deref(), Some("8080:80,8443:443"));
    }

    #[test]
    fn test_container_config_parses_env() {
        let config =
            ContainerConfig::from_uri("container:run?image=nginx&env=FOO=bar,BAZ=qux").unwrap();
        assert_eq!(config.env.as_deref(), Some("FOO=bar,BAZ=qux"));
    }

    #[test]
    fn test_container_config_parses_logs_options() {
        let config = ContainerConfig::from_uri(
            "container:logs?containerId=my-app&follow=true&timestamps=true&tail=100",
        )
        .unwrap();
        assert_eq!(config.operation, "logs");
        assert_eq!(config.container_id.as_deref(), Some("my-app"));
        assert!(config.follow);
        assert!(config.timestamps);
        assert_eq!(config.tail.as_deref(), Some("100"));
    }

    #[test]
    fn test_container_config_logs_defaults() {
        let config = ContainerConfig::from_uri("container:logs?containerId=test").unwrap();
        assert!(config.follow); // default: true
        assert!(!config.timestamps); // default: false
        assert!(config.tail.is_none()); // default: None (all)
    }

    #[test]
    fn test_parse_ports_single() {
        let config = ContainerConfig::from_uri("container:run?image=nginx&ports=8080:80").unwrap();
        let (exposed, bindings) = config.parse_ports().unwrap();

        assert!(exposed.contains(&"80/tcp".to_string()));
        assert!(bindings.contains_key("80/tcp"));

        let binding = bindings.get("80/tcp").unwrap().as_ref().unwrap();
        assert_eq!(binding.len(), 1);
        assert_eq!(binding[0].host_port, Some("8080".to_string()));
    }

    #[test]
    fn test_parse_ports_multiple() {
        let config =
            ContainerConfig::from_uri("container:run?image=nginx&ports=8080:80,8443:443").unwrap();
        let (exposed, bindings) = config.parse_ports().unwrap();

        assert!(exposed.contains(&"80/tcp".to_string()));
        assert!(exposed.contains(&"443/tcp".to_string()));
        assert_eq!(bindings.len(), 2);
    }

    #[test]
    fn test_parse_ports_with_protocol() {
        let config =
            ContainerConfig::from_uri("container:run?image=nginx&ports=8080:80/tcp,5353:53/udp")
                .unwrap();
        let (exposed, _bindings) = config.parse_ports().unwrap();

        assert!(exposed.contains(&"80/tcp".to_string()));
        assert!(exposed.contains(&"53/udp".to_string()));
    }

    #[test]
    fn test_parse_ports_none() {
        let config = ContainerConfig::from_uri("container:run?image=nginx").unwrap();
        let (exposed, bindings) = config.parse_ports().unwrap();
        assert!(exposed.is_empty());
        assert!(bindings.is_empty());
    }

    #[test]
    fn test_parse_env_single() {
        let config = ContainerConfig::from_uri("container:run?image=nginx&env=FOO=bar").unwrap();
        let env = config.parse_env().unwrap();

        assert_eq!(env.len(), 1);
        assert_eq!(env[0], "FOO=bar");
    }

    #[test]
    fn test_parse_env_multiple() {
        let config =
            ContainerConfig::from_uri("container:run?image=nginx&env=FOO=bar,BAZ=qux,NUM=123")
                .unwrap();
        let env = config.parse_env().unwrap();

        assert_eq!(env.len(), 3);
        assert!(env.contains(&"FOO=bar".to_string()));
        assert!(env.contains(&"BAZ=qux".to_string()));
        assert!(env.contains(&"NUM=123".to_string()));
    }

    #[test]
    fn test_parse_env_none() {
        let config = ContainerConfig::from_uri("container:run?image=nginx").unwrap();
        assert!(config.parse_env().is_none());
    }

    use camel_component_api::Message;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_container_producer_connection_error_on_invalid_host() {
        // Test that an invalid host (nonexistent socket) results in a connection error
        let component = ContainerComponent::new();
        let ctx = NoOpComponentContext;
        let endpoint = component
            .create_endpoint("container:list?host=unix:///nonexistent/docker.sock", &ctx)
            .unwrap();

        let ctx = ProducerContext::new();
        let result = endpoint.create_producer(rt(), &ctx);

        // The producer should return an error because it cannot connect to the invalid socket
        assert!(
            result.is_err(),
            "Expected error when connecting to invalid host"
        );
        let err = result.unwrap_err();
        match &err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.to_lowercase().contains("connection")
                        || msg.to_lowercase().contains("connect")
                        || msg.to_lowercase().contains("socket")
                        || msg.contains("docker"),
                    "Error message should indicate connection failure, got: {}",
                    msg
                );
            }
            _ => panic!("Expected ProcessorError, got: {:?}", err),
        }
    }

    /// Test that consumer returns an error for unsupported operations.
    #[tokio::test]
    async fn test_container_consumer_unsupported_operation() {
        use tokio::sync::mpsc;

        let component = ContainerComponent::new();
        let ctx = NoOpComponentContext;
        let endpoint = component.create_endpoint("container:run", &ctx).unwrap();
        let mut consumer = endpoint.create_consumer(rt()).unwrap();

        // Create a minimal ConsumerContext
        let (tx, _rx) = mpsc::channel(16);
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let context = ConsumerContext::new(tx, cancel_token, "container-test-route".to_string());

        let result = consumer.start(context).await;

        // Should return error because "run" is not a supported consumer operation
        assert!(
            result.is_err(),
            "Expected error for unsupported consumer operation"
        );
        let err = result.unwrap_err();
        match &err {
            CamelError::EndpointCreationFailed(msg) => {
                assert!(
                    msg.contains("Consumer only supports 'events' or 'logs'"),
                    "Error message should mention events or logs support, got: {}",
                    msg
                );
            }
            _ => panic!("Expected EndpointCreationFailed error, got: {:?}", err),
        }
    }

    #[test]
    fn test_container_consumer_concurrency_model_is_concurrent() {
        let consumer = ContainerConsumer {
            config: ContainerConfig::from_uri("container:events").unwrap(),
            runtime: test_rt(),
        };

        assert_eq!(
            consumer.concurrency_model(),
            camel_component_api::ConcurrencyModel::Concurrent { max: None }
        );
    }

    #[test]
    fn test_container_config_parses_volumes() {
        let config = ContainerConfig::from_uri(
            "container:run?image=nginx&volumes=./html:/usr/share/nginx/html:ro",
        )
        .unwrap();
        assert_eq!(
            config.volumes.as_deref(),
            Some("./html:/usr/share/nginx/html:ro")
        );
    }

    #[test]
    fn test_container_config_parses_exec_params() {
        let config = ContainerConfig::from_uri(
            "container:exec?containerId=my-app&cmd=ls /app&user=root&workdir=/tmp&detach=true",
        )
        .unwrap();
        assert_eq!(config.operation, "exec");
        assert_eq!(config.container_id.as_deref(), Some("my-app"));
        assert_eq!(config.cmd.as_deref(), Some("ls /app"));
        assert_eq!(config.user.as_deref(), Some("root"));
        assert_eq!(config.workdir.as_deref(), Some("/tmp"));
        assert!(config.detach);
    }

    #[test]
    fn test_container_config_parses_network_create_params() {
        let config =
            ContainerConfig::from_uri("container:network-create?name=my-net&driver=bridge")
                .unwrap();
        assert_eq!(config.operation, "network-create");
        assert_eq!(config.name.as_deref(), Some("my-net"));
        assert_eq!(config.driver.as_deref(), Some("bridge"));
    }

    #[test]
    fn test_container_config_defaults_new_fields() {
        let config = ContainerConfig::from_uri("container:list").unwrap();
        assert!(config.volumes.is_none());
        assert!(config.user.is_none());
        assert!(config.workdir.is_none());
        assert!(!config.detach);
        assert!(config.driver.is_none());
        assert!(!config.force);
    }

    #[test]
    fn test_parse_volumes_bind_mount() {
        let config = ContainerConfig::from_uri(
            "container:run?image=nginx&volumes=./html:/usr/share/nginx/html:ro",
        )
        .unwrap();
        let (binds, anon) = config.parse_volumes().unwrap();
        assert_eq!(binds, vec!["./html:/usr/share/nginx/html:ro"]);
        assert!(anon.is_empty());
    }

    #[test]
    fn test_parse_volumes_named_volume() {
        let config =
            ContainerConfig::from_uri("container:run?image=postgres&volumes=data:/var/lib/data")
                .unwrap();
        let (binds, anon) = config.parse_volumes().unwrap();
        assert_eq!(binds, vec!["data:/var/lib/data"]);
        assert!(anon.is_empty());
    }

    #[test]
    fn test_parse_volumes_anonymous() {
        let config =
            ContainerConfig::from_uri("container:run?image=alpine&volumes=/tmp/app-data").unwrap();
        let (binds, anon) = config.parse_volumes().unwrap();
        assert!(binds.is_empty());
        assert!(anon.contains(&"/tmp/app-data".to_string()));
    }

    #[test]
    fn test_parse_volumes_anonymous_with_mode() {
        let config =
            ContainerConfig::from_uri("container:run?image=alpine&volumes=/tmp/app-data:ro")
                .unwrap();
        let (binds, anon) = config.parse_volumes().unwrap();
        assert!(binds.is_empty());
        assert!(anon.contains(&"/tmp/app-data".to_string()));
    }

    #[test]
    fn test_parse_volumes_multiple() {
        let config = ContainerConfig::from_uri(
            "container:run?image=nginx&volumes=./html:/usr/share/nginx/html:ro,data:/var/log/app",
        )
        .unwrap();
        let (binds, anon) = config.parse_volumes().unwrap();
        assert_eq!(binds.len(), 2);
        assert!(binds.contains(&"./html:/usr/share/nginx/html:ro".to_string()));
        assert!(binds.contains(&"data:/var/log/app".to_string()));
        assert!(anon.is_empty());
    }

    #[test]
    fn test_parse_volumes_mixed() {
        let config = ContainerConfig::from_uri(
            "container:run?image=nginx&volumes=./html:/usr/share/nginx/html:ro,/tmp/cache",
        )
        .unwrap();
        let (binds, anon) = config.parse_volumes().unwrap();
        assert_eq!(binds.len(), 1);
        assert!(anon.contains(&"/tmp/cache".to_string()));
    }

    #[test]
    fn test_parse_volumes_none() {
        let config = ContainerConfig::from_uri("container:run?image=nginx").unwrap();
        assert!(config.parse_volumes().is_none());
    }

    #[test]
    fn test_parse_volumes_empty_entry_skipped() {
        let config = ContainerConfig::from_uri("container:run?image=nginx&volumes=,,").unwrap();
        assert!(config.parse_volumes().is_none());
    }

    #[test]
    fn test_parse_volumes_rw_mode() {
        let config =
            ContainerConfig::from_uri("container:run?image=nginx&volumes=./data:/app/data:rw")
                .unwrap();
        let (binds, _) = config.parse_volumes().unwrap();
        assert_eq!(binds, vec!["./data:/app/data:rw"]);
    }

    #[test]
    fn test_container_config_from_uri_parses_false_flags() {
        let config = ContainerConfig::from_uri(
            "container:logs?containerId=a&follow=false&timestamps=FALSE&autoPull=false&autoRemove=False&detach=TRUE&force=true",
        )
        .unwrap();
        assert!(!config.follow);
        assert!(!config.timestamps);
        assert!(!config.auto_pull);
        assert!(!config.auto_remove);
        assert!(config.detach);
        assert!(config.force);
    }

    #[test]
    fn test_docker_socket_path_validation() {
        let unix_cfg =
            ContainerConfig::from_uri("container:list?host=unix:///tmp/docker.sock").unwrap();
        assert_eq!(
            unix_cfg.docker_socket_path().unwrap(),
            "unix:///tmp/docker.sock"
        );

        let npipe_cfg =
            ContainerConfig::from_uri("container:list?host=npipe:////./pipe/docker_engine")
                .unwrap();
        assert_eq!(
            npipe_cfg.docker_socket_path().unwrap(),
            "npipe:////./pipe/docker_engine"
        );

        let plain_cfg =
            ContainerConfig::from_uri("container:list?host=/var/run/docker.sock").unwrap();
        assert_eq!(
            plain_cfg.docker_socket_path().unwrap(),
            "/var/run/docker.sock"
        );

        let bad_cfg =
            ContainerConfig::from_uri("container:list?host=http://localhost:2375").unwrap();
        assert!(bad_cfg.docker_socket_path().is_err());
    }

    #[test]
    fn test_parse_ports_invalid_and_whitespace_entries() {
        // "8080" without colon is malformed — must fail-fast
        let cfg = ContainerConfig::from_uri("container:run?ports= , ,8080").unwrap();
        let err = cfg.parse_ports().unwrap_err();
        assert!(
            err.to_string().contains("malformed port mapping"),
            "expected malformed port error, got: {}",
            err
        );

        let cfg =
            ContainerConfig::from_uri("container:run?ports= 8080:80 ,  5353:53/udp ").unwrap();
        let (exposed, bindings) = cfg.parse_ports().unwrap();
        assert!(exposed.contains(&"80/tcp".to_string()));
        assert!(exposed.contains(&"53/udp".to_string()));
        assert_eq!(bindings.len(), 2);
    }

    #[test]
    fn test_parse_ports_fail_fast_on_malformed() {
        // First entry valid, second malformed — must fail on the malformed one
        let cfg = ContainerConfig::from_uri("container:run?ports=8080:80,badentry").unwrap();
        let err = cfg.parse_ports().unwrap_err();
        assert!(
            err.to_string()
                .contains("malformed port mapping 'badentry'"),
            "expected fail-fast on 'badentry', got: {}",
            err
        );
    }

    #[test]
    fn test_parse_env_trims_and_filters_empty_items() {
        let cfg = ContainerConfig::from_uri("container:run?env= FOO=bar , ,BAZ=qux, ").unwrap();
        let env = cfg.parse_env().unwrap();
        assert_eq!(env, vec!["FOO=bar".to_string(), "BAZ=qux".to_string()]);

        let cfg = ContainerConfig::from_uri("container:run?env= , , ").unwrap();
        assert!(cfg.parse_env().is_none());
    }

    #[test]
    fn test_parse_volume_str_rejects_invalid_mode_and_accepts_mixed() {
        assert!(parse_volume_str("/host:/ctr:badmode").is_none());
        let (binds, anon) = parse_volume_str("a:/b:rw,/tmp/cache,/tmp/logs:ro").unwrap();
        assert!(binds.contains(&"a:/b:rw".to_string()));
        assert!(anon.contains(&"/tmp/cache".to_string()));
        assert!(anon.contains(&"/tmp/logs".to_string()));
    }

    #[test]
    fn test_format_docker_event_variants_and_timestamp_extraction() {
        let mut attrs = std::collections::HashMap::new();
        attrs.insert("name".to_string(), "demo".to_string());
        attrs.insert("image".to_string(), "alpine:latest".to_string());
        attrs.insert("exitCode".to_string(), "137".to_string());
        let actor = bollard::models::EventActor {
            id: None,
            attributes: Some(attrs),
        };

        let create_event = bollard::models::EventMessage {
            action: Some("create".to_string()),
            actor: Some(actor.clone()),
            ..Default::default()
        };
        assert_eq!(
            format_docker_event(&create_event),
            "[CREATE] Container demo (alpine:latest)"
        );

        let die_event = bollard::models::EventMessage {
            action: Some("die".to_string()),
            actor: Some(actor),
            ..Default::default()
        };
        assert_eq!(
            format_docker_event(&die_event),
            "[DIE]    Container demo (exit: 137)"
        );

        let other_event = bollard::models::EventMessage {
            action: Some("oom".to_string()),
            actor: None,
            ..Default::default()
        };
        assert_eq!(format_docker_event(&other_event), "[OOM] Container unknown");

        assert_eq!(
            extract_timestamp("2024-01-01T00:00:00Z hello"),
            Some("2024-01-01T00:00:00Z".to_string())
        );
        assert_eq!(extract_timestamp("hello world"), None);
    }

    #[tokio::test]
    async fn test_run_container_with_cleanup_error_paths() {
        let create_fail = run_container_with_cleanup(
            || async { Err(CamelError::ProcessorError("create-fail".to_string())) },
            |_id| async move { Ok(()) },
            |_id| async move { Ok(()) },
        )
        .await;
        assert!(
            matches!(create_fail, Err(CamelError::ProcessorError(msg)) if msg == "create-fail")
        );

        let cleanup_fail = run_container_with_cleanup(
            || async { Ok("cid-1".to_string()) },
            |_id| async move { Err(CamelError::ProcessorError("start-fail".to_string())) },
            |_id| async move { Err(CamelError::ProcessorError("remove-fail".to_string())) },
        )
        .await;
        match cleanup_fail {
            Err(CamelError::ProcessorError(msg)) => {
                assert!(msg.contains("Failed to start container"));
                assert!(msg.contains("Cleanup failed"));
            }
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_logs_consumer_requires_container_id() {
        use tokio::sync::mpsc;

        let mut consumer = ContainerConsumer {
            config: ContainerConfig::from_uri("container:logs").unwrap(),
            runtime: test_rt(),
        };
        let (tx, _rx) = mpsc::channel(4);
        let context = ConsumerContext::new(
            tx,
            tokio_util::sync::CancellationToken::new(),
            "container-test-route".to_string(),
        );

        let err = consumer.start(context).await.unwrap_err();
        match err {
            CamelError::EndpointCreationFailed(msg) => {
                assert!(msg.contains("containerId is required for logs consumer"));
            }
            other => panic!("unexpected error: {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_events_consumer_stops_immediately_when_cancelled() {
        use tokio::sync::mpsc;

        // Noop runtime (not PanicRuntimeObservability): the retry helper now
        // records per-attempt telemetry before observing cancellation, and a
        // cancelled start is still a clean shutdown.
        let mut consumer = ContainerConsumer {
            config: ContainerConfig::from_uri("container:events").unwrap(),
            runtime: std::sync::Arc::new(
                camel_component_api::test_support::NoopRuntimeObservability,
            ),
        };

        let (tx, _rx) = mpsc::channel(4);
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        let context = ConsumerContext::new(tx, cancel, "container-test-route".to_string());

        let result = consumer.start(context).await;
        assert!(result.is_ok());
    }

    #[test]
    fn test_global_config_constructors_and_endpoint_docker_host() {
        let global = ContainerGlobalConfig::new().with_docker_host("unix:///tmp/docker.sock");
        let mut cfg = ContainerConfig::from_uri("container:list").unwrap();
        cfg.apply_global_defaults(&global);

        let endpoint = ContainerEndpoint {
            uri: "container:list".to_string(),
            config: cfg,
        };

        assert_eq!(endpoint.docker_host(), Some("unix:///tmp/docker.sock"));

        let component = ContainerComponent::with_config(global);
        assert_eq!(component.scheme(), "container");
    }

    #[test]
    fn container_global_config_has_reconnect_policy() {
        let cfg = ContainerGlobalConfig::default();
        assert_eq!(cfg.reconnect.max_attempts, 0); // unlimited
        assert!(cfg.reconnect.enabled);
    }

    /// Regression: max_attempts=N → exactly N invocations (caught OpenSearch off-by-one 1f5c4c2a).
    /// Replicates the exact retry loop from ContainerConsumer::{start_events_consumer,start_logs_consumer}
    /// (lib.rs:~1408-1431, ~1503-1525):
    ///   attempt starts at 0, incremented on error, !should_retry(attempt), delay_for(attempt-1)
    #[tokio::test]
    async fn retry_loop_invokes_operation_exactly_max_attempts_times() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;

        let policy = NetworkRetryPolicy {
            max_attempts: 3,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 1.0,
            ..NetworkRetryPolicy::default()
        };

        let calls = Arc::new(AtomicU32::new(0));
        let calls_clone = Arc::clone(&calls);
        let mut attempt: u32 = 0;

        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                let result: Result<(), ()> = Err(());
                match result {
                    Ok(_) => {
                        break;
                    }
                    Err(_) => {
                        attempt += 1;
                        if !policy.should_retry(attempt) {
                            break;
                        }
                        let delay = policy.delay_for(attempt - 1);
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                }
            }
        })
        .await
        .expect("retry loop must finish within 30s");

        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "max_attempts=3 must yield exactly 3 invocations"
        );
    }

    // -----------------------------------------------------------------------
    // ADR-0012 (e) metric wiring regression tests
    // -----------------------------------------------------------------------

    /// Regression: events-connect exhaustion records exactly one error via
    /// the retry helper, with the `e:container:events-connect` label
    /// (operation label first — the helper has no route scope). Uses an
    /// unsupported tcp:// host to trigger the error path WITHOUT needing a
    /// real Docker daemon (connect_docker_from_host returns Err on
    /// non-unix/npipe schemes).
    #[tokio::test]
    async fn events_connect_error_increments_metrics() {
        use std::sync::Mutex;
        use std::time::Duration;

        struct RecordingMetrics(Mutex<Vec<(String, String)>>);

        impl MetricsCollector for RecordingMetrics {
            fn record_exchange_duration(&self, _: &str, _: Duration) {}
            fn increment_errors(&self, route_id: &str, error_type: &str) {
                self.0
                    .lock()
                    .unwrap()
                    .push((route_id.to_string(), error_type.to_string()));
            }
            fn increment_exchanges(&self, _: &str) {}
            fn set_queue_depth(&self, _: &str, _: usize) {}
            fn record_circuit_breaker_change(&self, _: &str, _: &str, _: &str) {}
        }

        struct RecordingRuntime {
            metrics: Arc<RecordingMetrics>,
        }

        impl HealthCheckRegistry for RecordingRuntime {
            fn force_unhealthy_for_route(&self, _: &str, _: &str, _: &str) {}
        }

        impl RuntimeObservability for RecordingRuntime {
            fn metrics(&self) -> Arc<dyn MetricsCollector> {
                self.metrics.clone()
            }
            fn health(&self) -> Arc<dyn HealthCheckRegistry> {
                Arc::new(camel_component_api::NoOpHealthCheckRegistry)
            }
        }

        let recording = Arc::new(RecordingMetrics(Mutex::new(Vec::new())));
        let rt: Arc<dyn RuntimeObservability> = Arc::new(RecordingRuntime {
            metrics: recording.clone(),
        });

        // Use unsupported tcp:// host so connect_docker_from_host() fails fast
        // without any real I/O. Disable retry so the first failure propagates
        // immediately to the Err(e) arm.
        let mut config = ContainerConfig::from_uri("container:events").unwrap();
        config.host = Some("tcp://192.0.2.1:2375".to_string());
        config.reconnect = NetworkRetryPolicy::disabled();

        let mut consumer = ContainerConsumer {
            config,
            runtime: rt,
        };

        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let cancel = tokio_util::sync::CancellationToken::new();
        let context = ConsumerContext::new(tx, cancel, "events-test-route".to_string());

        let result = consumer.start(context).await;
        assert!(result.is_err(), "expected Docker connection error");

        let errors = recording.0.lock().unwrap();
        assert_eq!(
            errors.len(),
            1,
            "expected exactly one increment_errors call"
        );
        assert_eq!(errors[0].0, "events-connect");
        assert_eq!(errors[0].1, "e:container:events-connect");
    }

    #[test]
    fn test_connect_docker_from_host_rejects_bad_scheme() {
        let err = connect_docker_from_host(Some("tcp://localhost:2375")).unwrap_err();
        match &err {
            CamelError::ProcessorError(msg) => {
                assert!(msg.contains("tcp"), "expected tcp rejection, got: {}", msg);
            }
            _ => panic!("expected ProcessorError, got: {:?}", err),
        }
    }

    #[test]
    fn test_connect_docker_from_host_accepts_unix_scheme() {
        // Validation succeeds; connection attempt fails on nonexistent socket
        let result = connect_docker_from_host(Some("unix:///nonexistent/docker.sock"));
        match result {
            Err(CamelError::ProcessorError(msg)) => {
                // bollard error should mention the socket or connection failure
                assert!(
                    msg.contains("nonexistent")
                        || msg.contains("connect")
                        || msg.contains("socket"),
                    "expected error referencing socket, got: {}",
                    msg
                );
            }
            Ok(_) => {} // Docker daemon is running on this path (unlikely in CI)
            Err(other) => panic!("unexpected error type: {:?}", other),
        }
    }

    #[test]
    fn test_connect_docker_from_host_accepts_schemeless_path() {
        // schemeless paths pass through validation
        let result = connect_docker_from_host(Some("/nonexistent/docker.sock"));
        match result {
            Err(CamelError::ProcessorError(msg)) => {
                assert!(
                    msg.contains("nonexistent")
                        || msg.contains("connect")
                        || msg.contains("socket"),
                    "expected error referencing socket, got: {}",
                    msg
                );
            }
            Ok(_) => {} // real daemon on this path (unlikely in CI)
            Err(other) => panic!("unexpected error type: {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_cleanup_respects_custom_docker_host() {
        // Track a dummy container ID so cleanup attempts connection
        track_container("test-custom-host-container".to_string());

        // Must not panic regardless of whether Docker is available.
        // The function logs errors and returns gracefully.
        cleanup_tracked_containers(Some("unix:///nonexistent/docker.sock")).await;

        // Clean up: remove the dummy ID from the tracker
        untrack_container("test-custom-host-container");
    }

    #[tokio::test]
    async fn test_cleanup_none_uses_defaults() {
        // Must not panic on empty tracker or connection failure.
        cleanup_tracked_containers(None).await;
    }

    #[test]
    fn test_container_config_header_override_defaults() {
        let config = ContainerConfig::from_uri("container:run?image=alpine").unwrap();
        assert!(!config.allow_header_overrides);
        assert!(config.allowed_bind_sources.is_empty());
    }

    #[test]
    fn test_container_config_parses_allow_header_overrides() {
        let config = ContainerConfig::from_uri("container:run?allowHeaderOverrides=true").unwrap();
        assert!(config.allow_header_overrides);

        let config = ContainerConfig::from_uri("container:run?allowHeaderOverrides=FALSE").unwrap();
        assert!(!config.allow_header_overrides);

        let err =
            ContainerConfig::from_uri("container:run?allowHeaderOverrides=maybe").unwrap_err();
        match err {
            CamelError::InvalidUri(msg) => {
                assert!(
                    msg.contains("allowHeaderOverrides"),
                    "Unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected InvalidUri, got: {:?}", other),
        }
    }

    #[test]
    fn test_container_config_parses_allowed_bind_sources() {
        let config = ContainerConfig::from_uri(
            "container:run?allowedBindSources=/srv/app,/data/list/,//srv/app/./x",
        )
        .unwrap();
        assert_eq!(
            config.allowed_bind_sources,
            vec!["/srv/app", "/data/list", "/srv/app/x"]
        );
    }

    #[test]
    fn test_container_config_rejects_invalid_allowed_bind_sources() {
        for entry in ["/", "/srv/../etc", "relative/path", "./x", "../x"] {
            let uri = format!("container:run?allowedBindSources={}", entry);
            let err = ContainerConfig::from_uri(&uri).unwrap_err();
            match err {
                CamelError::InvalidUri(msg) => {
                    assert!(
                        msg.contains("allowedBindSources"),
                        "entry '{}': unexpected error message: {}",
                        entry,
                        msg
                    );
                }
                other => panic!("entry '{}': expected InvalidUri, got: {:?}", entry, other),
            }
        }
    }

    #[test]
    fn normalize_absolute_path_rejects_root_parent_and_relative() {
        assert!(normalize_absolute_path("/").is_err());
        assert!(normalize_absolute_path("/a/../b").is_err());
        assert!(normalize_absolute_path("a/b").is_err());
        assert_eq!(normalize_absolute_path("/a//b/./c/").unwrap(), "/a/b/c");
    }

    #[test]
    fn parse_header_volumes_allows_named_volume_with_empty_allowlist() {
        let (binds, anon) = parse_header_volumes("data:/var/lib/data", &[]).unwrap();
        assert_eq!(binds, vec!["data:/var/lib/data".to_string()]);
        assert!(anon.is_empty());
    }

    #[test]
    fn parse_header_volumes_rejects_host_bind_with_empty_allowlist() {
        for entry in ["/:/host:rw", "/etc:/etc:ro"] {
            let err = parse_header_volumes(entry, &[]).unwrap_err();
            match err {
                CamelError::ProcessorError(msg) => {
                    assert!(
                        msg.contains(&format!("CamelContainerVolumes entry '{entry}'")),
                        "entry '{}': unexpected error message: {}",
                        entry,
                        msg
                    );
                    assert!(
                        msg.contains(entry),
                        "entry '{}': unexpected error message: {}",
                        entry,
                        msg
                    );
                }
                other => panic!(
                    "entry '{}': expected ProcessorError, got: {:?}",
                    entry, other
                ),
            }
        }
    }

    #[test]
    fn parse_header_volumes_rejects_root_parent_relative() {
        for entry in [
            "/:/h:rw",
            "/srv/../etc:/h",
            "./x:/y",
            "../x:/y",
            "x/y:/z",
            "~/x:/y",
            "~:/y",
        ] {
            let err = parse_header_volumes(entry, &[]).unwrap_err();
            match err {
                CamelError::ProcessorError(msg) => {
                    assert!(
                        msg.contains(entry),
                        "entry '{}': unexpected error message: {}",
                        entry,
                        msg
                    );
                    if entry == "/:/h:rw" {
                        assert!(
                            msg.contains("root source / is not allowed"),
                            "entry '{}': unexpected error message: {}",
                            entry,
                            msg
                        );
                    }
                    if entry == "/srv/../etc:/h" {
                        assert!(
                            msg.contains("source contains '..'"),
                            "entry '{}': unexpected error message: {}",
                            entry,
                            msg
                        );
                    }
                }
                other => panic!(
                    "entry '{}': expected ProcessorError, got: {:?}",
                    entry, other
                ),
            }
        }
    }

    #[test]
    fn parse_header_volumes_allows_only_listed_component_prefix() {
        let allowed = vec!["/srv/app".to_string()];
        let (binds, anon) = parse_header_volumes("/srv/app/data:/ctr", &allowed).unwrap();
        assert_eq!(binds, vec!["/srv/app/data:/ctr".to_string()]);
        assert!(anon.is_empty());

        for entry in ["/srv/application:/ctr", "/etc:/ctr"] {
            let err = parse_header_volumes(entry, &allowed).unwrap_err();
            match err {
                CamelError::ProcessorError(msg) => {
                    assert!(
                        msg.contains(entry),
                        "entry '{}': unexpected error message: {}",
                        entry,
                        msg
                    );
                }
                other => panic!(
                    "entry '{}': expected ProcessorError, got: {:?}",
                    entry, other
                ),
            }
        }
    }

    #[test]
    fn parse_header_volumes_normalizes_before_match() {
        let allowed = vec!["/srv/app".to_string()];
        let (binds, anon) = parse_header_volumes("//srv/app/./x:/ctr", &allowed).unwrap();
        assert_eq!(binds, vec!["//srv/app/./x:/ctr".to_string()]);
        assert!(anon.is_empty());
    }

    #[test]
    fn parse_header_volumes_rejects_one_char_volume_name() {
        let err = parse_header_volumes("a:/x", &[]).unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(msg.contains("a:/x"), "unexpected error message: {}", msg);
            }
            other => panic!("expected ProcessorError, got: {:?}", other),
        }
    }

    #[test]
    fn parse_header_volumes_accepts_anonymous_paths() {
        let (binds, anon) = parse_header_volumes("/tmp/cache,/tmp/logs:ro", &[]).unwrap();
        assert!(binds.is_empty());
        assert!(anon.contains(&"/tmp/cache".to_string()));
        assert!(anon.contains(&"/tmp/logs".to_string()));
    }

    #[test]
    fn parse_header_volumes_rejects_malformed_entry() {
        for entry in ["/a:/b:badmode", "/a:/b:rw:extra"] {
            let err = parse_header_volumes(entry, &[]).unwrap_err();
            match err {
                CamelError::ProcessorError(msg) => {
                    assert!(
                        msg.contains(entry),
                        "entry '{}': unexpected error message: {}",
                        entry,
                        msg
                    );
                }
                other => panic!(
                    "entry '{}': expected ProcessorError, got: {:?}",
                    entry, other
                ),
            }
        }
    }

    #[test]
    fn parse_header_volumes_accepts_named_bind_with_mode() {
        let (binds, anon) = parse_header_volumes("data:/x:ro", &[]).unwrap();
        assert_eq!(binds, vec!["data:/x:ro".to_string()]);
        assert!(anon.is_empty());
    }

    #[test]
    fn uri_options_count_parity() {
        assert_eq!(
            ContainerConfig::uri_options().len(),
            21,
            "ContainerUriConfig #[uri_param] count drifted from parser"
        );
    }

    #[test]
    fn enforce_header_override_gate_rejects_each_gated_header() {
        let config = ContainerConfig::from_uri("container:run?image=alpine").unwrap();
        for name in GATED_HEADER_OVERRIDES {
            let mut exchange = Exchange::new(Message::new(""));
            exchange
                .input
                .set_header(name, serde_json::Value::String("x".to_string()));
            let err = enforce_header_override_gate(&exchange, &config).unwrap_err();
            match err {
                CamelError::ProcessorError(msg) => {
                    assert!(
                        msg.contains(name),
                        "header '{}': unexpected error message: {}",
                        name,
                        msg
                    );
                }
                other => panic!(
                    "header '{}': expected ProcessorError, got: {:?}",
                    name, other
                ),
            }
        }
    }

    #[test]
    fn enforce_header_override_gate_allows_when_enabled() {
        let config = ContainerConfig::from_uri("container:run?allowHeaderOverrides=true").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        for name in GATED_HEADER_OVERRIDES {
            exchange
                .input
                .set_header(name, serde_json::Value::String("x".to_string()));
        }
        assert!(enforce_header_override_gate(&exchange, &config).is_ok());
    }

    #[test]
    fn enforce_header_override_gate_ignores_case_variant() {
        let config = ContainerConfig::from_uri("container:run?image=alpine").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            "camelcontainervolumes",
            serde_json::Value::String("x".to_string()),
        );
        assert!(enforce_header_override_gate(&exchange, &config).is_ok());
    }

    #[test]
    fn enforce_header_override_gate_rejects_result_container_id() {
        let default_config = ContainerConfig::from_uri("container:run?image=alpine").unwrap();
        let opt_in_config =
            ContainerConfig::from_uri("container:run?allowHeaderOverrides=true").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_CONTAINER_ID,
            serde_json::Value::String("prior-run-id".to_string()),
        );
        let err = enforce_header_override_gate(&exchange, &default_config).unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_CONTAINER_ID),
                    "unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
        assert!(enforce_header_override_gate(&exchange, &opt_in_config).is_ok());
    }

    #[test]
    fn resolve_lifecycle_container_id_falls_back_to_config() {
        let config = ContainerConfig::from_uri("container:stop?containerId=x").unwrap();
        let exchange = Exchange::new(Message::new(""));
        assert_eq!(
            resolve_lifecycle_container_id(&exchange, &config, "stop").unwrap(),
            "x"
        );

        let mut exchange_with_header = Exchange::new(Message::new(""));
        exchange_with_header.input.set_header(
            HEADER_CONTAINER_ID,
            serde_json::Value::String("h".to_string()),
        );
        assert_eq!(
            resolve_lifecycle_container_id(&exchange_with_header, &config, "stop").unwrap(),
            "h"
        );

        let config_without_id = ContainerConfig::from_uri("container:stop").unwrap();
        let err =
            resolve_lifecycle_container_id(&exchange, &config_without_id, "stop").unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_CONTAINER_ID),
                    "unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
    }

    struct RecordingDocker {
        image_present: bool,
        calls: Mutex<Vec<String>>,
        create_binds: Mutex<Vec<String>>,
    }

    impl RecordingDocker {
        fn new(image_present: bool) -> Self {
            Self {
                image_present,
                calls: Mutex::new(Vec::new()),
                create_binds: Mutex::new(Vec::new()),
            }
        }

        fn record(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }
    }

    fn mock_calls(mock: &RecordingDocker) -> Vec<String> {
        mock.calls.lock().unwrap().clone()
    }

    #[async_trait]
    impl ContainerDockerClient for RecordingDocker {
        async fn image_exists(&self, image: &str) -> Result<bool, CamelError> {
            self.record(format!("image_exists:{image}"));
            Ok(self.image_present)
        }

        async fn pull_image(&self, image: &str, _timeout_secs: u64) -> Result<(), CamelError> {
            self.record(format!("pull:{image}"));
            Ok(())
        }

        async fn create_container(
            &self,
            name: &str,
            body: ContainerCreateBody,
        ) -> Result<String, CamelError> {
            self.record(format!("create:{name}"));
            if let Some(host_config) = body.host_config
                && let Some(binds) = host_config.binds
            {
                self.create_binds.lock().unwrap().extend(binds);
            }
            Ok("mock-id".to_string())
        }

        async fn start_container(&self, id: &str) -> Result<(), CamelError> {
            self.record(format!("start:{id}"));
            Ok(())
        }

        async fn stop_container(&self, id: &str) -> Result<(), CamelError> {
            self.record(format!("stop:{id}"));
            Ok(())
        }

        async fn remove_container(&self, id: &str) -> Result<(), CamelError> {
            self.record(format!("remove:{id}"));
            Ok(())
        }

        async fn create_exec(
            &self,
            container_id: &str,
            _config: bollard::exec::CreateExecOptions<String>,
        ) -> Result<String, CamelError> {
            self.record(format!("create_exec:{container_id}"));
            Ok("mock-exec-id".to_string())
        }

        async fn run_exec(
            &self,
            exec_id: &str,
            _detach: bool,
        ) -> Result<ExecRunOutcome, CamelError> {
            self.record(format!("run_exec:{exec_id}"));
            Ok(ExecRunOutcome::Completed {
                output: "ok".to_string(),
                exit_code: 0,
            })
        }
    }

    #[tokio::test]
    async fn handler_run_default_rejects_volumes_header_without_docker_call() {
        let config = ContainerConfig::from_uri("container:run?image=nginx").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_VOLUMES,
            serde_json::Value::String("/:/host:rw".to_string()),
        );
        let mock = RecordingDocker::new(true);

        let err = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_VOLUMES),
                    "unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
        assert!(mock_calls(&mock).is_empty());
    }

    #[tokio::test]
    async fn handler_run_default_rejects_image_header_without_docker_call() {
        let config = ContainerConfig::from_uri("container:run").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_IMAGE,
            serde_json::Value::String("alpine".to_string()),
        );
        let mock = RecordingDocker::new(true);

        let err = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_IMAGE),
                    "unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
        assert!(mock_calls(&mock).is_empty());
    }

    #[tokio::test]
    async fn handler_exec_default_rejects_cmd_header_without_docker_call() {
        let config = ContainerConfig::from_uri("container:exec?containerId=c1").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange
            .input
            .set_header(HEADER_CMD, serde_json::Value::String("sh".to_string()));
        let mock = RecordingDocker::new(true);

        let err = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_CMD),
                    "unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
        assert!(mock_calls(&mock).is_empty());
    }

    #[tokio::test]
    async fn handler_run_opt_in_empty_allowlist_rejects_host_bind_accepts_named_volume() {
        let config =
            ContainerConfig::from_uri("container:run?image=nginx&allowHeaderOverrides=true")
                .unwrap();
        let mock = RecordingDocker::new(true);

        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_VOLUMES,
            serde_json::Value::String("/:/host:rw".to_string()),
        );
        let err = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_VOLUMES),
                    "unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
        assert!(
            !mock_calls(&mock)
                .iter()
                .any(|call| call.starts_with("create:")),
            "no create call expected on rejected host bind"
        );

        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_VOLUMES,
            serde_json::Value::String("data:/var/lib/data".to_string()),
        );
        let outcome = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Handled);
        {
            let binds = mock.create_binds.lock().unwrap();
            assert!(
                binds.contains(&"data:/var/lib/data".to_string()),
                "expected named volume bind, got: {:?}",
                *binds
            );
        }
        assert_eq!(
            exchange
                .input
                .header(HEADER_CONTAINER_ID)
                .and_then(|v| v.as_str()),
            Some("mock-id")
        );
        untrack_container("mock-id");
    }

    #[tokio::test]
    async fn handler_run_uri_volumes_unchanged_under_default() {
        let config = ContainerConfig::from_uri(
            "container:run?image=nginx&volumes=/host/html:/usr/share/nginx/html:ro",
        )
        .unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        let mock = RecordingDocker::new(true);

        let outcome = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Handled);
        {
            let binds = mock.create_binds.lock().unwrap();
            assert!(
                binds.contains(&"/host/html:/usr/share/nginx/html:ro".to_string()),
                "expected URI bind, got: {:?}",
                *binds
            );
        }
        untrack_container("mock-id");
    }

    #[tokio::test]
    async fn handler_run_opt_in_allowed_bind_source_accepts() {
        let config = ContainerConfig::from_uri(
            "container:run?image=nginx&allowHeaderOverrides=true&allowedBindSources=/srv/app",
        )
        .unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_VOLUMES,
            serde_json::Value::String("/srv/app/data:/ctr".to_string()),
        );
        let mock = RecordingDocker::new(true);

        let outcome = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Handled);
        {
            let binds = mock.create_binds.lock().unwrap();
            assert!(
                binds.contains(&"/srv/app/data:/ctr".to_string()),
                "expected allowed host bind, got: {:?}",
                *binds
            );
        }
        untrack_container("mock-id");
    }

    #[tokio::test]
    async fn handler_sequential_result_header_gated_then_opt_in_proceeds() {
        let run_config = ContainerConfig::from_uri("container:run?image=nginx").unwrap();
        let stop_default_config =
            ContainerConfig::from_uri("container:stop?containerId=mock-id").unwrap();
        let stop_opt_in_config = ContainerConfig::from_uri(
            "container:stop?containerId=mock-id&allowHeaderOverrides=true",
        )
        .unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        let mock = RecordingDocker::new(true);

        let outcome = dispatch_producer(&mock, &run_config, &mut exchange)
            .await
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Handled);
        assert_eq!(
            exchange
                .input
                .header(HEADER_CONTAINER_ID)
                .and_then(|v| v.as_str()),
            Some("mock-id")
        );

        let err = dispatch_producer(&mock, &stop_default_config, &mut exchange)
            .await
            .unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_CONTAINER_ID),
                    "unexpected error message: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
        assert!(
            !mock_calls(&mock)
                .iter()
                .any(|call| call.starts_with("stop:")),
            "no stop call expected when result header is gated"
        );

        let outcome = dispatch_producer(&mock, &stop_opt_in_config, &mut exchange)
            .await
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Handled);
        assert!(
            mock_calls(&mock).contains(&"stop:mock-id".to_string()),
            "expected stop:mock-id call, got: {:?}",
            mock_calls(&mock)
        );
        untrack_container("mock-id");
    }

    #[tokio::test]
    async fn handler_exec_uri_only_default_succeeds() {
        let config =
            ContainerConfig::from_uri("container:exec?containerId=c1&cmd=echo hi").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        let mock = RecordingDocker::new(false);

        let outcome = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Handled);
        let calls = mock_calls(&mock);
        assert!(
            calls.contains(&"create_exec:c1".to_string()),
            "expected create_exec:c1 call, got: {:?}",
            calls
        );
        assert!(
            calls.iter().any(|call| call.starts_with("run_exec:")),
            "expected a run_exec call, got: {:?}",
            calls
        );
        match &exchange.input.body {
            Body::Text(text) => assert_eq!(text, "ok"),
            other => panic!("expected Body::Text(\"ok\"), got: {:?}", other),
        }
        assert_eq!(
            exchange
                .input
                .header(HEADER_EXIT_CODE)
                .and_then(|v| v.as_i64()),
            Some(0)
        );
    }

    #[tokio::test]
    async fn handler_gate_fires_before_operation_resolution() {
        let config = ContainerConfig::from_uri("container:run?image=nginx").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        exchange.input.set_header(
            HEADER_ACTION,
            serde_json::Value::String("bogus".to_string()),
        );
        let mock = RecordingDocker::new(false);

        let err = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap_err();
        match err {
            CamelError::ProcessorError(msg) => {
                assert!(
                    msg.contains(HEADER_ACTION),
                    "unexpected error message: {}",
                    msg
                );
                assert!(
                    !msg.contains("Unknown container operation"),
                    "gate must fire before operation resolution, got: {}",
                    msg
                );
            }
            other => panic!("Expected ProcessorError, got: {:?}", other),
        }
        assert!(mock_calls(&mock).is_empty());
    }

    #[tokio::test]
    async fn handler_lifecycle_stop_uses_config_container_id_without_header() {
        let config = ContainerConfig::from_uri("container:stop?containerId=x").unwrap();
        let mut exchange = Exchange::new(Message::new(""));
        let mock = RecordingDocker::new(false);

        let outcome = dispatch_producer(&mock, &config, &mut exchange)
            .await
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Handled);
        assert!(
            mock_calls(&mock).contains(&"stop:x".to_string()),
            "expected stop:x call, got: {:?}",
            mock_calls(&mock)
        );
    }
}
