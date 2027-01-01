//! Per-world capability allowlist for WASM host functions.
//!
//! Controls which host operations a WASM guest can invoke based on the
//! plugin kind. Policy worlds (AuthorizationPolicy, SecurityPolicy) get a
//! fully denied set — they cannot call `camel_call`, `camel_poll`,
//! `host_store`, or `host_load`. Processor and Bean worlds get an
//! explicitly-configured scheme allowlist (fail-closed: empty by default).

use std::collections::HashSet;

/// Extract the scheme before the first `:` using the `parse_uri` grammar rule:
/// the delegate must contain `':'`, and its scheme part must be non-empty with
/// only ASCII alphanumeric or `-` characters (`camel-endpoint/src/uri.rs`).
fn valid_scheme(s: &str) -> bool {
    let Some((scheme, _rest)) = s.split_once(':') else {
        return false;
    };
    !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Authorize a guest-supplied URI for `camel_call` / `camel_poll`, checking
/// EVERY wrapper layer's scheme against the guest's allowlist.
///
/// Delegating wrapper URIs (`master:<lock>:<delegate>`) are unwrapped with the
/// single wrapper grammar shared with `camel-core`
/// (`camel_component_api::wrapper_uri`): the outer wrapper scheme AND the
/// delegate scheme must both be allowlisted. Malformed wrappers, delegates
/// without a valid scheme, and nested chains are denied fail-closed regardless
/// of allowlist contents. New error messages are fixed URI-free strings (the
/// allowlist-denial message names only the offending scheme), because
/// `redact_url_fail_closed` preserves a malformed scheme verbatim.
pub(crate) fn check_call_capability(
    caps: &WasmCapabilities,
    uri: &str,
) -> Result<(), crate::bindings::camel::plugin::types::WasmError> {
    use crate::bindings::camel::plugin::types::WasmError;
    use camel_component_api::wrapper_uri::{is_wrapper_scheme, unwrap_delegate_uri};

    let outer = uri.split(':').next().unwrap_or("");
    if outer.is_empty() {
        return Err(WasmError::ProcessorError(
            "invalid URI (no scheme)".to_string(),
        ));
    }

    if is_wrapper_scheme(outer) {
        let delegate = unwrap_delegate_uri(uri).ok_or_else(|| {
            WasmError::ProcessorError(
                "camel call denied: malformed wrapper URI (expected master:<lock>:<delegate>)"
                    .to_string(),
            )
        })?;
        if !valid_scheme(delegate) {
            return Err(WasmError::ProcessorError(
                "camel call denied: malformed wrapper delegate URI: missing or invalid scheme"
                    .to_string(),
            ));
        }
        let delegate_scheme = delegate.split(':').next().unwrap_or("");
        if is_wrapper_scheme(delegate_scheme) {
            if unwrap_delegate_uri(delegate).is_some() {
                return Err(WasmError::ProcessorError(
                    "camel call denied: nested wrapper chains are not supported".to_string(),
                ));
            }
            return Err(WasmError::ProcessorError(
                "camel call denied: malformed wrapper URI (expected master:<lock>:<delegate>)"
                    .to_string(),
            ));
        }
        for layer in [outer, delegate_scheme] {
            if !caps.can_call(layer) {
                return Err(WasmError::ProcessorError(format!(
                    "camel call denied: scheme '{layer}' not in capability allowlist"
                )));
            }
        }
        return Ok(());
    }

    if !caps.can_call(outer) {
        return Err(WasmError::ProcessorError(format!(
            "camel call denied: scheme '{outer}' not in capability allowlist"
        )));
    }
    Ok(())
}

/// Per-world capability allowlist.
#[derive(Clone, Debug, Default)]
pub struct WasmCapabilities {
    /// URI schemes the guest may call via `camel_call` / `camel_poll`.
    /// Empty set = deny all (fail-closed).
    pub call_schemes: HashSet<String>,
    /// Whether `host_store` / `host_load` are available.
    pub host_kv: bool,
}

impl WasmCapabilities {
    /// Check whether a URI scheme may be called.
    pub fn can_call(&self, scheme: &str) -> bool {
        self.call_schemes.contains(scheme)
    }

    /// Policy world capabilities — everything denied.
    pub fn denied() -> Self {
        Self::default()
    }

    /// Build capabilities from a comma-separated scheme list (e.g. "log,direct").
    /// host_kv defaults to true for Processor/Bean (trusted plugin kinds).
    pub fn from_scheme_list(schemes: &str) -> Self {
        let call_schemes = schemes
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        Self {
            call_schemes,
            host_kv: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_capabilities_block_all_calls() {
        let caps = WasmCapabilities::denied();
        assert!(!caps.can_call("log"));
        assert!(!caps.can_call("direct"));
        assert!(!caps.host_kv);
    }

    #[test]
    fn from_scheme_list_grants_listed_schemes() {
        let caps = WasmCapabilities::from_scheme_list("log,direct,file");
        assert!(caps.can_call("log"));
        assert!(caps.can_call("direct"));
        assert!(caps.can_call("file"));
        assert!(!caps.can_call("kafka"));
        assert!(caps.host_kv);
    }

    #[test]
    fn from_scheme_list_empty_is_denied() {
        let caps = WasmCapabilities::from_scheme_list("");
        assert!(caps.call_schemes.is_empty());
        assert!(!caps.can_call("anything"));
    }

    #[test]
    fn from_scheme_list_trims_whitespace() {
        let caps = WasmCapabilities::from_scheme_list(" log , direct ");
        assert!(caps.can_call("log"));
        assert!(caps.can_call("direct"));
    }

    #[test]
    fn default_is_fail_closed() {
        let caps = WasmCapabilities::default();
        assert!(caps.call_schemes.is_empty());
        assert!(!caps.host_kv);
    }

    #[test]
    fn outer_only_denies_wrapped_file() {
        let caps = WasmCapabilities::from_scheme_list("master");
        let err = check_call_capability(&caps, "master:l:file:/x")
            .expect_err("delegate scheme outside allowlist must be denied");
        let msg = format!("{err:?}");
        assert!(
            msg.contains("file"),
            "expected delegate scheme in error: {msg}"
        );
        assert!(msg.contains("denied"), "expected denied marker: {msg}");
    }

    #[test]
    fn both_granted_allows_wrapped_file() {
        let caps = WasmCapabilities::from_scheme_list("master,file");
        assert!(check_call_capability(&caps, "master:l:file:/x").is_ok());
    }

    #[test]
    fn nested_wrapper_chain_denied() {
        let caps = WasmCapabilities::from_scheme_list("master,log");
        let err = check_call_capability(&caps, "master:a:master:b:log:x")
            .expect_err("nested wrapper chain must be denied");
        assert!(
            format!("{err:?}").contains("nested"),
            "expected nested-chain denial: {err:?}"
        );
    }

    #[test]
    fn malformed_wrapper_denied() {
        let caps = WasmCapabilities::from_scheme_list("master");
        for uri in [
            "master:lock",
            "master::file:/x",
            "master:l:",
            "master:l:noscheme",
            "master:l:bad_scheme:/x",
        ] {
            let err =
                check_call_capability(&caps, uri).expect_err("malformed wrapper must be denied");
            let msg = format!("{err:?}");
            assert!(
                msg.contains("malformed"),
                "uri={uri:?} expected malformed-wrapper denial: {msg}"
            );
            if uri == "master:l:bad_scheme:/x" {
                assert!(
                    !msg.contains("bad_scheme"),
                    "new error messages must not echo raw URI scheme: {msg}"
                );
            }
        }
    }

    #[test]
    fn plain_uri_allowed_and_denied() {
        let caps = WasmCapabilities::from_scheme_list("log");
        assert!(check_call_capability(&caps, "log:info").is_ok());
        let err = check_call_capability(&caps, "file:/x")
            .expect_err("file scheme outside allowlist must be denied");
        let msg = format!("{err:?}");
        assert!(msg.contains("file"), "expected denied scheme: {msg}");
        let err = check_call_capability(&caps, "").expect_err("empty URI must be rejected");
        assert!(
            format!("{err:?}").contains("invalid URI"),
            "expected invalid URI error: {err:?}"
        );
    }
}
