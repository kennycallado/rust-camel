//! Wrapper-URI grammar — the ONE wrapper grammar (`master:<lock>:<delegate>`).
//!
//! Mirrors `MasterUriConfig::parse` (`camel-master/src/config.rs`): a wrapper
//! URI must have a non-empty lock and a non-empty delegate (`splitn(3, ':')`),
//! and the outer scheme comparison is exact against lowercase `"master"`
//! (case-sensitive). Shared by `camel-core` route classification and the wasm
//! host call gate.

/// Wrapper (delegating) consumer schemes: the component's consumer forwards
/// consumption to a nested delegate URI carried inside the `from` URI, so the
/// route's EFFECTIVE consumer is the delegate's.
///
/// `master` is the repo's only such component —
/// `master:<lock-name>:<delegate-uri>`, parsed by
/// `MasterUriConfig::parse` (`camel-master/src/config.rs`). Add a scheme here
/// when a component starts a nested consumer on a delegate URI (the parse
/// shape must then also be extended below).
pub const WRAPPER_SCHEMES: [&str; 1] = ["master"];

/// Maximum wrapper nesting (`master:a:master:b:http://…`). A chain deeper than
/// this stays wrapped so a pathological URI terminates: plan compilation
/// rejects it with a route-naming error, while the strict terminal-scheme
/// helpers (`route_is_http_consumer`, `bind_key_from_uri`) classify the
/// remaining wrapper as non-HTTP / non-listener (fail-closed).
pub const MAX_WRAPPER_DEPTH: usize = 8;

/// `true` when `scheme` is one of the delegating [`WRAPPER_SCHEMES`].
pub fn is_wrapper_scheme(scheme: &str) -> bool {
    WRAPPER_SCHEMES.contains(&scheme)
}

/// Strip ONE wrapper layer, returning the delegate URI.
///
/// Mirrors `MasterUriConfig::parse` (`camel-master/src/config.rs`):
/// `splitn(3, ':')` — wrapper scheme, wrapper argument (the lock name), then
/// the delegate URI verbatim (which may itself be wrapped, or contain `:` in
/// its authority). A malformed wrapper URI (`master:lock` with no delegate,
/// empty args) does NOT unwrap: it stays whatever the wrapper scheme is.
pub fn unwrap_delegate_uri(uri: &str) -> Option<&str> {
    let mut parts = uri.splitn(3, ':');
    let scheme = parts.next()?;
    if !is_wrapper_scheme(scheme) {
        return None;
    }
    let wrapper_arg = parts.next()?;
    let delegate = parts.next()?;
    if wrapper_arg.is_empty() || delegate.is_empty() {
        return None;
    }
    Some(delegate)
}

/// Resolve the EFFECTIVE consumer URI by unwrapping delegating wrapper layers
/// (`master:<lock>:http://…` → `http://…`).
///
/// Termination is the [`MAX_WRAPPER_DEPTH`] bound (the cycle guard): each
/// layer strips its own prefix; a chain still wrapped at the bound returns
/// the remaining wrapper URI (plan compilation rejects it with a route-naming
/// error, and strict terminal-scheme helpers treat it as non-HTTP /
/// non-listener, fail-closed) instead of recursing forever. Anything not a
/// recognised wrapper is terminal and returned verbatim.
pub fn effective_consumer_uri(uri: &str) -> &str {
    let mut current = uri;
    for _ in 0..MAX_WRAPPER_DEPTH {
        let Some(delegate) = unwrap_delegate_uri(current) else {
            break;
        };
        current = delegate;
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwrap_delegate_splits_wrapper() {
        assert_eq!(unwrap_delegate_uri("master:l:file:/x"), Some("file:/x"));
        assert_eq!(
            unwrap_delegate_uri("master:a:http://h/x?q=1"),
            Some("http://h/x?q=1")
        );
        assert_eq!(unwrap_delegate_uri("file:/x"), None);
        assert_eq!(unwrap_delegate_uri("master:lock"), None);
        assert_eq!(unwrap_delegate_uri("master::file:/x"), None);
        assert_eq!(unwrap_delegate_uri("master:l:"), None);
        assert_eq!(unwrap_delegate_uri("Master:l:file:/x"), None);
    }

    #[test]
    fn effective_consumer_uri_unwraps_to_terminal() {
        assert_eq!(
            effective_consumer_uri("master:a:master:a:master:a:seda:jobs"),
            "seda:jobs"
        );

        let mut over = String::from("http://h/x");
        for _ in 0..MAX_WRAPPER_DEPTH + 2 {
            over = format!("master:a:{over}");
        }
        let result = effective_consumer_uri(&over);
        assert_ne!(result, "http://h/x");
        assert!(unwrap_delegate_uri(result).is_some());

        let mut exact = String::from("http://h/x");
        for _ in 0..MAX_WRAPPER_DEPTH {
            exact = format!("master:a:{exact}");
        }
        assert_eq!(effective_consumer_uri(&exact), "http://h/x");
    }
}
