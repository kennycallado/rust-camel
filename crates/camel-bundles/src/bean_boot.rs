//! Shared WASM-bean boot seam (openspec change `test-camel-toml-beans`).
//!
//! [`load_config_wasm_beans`] registers every `[<profile>.beans.*]` WASM
//! plugin of a [`CamelConfig`](camel_config::config::CamelConfig) on a
//! prepared [`CamelContext`](camel_core::CamelContext). `camel run` and the
//! FULL scenario-tier boot both call this one helper before route
//! compilation, so a route step naming a configured bean resolves the same
//! way on both paths.
//!
//! [`boot`](crate::boot) itself still registers components only; bean
//! loading is a separate call because it needs the context (registry,
//! metrics, shutdown slot) and the optional beans registry.
//!
//! Every failure returns a [`WasmBeanLoadError`]; the crate never terminates
//! the process.

use std::path::{Path, PathBuf};

/// Validates a `plugins_dir` config value relative to `camel_root`.
///
/// Rejects empty strings, absolute paths, and any path containing `ParentDir` (`..`) components.
/// Also verifies that the resolved path stays within `camel_root` (catches symlink escapes).
pub fn validate_plugins_dir(camel_root: &Path, dir: &str) -> Result<(), String> {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return Err("plugins_dir must not be empty".to_string());
    }

    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(format!(
            "plugins_dir must be a relative path, got '{}'",
            dir
        ));
    }

    // Reject any ParentDir (..) component using Path::components()
    for component in path.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(format!("plugins_dir must not contain '..', got '{}'", dir));
        }
    }

    // Containment check via canonicalization
    let canonical_root = camel_root
        .canonicalize()
        .map_err(|e| format!("failed to canonicalize project root: {e}"))?;

    let candidate = camel_root.join(trimmed);

    // Try to canonicalize the candidate directly
    if let Ok(canonical_candidate) = candidate.canonicalize() {
        if !canonical_candidate.starts_with(&canonical_root) {
            return Err("plugins_dir resolves outside project root".to_string());
        }
        return Ok(());
    }

    // Candidate doesn't exist yet — walk up ancestors until we find one that does
    let mut ancestor = candidate.as_path();
    let mut suffix = PathBuf::new();
    loop {
        if ancestor.exists() {
            match ancestor.canonicalize() {
                Ok(canonical_ancestor) => {
                    let resolved = canonical_ancestor.join(&suffix);
                    if !resolved.starts_with(&canonical_root) {
                        return Err("plugins_dir resolves outside project root".to_string());
                    }
                    return Ok(());
                }
                Err(e) => {
                    return Err(format!(
                        "failed to canonicalize ancestor '{}': {e}",
                        ancestor.display()
                    ));
                }
            }
        }
        if let Some(parent) = ancestor.parent() {
            if let Some(file_name) = ancestor.file_name() {
                // Prepend this component to the suffix
                let mut new_suffix = PathBuf::from(file_name);
                if !suffix.as_os_str().is_empty() {
                    new_suffix.push(&suffix);
                }
                suffix = new_suffix;
                ancestor = parent;
            } else {
                return Err("no existing ancestor found for plugins_dir".to_string());
            }
        } else {
            return Err("no existing ancestor found for plugins_dir".to_string());
        }
    }
}

/// Reads the configured `[components.wasm] plugins_dir`, falling back to
/// `"plugins"` exactly like `camel run` always did.
#[cfg(any(feature = "wasm", test))]
fn plugins_dir_from(config: &camel_config::config::CamelConfig) -> String {
    config
        .components
        .raw
        .get("wasm")
        .and_then(|v| v.get("plugins_dir"))
        .and_then(|v| v.as_str())
        .unwrap_or("plugins")
        .to_string()
}

/// Failure of [`load_config_wasm_beans`].
///
/// Each `Display` text is the exact `eprintln!` message `camel run` produced
/// inline before this seam was extracted; the CLI prints the error and exits
/// 1, preserving the observable output byte for byte.
///
/// `LockPoisoned` is the one documented exception: the inline loader used
/// `.expect("beans registry lock")`, so a poisoned beans registry panicked
/// (exit 101). The helper returns this variant instead, and the CLI prints
/// "[`Display`]" and exits 1 — same message shape, different exit code.
#[cfg(feature = "wasm")]
#[derive(Debug)]
pub enum WasmBeanLoadError {
    /// `plugins_dir` failed [`validate_plugins_dir`].
    InvalidPluginsDir(String),
    /// The plugin name carries characters outside `[alphanumeric_-]`.
    InvalidPluginName { plugin: String },
    /// The plugins directory does not exist / cannot be canonicalized.
    PluginsDirNotFound { dir: String },
    /// The plugin's `.wasm` file does not exist / cannot be canonicalized.
    PluginNotFound { path: String },
    /// The canonical plugin path leaves the canonical plugins directory.
    PathEscape { plugin: String },
    /// The WASM module failed to load.
    LoadFailed { bean: String, source: String },
    /// The beans registry rejected the bean.
    RegisterFailed { bean: String, source: String },
    /// The beans registry mutex was poisoned.
    LockPoisoned { bean: String },
}

