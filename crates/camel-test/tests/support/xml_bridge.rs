#![allow(dead_code)]

//! Support utilities for integration tests that need the xml-bridge binary.
//!
//! Selection order for the suite helpers ([`resolve_xml_bridge_binary`],
//! [`require_xml_bridge_binary`], [`require_worktree_native_bridge`]):
//!
//! 1. `CAMEL_XML_BRIDGE_BINARY_PATH`, when set, is authoritative: an empty
//!    value, a path that is not an existing file, or a non-Unicode value is a
//!    hard failure naming the variable and the offending value. It never
//!    falls back to an alias, the worktree build, or a skip.
//! 2. When the selector is unset, the worktree-native binary at
//!    `bridges/xml/build/native/xml-bridge` (built by
//!    `cargo xtask build-xml-bridge`, derived from this crate's manifest dir)
//!    is the fallback when it is an existing file.
//!
//! The xml helpers honor no `XML_BRIDGE_PATH` alias (unlike the cxf helpers).
//! When the selector is unset and no native build exists, the require helpers
//! keep a provisioning panic naming the variable and the build/export commands
//! as a defensive backstop for gate-bypassed callers; the suite gates normally
//! print one `SKIP` line and exit 0 first.
//!
//! Suites that construct the component without an injected path (validator,
//! xerces diagnostics) rely on `camel-bridge`'s canonical resolution order
//! (`bridge-binary-resolution`: env override → workspace build → cache →
//! download); with the worktree build present the workspace build wins and
//! nothing is cached or downloaded.
//!
//! Accepted trade-off: the unset-state native fallback trusts the worktree
//! build's currency — a stale `bridges/xml/build/native/xml-bridge` from
//! before a `BRIDGE_VERSION` bump is used as-is. The set-selector path stays
//! strict, and [`require_worktree_native_bridge`] additionally requires the
//! set selector to resolve to the same file as the worktree-native build.
//!
//! Mission 528's "hard failure without SKIP" outcome for the
//! selector-unset/native-present state is superseded by rc-h23d0.
//!
//! [`xml_bridge_binary_or_skip`] is the separate env-only per-case helper for
//! `mtls_bridge_test`; it intentionally keeps its per-case skip semantics and
//! does not consult the worktree-native fallback.
use std::path::PathBuf;

pub const ENV_CAMEL: &str = "CAMEL_XML_BRIDGE_BINARY_PATH";

/// Converts a configured selector value into an existing-file path, or panics
/// naming the selector and the offending value.
///
/// A selector that is present is authoritative: an empty or nonexistent value
/// never falls back to the worktree-native binary, and is never a skip.
fn selector_file(value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    assert!(
        path.is_file(),
        "{ENV_CAMEL} is set to {value:?}, which is not an existing file. \
         Provision with `cargo xtask build-xml-bridge`, then \
         `export {ENV_CAMEL}=\"$PWD/bridges/xml/build/native/xml-bridge\"`."
    );
    path
}

/// Resolves the xml-bridge binary for the current workspace root.
///
/// Thin delegate to [`resolve_xml_bridge_binary_from_root`] using
/// [`find_workspace_root`].
pub fn resolve_xml_bridge_binary() -> Option<PathBuf> {
    resolve_xml_bridge_binary_from_root(find_workspace_root().as_deref())
}

/// Resolves the xml-bridge binary against an injected workspace root.
///
/// `CAMEL_XML_BRIDGE_BINARY_PATH` is authoritative when set: an empty,
/// nonexistent, or non-Unicode value panics naming the variable and the
/// offending value — never a silent `None` and never a fallback. When the
/// variable is unset, returns the worktree-native path under `root` if it is
/// an existing file, else `None`. `None` therefore uniquely means "selector
/// unset AND no worktree-native build". The `XML_BRIDGE_PATH` alias is never
/// consulted.
pub fn resolve_xml_bridge_binary_from_root(root: Option<&std::path::Path>) -> Option<PathBuf> {
    let native = root.map(|r| r.join("bridges/xml/build/native/xml-bridge"));
    match std::env::var(ENV_CAMEL) {
        Ok(value) => Some(selector_file(&value)),
        Err(std::env::VarError::NotPresent) => native.filter(|path| path.is_file()),
        Err(std::env::VarError::NotUnicode(value)) => panic!(
            "{ENV_CAMEL} is set to a non-Unicode value {value:?}; \
             expected a path to the xml-bridge binary."
        ),
    }
}

