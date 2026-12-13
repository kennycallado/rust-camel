//! camel-component-exec — fail-closed system command execution component.

pub mod audit;
pub mod bundle;
pub mod config;
pub mod endpoint;
pub mod error;
pub mod headers;
pub mod policy;
pub mod process;
pub mod producer;

pub use audit::ExecAuditEvent;
pub use bundle::ExecBundle;
pub use config::{ArgPolicy, EnvPolicy, ExecGlobalConfig, ExecProfile, OutputMode, Sandbox};
pub use endpoint::ExecEndpoint;
pub use endpoint::ExecResultBody;
pub use error::ExecError;
pub use producer::{ExecProducer, ExecResult};

use std::sync::Arc;

use async_trait::async_trait;
use camel_component_api::{CamelError, Component, ComponentContext, Endpoint};

use crate::endpoint::parse_exec_query;

/// Factory for `exec:{profile-name}` endpoints.
///
/// Holds the validated global config (including startup-pinned canonical
/// workspace root) and creates `ExecEndpoint` instances that resolve to
/// the named profile.
pub struct ExecComponent {
    config: Arc<ExecGlobalConfig>,
}

impl ExecComponent {
    /// Create a new ExecComponent from global config.
    ///
    /// The config should already be validated via
    /// `ExecGlobalConfig::validate()` (the `ExecBundle` does this during
    /// `from_toml`).
    pub fn new(config: ExecGlobalConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }
}

#[async_trait]
impl Component for ExecComponent {
    fn scheme(&self) -> &str {
        "exec"
    }

    fn create_endpoint(
        &self,
        uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        // URI form: exec:{profile-name}
        let profile_name = uri.strip_prefix("exec:").ok_or_else(|| {
            // Audit 2026-08-31 F5-4: echo through the canonical redactor.
            CamelError::InvalidUri(format!(
                "exec uri must start with 'exec:': '{}'",
                camel_api::redact::redact_url_fail_closed(uri)
            ))
        })?;

        // Split the optional query string off the profile name. The query is
        // parsed BEFORE the profile lookup so a malformed query on an unknown
        // profile still surfaces as InvalidUri, never EndpointCreationFailed.
        let (profile_name, query) = match profile_name.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (profile_name, None),
        };
        let result_body = match query {
            None | Some("") => ExecResultBody::Json,
            Some(q) => parse_exec_query(uri, q)?,
        };

        if profile_name.is_empty() {
            return Err(CamelError::InvalidUri("exec: profile name required".into()));
        }

        // Fail-fast: verify the profile exists at endpoint creation time,
        // not deferred to producer call.
        if self.config.profile(profile_name).is_none() {
            return Err(CamelError::EndpointCreationFailed(format!(
                "exec profile {profile_name:?} not configured"
            )));
        }

        Ok(Box::new(
            ExecEndpoint::new(
                uri.to_string(),
                profile_name.to_string(),
                Arc::clone(&self.config),
            )
            .with_result_body(result_body),
        ))
    }
}
