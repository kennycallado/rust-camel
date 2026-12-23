//! Contract tests for the xml-bridge selector helpers and suite gates.
//!
//! Each test injects a fake workspace root via `tempfile::TempDir` and drives
//! the `*_from_root` helper variants, so no real repo path, bridge binary,
//! Docker, or network is touched. Every env-reading test holds the canonical
//! process-wide lock through exactly one `EnvGuard`.

#![cfg(feature = "integration-tests")]

mod support;

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use camel_component_api::test_support::EnvGuard;
use tempfile::TempDir;

const ENV_CAMEL: &str = support::xml_bridge::ENV_CAMEL;

/// Extracts a panic payload as text, handling both `&str` and `String`.
fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else {
        String::from("<non-string panic payload>")
    }
}

/// Runs `f` and returns its panic message; fails if it does not panic.
fn panic_message_of<T, F: FnOnce() -> T>(f: F) -> String {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(_) => panic!("expected panic, but call returned normally"),
        Err(payload) => panic_message(payload),
    }
}

/// Creates a tempdir workspace root with a fake native xml-bridge file.
fn tempdir_with_native() -> (TempDir, PathBuf) {
    let root = TempDir::new().expect("tempdir");
    let native = root.path().join("bridges/xml/build/native/xml-bridge");
    let parent = native.parent().expect("native parent");
    std::fs::create_dir_all(parent).expect("create native dir");
    std::fs::write(&native, b"fake-native-bridge").expect("write fake native bridge");
    (root, native)
}

/// Selector unset: resolve returns the worktree-native path.
#[test]
fn resolve_unset_falls_back_to_native() {
    let (root, native) = tempdir_with_native();
    let _guard = EnvGuard::remove(ENV_CAMEL);
    let resolved = support::xml_bridge::resolve_xml_bridge_binary_from_root(Some(root.path()));
    assert_eq!(resolved, Some(native));
    assert_eq!(
        resolved,
        Some(root.path().join("bridges/xml/build/native/xml-bridge"))
    );
}

/// Selector unset: require returns the worktree-native path.
#[test]
fn require_unset_falls_back_to_native() {
    let (root, native) = tempdir_with_native();
    let _guard = EnvGuard::remove(ENV_CAMEL);
    let resolved = support::xml_bridge::require_xml_bridge_binary_from_root(Some(root.path()));
    assert_eq!(resolved, native);
}

/// Selector unset: worktree-native enforcer returns the worktree-native path.
#[test]
fn require_native_unset_falls_back_to_native() {
    let (root, native) = tempdir_with_native();
    let _guard = EnvGuard::remove(ENV_CAMEL);
    let resolved = support::xml_bridge::require_worktree_native_bridge_from_root(Some(root.path()));
    assert_eq!(resolved, native);
    assert_eq!(
        resolved,
        root.path().join("bridges/xml/build/native/xml-bridge")
    );
}

/// Selector set to the native path: worktree-native enforcer accepts it.
#[test]
fn require_set_to_native_returns_native() {
    let (root, native) = tempdir_with_native();
    let _guard = EnvGuard::set(ENV_CAMEL, native.as_os_str());
    let resolved = support::xml_bridge::require_worktree_native_bridge_from_root(Some(root.path()));
    assert_eq!(resolved, native);
}

/// Selector unset, native absent: require panics naming the variable and build command.
#[test]
fn require_unset_native_absent_panics_naming_selector() {
    let root = TempDir::new().expect("tempdir");
    let _guard = EnvGuard::remove(ENV_CAMEL);
    let message = panic_message_of(|| {
        support::xml_bridge::require_xml_bridge_binary_from_root(Some(root.path()))
    });
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
    assert!(
        message.contains("cargo xtask build-xml-bridge"),
        "message: {message}"
    );
}

/// Selector set to a nonexistent path: resolve panics naming the quoted value.
#[test]
fn resolve_set_invalid_panics_naming_value() {
    let root = TempDir::new().expect("tempdir");
    let _guard = EnvGuard::set(ENV_CAMEL, "/nonexistent/xml-bridge");
    let message = panic_message_of(|| {
        support::xml_bridge::resolve_xml_bridge_binary_from_root(Some(root.path()))
    });
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
    assert!(
        message.contains("\"/nonexistent/xml-bridge\""),
        "message: {message}"
    );
}

/// Set selector is authoritative: invalid value panics even when native is absent.
#[test]
fn require_set_invalid_panics_even_when_native_absent() {
    let root = TempDir::new().expect("tempdir");
    let _guard = EnvGuard::set(ENV_CAMEL, "/nonexistent/xml-bridge");
    let message = panic_message_of(|| {
        support::xml_bridge::require_worktree_native_bridge_from_root(Some(root.path()))
    });
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
    assert!(
        message.contains("\"/nonexistent/xml-bridge\""),
        "message: {message}"
    );
}