/// Ensures the xml-bridge binary for the current workspace root is present.
///
/// Thin delegate to [`require_xml_bridge_binary_from_root`] using
/// [`find_workspace_root`].
pub fn require_xml_bridge_binary() -> PathBuf {
    require_xml_bridge_binary_from_root(find_workspace_root().as_deref())
}

/// Ensures the xml-bridge binary resolves against an injected workspace root.
///
/// Selection order matches [`resolve_xml_bridge_binary_from_root`], except a
/// missing binary is a panic instead of `None`: a set-but-invalid selector
/// panics naming the variable and the value; a non-Unicode selector panics
/// naming the variable and the non-Unicode value; the unset branch returns
/// the worktree-native path when it is an existing file, else panics with the
/// provisioning hint (naming `CAMEL_XML_BRIDGE_BINARY_PATH`,
/// `cargo xtask build-xml-bridge`, and the export instruction). The
/// `XML_BRIDGE_PATH` alias is never consulted.
pub fn require_xml_bridge_binary_from_root(root: Option<&std::path::Path>) -> PathBuf {
    let native = root.map(|r| r.join("bridges/xml/build/native/xml-bridge"));
    match std::env::var(ENV_CAMEL) {
        Ok(value) => selector_file(&value),
        Err(std::env::VarError::NotPresent) => {
            if let Some(path) = native.as_ref().filter(|path| path.is_file()) {
                return path.clone();
            }
            let location = native
                .as_ref()
                .map(|path| format!(" at {}", path.display()))
                .unwrap_or_else(|| " (workspace root not found)".to_string());
            panic!(
                "xml-bridge binary not found: {ENV_CAMEL} is not set and no \
                 worktree-native build exists{location}.\n\
                 Provision with `cargo xtask build-xml-bridge`, then \
                 `export {ENV_CAMEL}=\"$PWD/bridges/xml/build/native/xml-bridge\"`."
            )
        }
        Err(std::env::VarError::NotUnicode(value)) => panic!(
            "{ENV_CAMEL} is set to a non-Unicode value {value:?}; expected a path \
             to the xml-bridge binary. Provision with `cargo xtask build-xml-bridge`, \
             then `export {ENV_CAMEL}=\"$PWD/bridges/xml/build/native/xml-bridge\"`."
        ),
    }
}

/// Returns the explicit xml-bridge binary override, or `None` with a `SKIP`
/// diagnostic when the env var is absent.
///
/// This is the env-only per-case skip helper for `mtls_bridge_test` (not one
/// of the six suite-gated targets): it intentionally does not fall back to the
/// worktree-native binary. A missing `CAMEL_XML_BRIDGE_BINARY_PATH` means the
/// workspace has not opted into these integration tests, so the caller skips
/// them and stderr names the env var, the provisioning command, and the export
/// instruction. A var that is present but does not name an existing file —
/// including an empty value — is a misconfiguration and panics instead of
/// silently skipping, so a typo cannot masquerade as "no binary available".
pub fn xml_bridge_binary_or_skip() -> Option<PathBuf> {
    let value = match std::env::var(ENV_CAMEL) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => {
            eprintln!(
                "SKIP xml-bridge integration test: {ENV_CAMEL} is not set. \
                 Provision with `cargo xtask build-xml-bridge`, then \
                 `export {ENV_CAMEL}=\"$PWD/bridges/xml/build/native/xml-bridge\"` \
                 (unset it to skip)."
            );
            return None;
        }
        Err(std::env::VarError::NotUnicode(_)) => panic!(
            "{ENV_CAMEL} is set to a non-Unicode value; expected a path to the \
             xml-bridge binary. Provision with `cargo xtask build-xml-bridge`, \
             then `export {ENV_CAMEL}=\"$PWD/bridges/xml/build/native/xml-bridge\"`."
        ),
    };
    let path = PathBuf::from(value);
    assert!(
        path.is_file(),
        "{ENV_CAMEL} is set to {:?}, which is not an existing file. \
         Provision with `cargo xtask build-xml-bridge`, then \
         `export {ENV_CAMEL}=\"$PWD/bridges/xml/build/native/xml-bridge\"` \
         (or unset it to skip).",
        path.display(),
    );
    Some(path)
}