#[cfg(feature = "wasm")]
impl std::fmt::Display for WasmBeanLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPluginsDir(e) => write!(f, "Error: invalid plugins_dir: {e}"),
            Self::InvalidPluginName { plugin } => write!(
                f,
                "Invalid bean plugin name '{plugin}': must be alphanumeric with - or _"
            ),
            Self::PluginsDirNotFound { dir } => write!(f, "Plugins directory not found: {dir}"),
            Self::PluginNotFound { path } => write!(f, "WASM bean plugin not found: {path}"),
            Self::PathEscape { plugin } => {
                write!(f, "Bean plugin path escapes plugins directory: {plugin}")
            }
            Self::LoadFailed { bean, source } => {
                write!(f, "Failed to load WASM bean '{bean}': {source}")
            }
            Self::RegisterFailed { bean, source } => {
                write!(f, "Bean registration failed for '{bean}': {source}")
            }
            Self::LockPoisoned { bean } => write!(
                f,
                "Bean registration failed for '{bean}': beans registry lock poisoned"
            ),
        }
    }
}

#[cfg(feature = "wasm")]
impl std::error::Error for WasmBeanLoadError {}

/// Register every `[<profile>.beans.*]` WASM plugin of `config` on `ctx`.
///
/// Behavior is the extracted `camel run` block, unchanged: validate
/// `plugins_dir` against `project_root`, then per bean log, check the plugin
/// name charset, resolve and canonicalize the `.wasm` path inside the
/// plugins directory, load the module with the bean's limits and config,
/// and register it in `bean_registry`.
#[cfg(feature = "wasm")]
pub async fn load_config_wasm_beans(
    ctx: &mut camel_core::CamelContext,
    bean_registry: &std::sync::Arc<std::sync::Mutex<camel_bean::BeanRegistry>>,
    config: &camel_config::config::CamelConfig,
    project_root: &Path,
) -> Result<(), WasmBeanLoadError> {
    use camel_bean::BeanProcessor;

    let plugins_dir_raw = plugins_dir_from(config);
    validate_plugins_dir(project_root, &plugins_dir_raw)
        .map_err(WasmBeanLoadError::InvalidPluginsDir)?;
    let plugins_dir = project_root.join(&plugins_dir_raw);
    let component_registry = ctx.registry_arc();
    for (bean_name, bean_cfg) in &config.beans {
        tracing::info!(bean = %bean_name, plugin = %bean_cfg.plugin, "registering WASM bean");

        if !bean_cfg
            .plugin
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            return Err(WasmBeanLoadError::InvalidPluginName {
                plugin: bean_cfg.plugin.clone(),
            });
        }

        let wasm_path = plugins_dir.join(format!("{}.wasm", bean_cfg.plugin));
        let canonical_plugins =
            plugins_dir
                .canonicalize()
                .map_err(|_| WasmBeanLoadError::PluginsDirNotFound {
                    dir: plugins_dir.display().to_string(),
                })?;
        let canonical_path =
            wasm_path
                .canonicalize()
                .map_err(|_| WasmBeanLoadError::PluginNotFound {
                    path: wasm_path.display().to_string(),
                })?;
        if !canonical_path.starts_with(&canonical_plugins) {
            return Err(WasmBeanLoadError::PathEscape {
                plugin: bean_cfg.plugin.clone(),
            });
        }
        let wasm_config = camel_component_wasm::config::WasmConfig::from_limits(&bean_cfg.limits);
        let wasm_bean = camel_component_wasm::bean::WasmBean::new(
            &wasm_path,
            wasm_config,
            std::sync::Arc::new(
                camel_core::RegistryComponentContext::new(
                    component_registry.clone(),
                    Some(ctx.metrics()),
                    config.observability.metrics.components_enabled(),
                )
                .with_component_metric_levers(
                    config.observability.metrics.component_metrics_levers(),
                )
                // Bind to the context's shutdown-token slot so wasm
                // beans resolve the CURRENT boot's token per call
                // (fresh across stop/start restarts).
                .with_shutdown_slot(ctx.shutdown_token_slot()),
            ),
            bean_cfg.config.clone(),
        )
        .await
        .map_err(|e| WasmBeanLoadError::LoadFailed {
            bean: bean_name.clone(),
            source: e.to_string(),
        })?;
        tracing::info!(
            bean = %bean_name,
            plugin = %bean_cfg.plugin,
            methods = ?wasm_bean.methods(),
            "WASM bean loaded"
        );
        bean_registry
            .lock()
            .map_err(|_| WasmBeanLoadError::LockPoisoned {
                bean: bean_name.clone(),
            })?
            .register(bean_name, wasm_bean)
            .map_err(|e| WasmBeanLoadError::RegisterFailed {
                bean: bean_name.clone(),
                source: e.to_string(),
            })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // validate_plugins_dir tests
    #[test]
    fn validate_plugins_dir_rejects_absolute_path() {
        let root = tempfile::tempdir().expect("tempdir");
        let err = super::validate_plugins_dir(root.path(), "/tmp/plugins").unwrap_err();
        assert!(err.contains("relative path"), "got: {err}");
    }

    #[test]
    fn validate_plugins_dir_rejects_parentdir_component() {
        let root = tempfile::tempdir().expect("tempdir");
        let err = super::validate_plugins_dir(root.path(), "../other").unwrap_err();
        assert!(err.contains("'..'"), "got: {err}");
    }

    #[test]
    fn validate_plugins_dir_rejects_parentdir_mid_path() {
        let root = tempfile::tempdir().expect("tempdir");
        let err = super::validate_plugins_dir(root.path(), "foo/../bar").unwrap_err();
        assert!(err.contains("'..'"), "got: {err}");
    }

    #[test]
    fn validate_plugins_dir_rejects_empty_string() {
        let root = tempfile::tempdir().expect("tempdir");
        let err = super::validate_plugins_dir(root.path(), "").unwrap_err();
        assert!(err.contains("empty"), "got: {err}");
    }

    #[test]
    fn validate_plugins_dir_accepts_simple_relative() {
        let root = tempfile::tempdir().expect("tempdir");
        super::validate_plugins_dir(root.path(), "plugins").expect("should accept");
    }

    #[test]
    fn validate_plugins_dir_accepts_nested_relative() {
        let root = tempfile::tempdir().expect("tempdir");
        super::validate_plugins_dir(root.path(), ".camel/plugins").expect("should accept");
    }

    #[cfg(unix)]
    #[test]
    fn validate_plugins_dir_rejects_symlink_escape() {
        let root = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir outside");
        let link = root.path().join("link");
        std::os::unix::fs::symlink(outside.path(), &link).expect("symlink");
        let err = super::validate_plugins_dir(root.path(), "link/escape").unwrap_err();
        assert!(err.contains("outside project root"), "got: {err}");
    }

    #[cfg(unix)]
    #[test]
    fn validate_plugins_dir_rejects_symlink_escape_missing_target() {
        let root = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir outside");
        let link = root.path().join("link");
        std::os::unix::fs::symlink(outside.path(), &link).expect("symlink");
        let err = super::validate_plugins_dir(root.path(), "link/sub/deep").unwrap_err();
        assert!(err.contains("outside project root"), "got: {err}");
    }

    /// `plugins_dir_from` reproduces the inline `camel run` read: no
    /// `[components.wasm] plugins_dir` means the `"plugins"` default.
    #[test]
    fn plugins_dir_defaults_to_plugins() {
        let config = camel_config::config::CamelConfig::default();
        assert_eq!(super::plugins_dir_from(&config), "plugins");
    }

    /// The `Display` texts are the contract: each one is byte-identical to
    /// the `eprintln!` the inline `camel run` loader emitted.
    #[cfg(feature = "wasm")]
    #[test]
    fn display_texts_match_run_rs_messages() {
        let cases = [
            (
                super::WasmBeanLoadError::InvalidPluginsDir("empty".to_string()),
                "Error: invalid plugins_dir: empty",
            ),
            (
                super::WasmBeanLoadError::InvalidPluginName {
                    plugin: "bad.name".to_string(),
                },
                "Invalid bean plugin name 'bad.name': must be alphanumeric with - or _",
            ),
            (
                super::WasmBeanLoadError::PluginsDirNotFound {
                    dir: "/x/plugins".to_string(),
                },
                "Plugins directory not found: /x/plugins",
            ),
            (
                super::WasmBeanLoadError::PluginNotFound {
                    path: "/x/plugins/a.wasm".to_string(),
                },
                "WASM bean plugin not found: /x/plugins/a.wasm",
            ),
            (
                super::WasmBeanLoadError::PathEscape {
                    plugin: "evil".to_string(),
                },
                "Bean plugin path escapes plugins directory: evil",
            ),
            (
                super::WasmBeanLoadError::LoadFailed {
                    bean: "b".to_string(),
                    source: "io".to_string(),
                },
                "Failed to load WASM bean 'b': io",
            ),
            (
                super::WasmBeanLoadError::RegisterFailed {
                    bean: "b".to_string(),
                    source: "dup".to_string(),
                },
                "Bean registration failed for 'b': dup",
            ),
            (
                super::WasmBeanLoadError::LockPoisoned {
                    bean: "b".to_string(),
                },
                "Bean registration failed for 'b': beans registry lock poisoned",
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected);
        }
    }
}
