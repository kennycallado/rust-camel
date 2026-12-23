#![allow(dead_code)] // not every test binary including `support` uses it

//! Suite-level skip gates for the native bridge integration suites.
//!
//! Each gate runs pre-main via `#[ctor::ctor(unsafe)]` in the suite's own test
//! binary, before libtest discovers any case. The suite's env reads are mapped
//! onto [`SelectorState`] and [`NativePresence`], and
//! [`camel_test::bridge_gating::suite_gate_decision`] decides the outcome with
//! one rule for all six gated suites: run when a selector is set OR the
//! worktree-native bridge binary is present; skip only when both are absent.
//! On skip the gate prints exactly one `SKIP <suite>: ...` line to stderr and
//! the caller exits 0, so an unprovisioned workspace reports an explicit,
//! actionable skip instead of a wall of panics. Presence of a selector —
//! even set to an invalid value — always suppresses the skip, so a
//! misconfiguration stays a hard failure inside the suite's own require
//! helpers and is never converted into a skip.

use camel_test::bridge_gating;
use camel_test::bridge_gating::{GateDecision, NativePresence, SelectorState};

/// Decides whether an xml-bridge suite may run, printing the one-line
/// SKIP diagnostic and returning `false` when it must skip instead.
///
/// Delegates the decision to
/// [`camel_test::bridge_gating::suite_gate_decision`]: skips only when
/// `CAMEL_XML_BRIDGE_BINARY_PATH` is absent AND the worktree-native binary
/// (`bridges/xml/build/native/xml-bridge`, as built by
/// `cargo xtask build-xml-bridge`) is absent. A set selector — even set to
/// an invalid value — returns `true` so the suite's own require helpers
/// fail hard.
#[cfg(feature = "integration-tests")]
pub fn xml_bridge_suite_may_run(suite: &str) -> bool {
    let selector = match std::env::var_os(super::xml_bridge::ENV_CAMEL) {
        Some(_) => SelectorState::Set,
        None => SelectorState::Unset,
    };
    let native = match super::xml_bridge::worktree_native_binary() {
        Some(path) if path.is_file() => NativePresence::Present,
        _ => NativePresence::Absent,
    };
    if bridge_gating::suite_gate_decision(selector, native) == GateDecision::Run {
        return true;
    }
    eprintln!(
        "SKIP {suite}: {} is not set and the worktree-native xml-bridge binary is absent. \
         Provision with `cargo xtask build-xml-bridge`, then \
         `export {}=\"$PWD/bridges/xml/build/native/xml-bridge\"`; \
         the suite skips only while no worktree-native build exists.",
        super::xml_bridge::ENV_CAMEL,
        super::xml_bridge::ENV_CAMEL,
    );
    false
}

/// Decides whether the cxf bridge suite may run, printing the one-line
/// SKIP diagnostic and returning `false` when it must skip instead.
///
/// Delegates the decision to
/// [`camel_test::bridge_gating::suite_gate_decision`]: skips only when
/// `CAMEL_CXF_BRIDGE_BINARY_PATH` and `CXF_BRIDGE_PATH` are both absent AND
/// the worktree-native binary (`bridges/cxf/build/native/cxf-bridge`, as
/// built by `cargo xtask build-cxf-bridge`) is absent. Either selector set
/// maps to [`SelectorState::Set`]; a set selector — even set to an invalid
/// value — returns `true` so the suite's own require helpers fail hard.
#[cfg(any(feature = "integration-tests", feature = "integration-tests-cxf"))]
pub fn cxf_bridge_suite_may_run(suite: &str) -> bool {
    let selector = match (
        std::env::var_os(super::cxf::ENV_CAMEL),
        std::env::var_os(super::cxf::ENV_ALIAS),
    ) {
        (Some(_), _) | (_, Some(_)) => SelectorState::Set,
        (None, None) => SelectorState::Unset,
    };
    let native = match super::cxf::worktree_native_binary() {
        Some(path) if path.is_file() => NativePresence::Present,
        _ => NativePresence::Absent,
    };
    if bridge_gating::suite_gate_decision(selector, native) == GateDecision::Run {
        return true;
    }
    eprintln!(
        "SKIP {suite}: {} and {} are not set and the worktree-native cxf-bridge binary is absent. \
         Provision with `cargo xtask build-cxf-bridge`, then \
         `export {}=\"$PWD/bridges/cxf/build/native/cxf-bridge\"`; \
         the suite skips only while no worktree-native build exists.",
        super::cxf::ENV_CAMEL,
        super::cxf::ENV_ALIAS,
        super::cxf::ENV_CAMEL,
    );
    false
}