/// Path of the worktree-native xml-bridge built by `cargo xtask build-xml-bridge`.
///
/// Derived from this crate's manifest dir, so it always resolves inside the
/// checkout that compiled the test binary — never a shared/stale main artifact.
pub fn worktree_native_binary() -> Option<PathBuf> {
    find_workspace_root().map(|root| root.join("bridges/xml/build/native/xml-bridge"))
}

/// Enforces the worktree-native binary for schema-set integration tests.
///
/// Unlike [`require_xml_bridge_binary`], this does NOT mutate the process
/// environment: the test runner exports `CAMEL_XML_BRIDGE_BINARY_PATH` and
/// unsets `XML_BRIDGE_PATH` before launch. When the selector is set it is
/// evaluated first and must resolve to the same file as the worktree build, so
/// an expired ambient path or a stale checkout artifact fails closed instead of
/// silently shadowing the rebuild; a non-existing or non-Unicode selector value
/// fails naming the offending value. When the selector is unset, returns the
/// worktree-native binary when it exists (the unset-state fallback), and panics
/// with the provisioning hint only when no native build exists.
pub fn require_worktree_native_bridge() -> PathBuf {
    let root = find_workspace_root().unwrap_or_else(|| {
        panic!(
            "cannot locate the workspace root from {}; expected \
             bridges/xml/build/native/xml-bridge",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    require_worktree_native_bridge_from_root(Some(&root))
}

/// Enforces the worktree-native binary against an injected workspace root.
///
/// `root: None` panics with "cannot locate the workspace root" (the
/// behavior of [`require_worktree_native_bridge`] when workspace discovery
/// fails). With a root:
///
/// - A set selector is evaluated FIRST: a non-existing value panics naming
///   `CAMEL_XML_BRIDGE_BINARY_PATH` and the offending value; an existing value
///   must canonicalize to the same file as the worktree-native build, else the
///   panic names the variable and both paths (the same-file check keeps the
///   native-only evidence strict); on success the worktree-native path is
///   returned.
/// - An unset selector returns the worktree-native path when it is an existing
///   file (the unset-state fallback), else panics with the provisioning hint
///   naming `CAMEL_XML_BRIDGE_BINARY_PATH`, `cargo xtask build-xml-bridge`, and
///   the export instruction.
/// - A non-Unicode selector panics naming the variable and the non-Unicode
///   value, never reporting it as unset.
///
/// The `XML_BRIDGE_PATH` alias is never consulted.
pub fn require_worktree_native_bridge_from_root(root: Option<&std::path::Path>) -> PathBuf {
    let root = root.unwrap_or_else(|| {
        panic!(
            "cannot locate the workspace root from {}; expected \
             bridges/xml/build/native/xml-bridge",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    let native = root.join("bridges/xml/build/native/xml-bridge");
    match std::env::var(ENV_CAMEL) {
        Ok(value) => {
            let override_path = PathBuf::from(&value);
            assert!(
                override_path.is_file(),
                "{ENV_CAMEL} is set to {value:?}, which is not an existing file; \
                 expected the worktree-native build at {}.",
                native.display(),
            );
            assert_eq!(
                std::fs::canonicalize(&override_path).ok(),
                std::fs::canonicalize(&native).ok(),
                "{ENV_CAMEL} must point at the worktree-native build ({}), \
                 not a stale checkout artifact or another binary ({}): {value:?}",
                native.display(),
                override_path.display(),
            );
            native
        }
        Err(std::env::VarError::NotPresent) => {
            if native.is_file() {
                native
            } else {
                panic!(
                    "xml-bridge binary not found at {}.\n\
                     {ENV_CAMEL} is not set and no worktree-native build exists.\n\
                     Provision with `cargo xtask build-xml-bridge`, then \
                     `export {ENV_CAMEL}=\"$PWD/bridges/xml/build/native/xml-bridge\"`.",
                    native.display(),
                )
            }
        }
        Err(std::env::VarError::NotUnicode(value)) => panic!(
            "{ENV_CAMEL} is set to a non-Unicode value {value:?}; expected a path \
             to the worktree-native build at {}.",
            native.display(),
        ),
    }
}

fn find_workspace_root() -> Option<PathBuf> {
    let start = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut current = start;
    for _ in 0..10 {
        let cargo_toml = current.join("Cargo.toml");
        if cargo_toml.exists()
            && std::fs::read_to_string(&cargo_toml)
                .map(|c| c.contains("[workspace]"))
                .unwrap_or(false)
            && current.join("bridges").exists()
        {
            return Some(current);
        }
        if !current.pop() {
            break;
        }
    }
    None
}
