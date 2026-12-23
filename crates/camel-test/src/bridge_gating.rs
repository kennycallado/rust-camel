//! Pure gating decision core for the six gated bridge suites.
//!
//! This module is std-only and feature-free. It performs no environment or
//! filesystem access: callers inject the selector state and the native-binary
//! presence, and the single rule below decides whether a suite runs or skips.
//! The same rule applies to all six gated bridge suites (`xml_bridge_xj_test`,
//! `xml_bridge_xslt_test`, `xml_bridge_validator_test`,
//! `xml_bridge_xerces_diagnostics_test`, `xml_bridge_charset_probe_test`, and
//! `cxf_test`).
//!
//! Contract source: the blessed spec requirement "Uniform suite gate decision"
//! of the `camel-test-bridge-suite-gating` capability (delta at
//! `openspec/changes/bridge-suite-selector-unset/specs/camel-test-bridge-suite-gating/`
//! before archive, `openspec/specs/camel-test-bridge-suite-gating/` after).

/// Whether a suite selector environment variable is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorState {
    /// A selector is set (a valid or invalid value both count as set).
    Set,
    /// No selector is set.
    Unset,
}

/// Whether the worktree-native bridge binary is present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePresence {
    /// The worktree-native bridge binary exists.
    Present,
    /// The worktree-native bridge binary is absent.
    Absent,
}

/// The gate outcome for a gated bridge suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateDecision {
    /// The suite runs.
    Run,
    /// The suite skips.
    Skip,
}

/// Decide whether a gated bridge suite runs or skips.
///
/// Returns [`GateDecision::Run`] when the selector is set or the
/// worktree-native binary is present, and [`GateDecision::Skip`] otherwise.
#[must_use]
pub fn suite_gate_decision(selector: SelectorState, native: NativePresence) -> GateDecision {
    if selector == SelectorState::Set || native == NativePresence::Present {
        GateDecision::Run
    } else {
        GateDecision::Skip
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_present_runs() {
        assert_eq!(
            suite_gate_decision(SelectorState::Set, NativePresence::Present),
            GateDecision::Run
        );
    }

    #[test]
    fn set_absent_runs() {
        assert_eq!(
            suite_gate_decision(SelectorState::Set, NativePresence::Absent),
            GateDecision::Run
        );
    }

    #[test]
    fn unset_present_runs() {
        assert_eq!(
            suite_gate_decision(SelectorState::Unset, NativePresence::Present),
            GateDecision::Run
        );
    }

    #[test]
    fn unset_absent_skips() {
        assert_eq!(
            suite_gate_decision(SelectorState::Unset, NativePresence::Absent),
            GateDecision::Skip
        );
    }

    #[test]
    fn decision_is_copy_and_eq() {
        let original = GateDecision::Skip;
        let consume = move |decision: GateDecision| decision;
        let moved = consume(original);
        assert_eq!(original, moved);
    }
}