/// Selector unset, native absent: worktree-native enforcer panics with build hint.
#[test]
fn require_unset_native_absent_panics_with_build_hint() {
    let root = TempDir::new().expect("tempdir");
    let _guard = EnvGuard::remove(ENV_CAMEL);
    let message = panic_message_of(|| {
        support::xml_bridge::require_worktree_native_bridge_from_root(Some(root.path()))
    });
    assert!(
        message.contains("bridges/xml/build/native/xml-bridge"),
        "message: {message}"
    );
    assert!(
        message.contains("cargo xtask build-xml-bridge"),
        "message: {message}"
    );
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
}

/// Selector set to a non-native file: worktree-native enforcer rejects it naming both paths.
#[test]
fn require_rejects_non_native_selector() {
    let root = TempDir::new().expect("tempdir");
    let native = root.path().join("bridges/xml/build/native/xml-bridge");
    let other = root.path().join("other-xml-bridge");
    std::fs::write(&other, b"other-bridge").expect("write other bridge");
    let _guard = EnvGuard::set(ENV_CAMEL, other.as_os_str());
    let message = panic_message_of(|| {
        support::xml_bridge::require_worktree_native_bridge_from_root(Some(root.path()))
    });
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
    assert!(
        message.contains(&other.display().to_string()),
        "message: {message}"
    );
    assert!(
        message.contains(&native.display().to_string()),
        "message: {message}"
    );
}

/// Non-Unicode selector: require reports non-Unicode value and the escaped bytes.
#[test]
fn require_reports_non_unicode_selector() {
    let (root, _native) = tempdir_with_native();
    let mut guard = EnvGuard::acquire();
    guard.and_set(ENV_CAMEL, OsStr::from_bytes(&[0xFF]));
    let message = panic_message_of(|| {
        support::xml_bridge::require_xml_bridge_binary_from_root(Some(root.path()))
    });
    assert!(message.contains("non-Unicode"), "message: {message}");
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
    assert!(message.contains("\\xFF"), "message: {message}");
    assert!(!message.contains("is not set"), "message: {message}");
}

/// Non-Unicode selector: resolve panics instead of returning None or "is not set".
#[test]
fn resolve_reports_non_unicode_selector() {
    let (root, _native) = tempdir_with_native();
    let mut guard = EnvGuard::acquire();
    guard.and_set(ENV_CAMEL, OsStr::from_bytes(&[0xFF]));
    let message = panic_message_of(|| {
        support::xml_bridge::resolve_xml_bridge_binary_from_root(Some(root.path()))
    });
    assert!(message.contains("non-Unicode"), "message: {message}");
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
    assert!(message.contains("\\xFF"), "message: {message}");
    assert!(!message.contains("is not set"), "message: {message}");
}

/// Non-Unicode selector: worktree-native enforcer reports it, never the native fallback.
#[test]
fn require_native_reports_non_unicode_selector() {
    let (root, _native) = tempdir_with_native();
    let mut guard = EnvGuard::acquire();
    guard.and_set(ENV_CAMEL, OsStr::from_bytes(&[0xFF]));
    let message = panic_message_of(|| {
        support::xml_bridge::require_worktree_native_bridge_from_root(Some(root.path()))
    });
    assert!(message.contains("non-Unicode"), "message: {message}");
    assert!(
        message.contains("CAMEL_XML_BRIDGE_BINARY_PATH"),
        "message: {message}"
    );
    assert!(message.contains("\\xFF"), "message: {message}");
    assert!(!message.contains("is not set"), "message: {message}");
}

/// Selector unset, no root: resolve reports None (no binary can be located).
#[test]
fn resolve_unset_native_absent_is_none() {
    let _guard = EnvGuard::remove(ENV_CAMEL);
    assert_eq!(
        support::xml_bridge::resolve_xml_bridge_binary_from_root(None),
        None
    );
}

/// Set selector suppresses the xml-bridge skip gate.
#[test]
fn gate_runs_on_set_selector() {
    let (_root, native) = tempdir_with_native();
    let _guard = EnvGuard::set(ENV_CAMEL, native.as_os_str());
    assert!(support::bridge_skip::xml_bridge_suite_may_run(
        "bridge_gating_support_test"
    ));
}

/// Alias-only selector suppresses the cxf bridge skip gate.
#[test]
fn cxf_gate_runs_on_alias_only() {
    let (_root, native) = tempdir_with_native();
    let mut guard = EnvGuard::acquire();
    guard
        .and_remove(support::cxf::ENV_CAMEL)
        .and_set(support::cxf::ENV_ALIAS, native.as_os_str());
    assert!(support::bridge_skip::cxf_bridge_suite_may_run(
        "bridge_gating_support_test"
    ));
}
