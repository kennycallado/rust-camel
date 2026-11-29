#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclarativeStepKind {
    To,
    Log,
    SetHeader,
    SetHeaderIfAbsent,
    /// Raises a business error from committed `throw` config.
    Throw,
    ContentNegotiation,
    SetProperty,
    SetBody,
    Filter,
    Function,
    Choice,
    Split,
    Aggregate,
    WireTap,
    Multicast,
    /// A `transacted:` database block (sqltrans, slice 1). Not in the
    /// mandatory list: the block is authorable but not part of the baseline
    /// step contract every front-end must implement.
    Transacted,
    Stop,
    Script,
    ConvertBodyTo,
    Marshal,
    Unmarshal,
    Bean,
    DynamicRouter,
    LoadBalance,
    RoutingSlip,
    Throttle,
    RecipientList,
    Process,
    ProcessFn,
    MapBody,
    SetBodyFn,
    SetHeaderFn,
    StreamCache,
    Validate,
    Delay,
    Loop,
    Enrich,
    PollEnrich,
    DoTry,
    IdempotentConsumer,
    Cache,
    CacheInvalidate,
    CachePeekStale,
    CacheClear,
    CacheStats,
    ClaimCheck,
    Sampling,
    Sort,
    Resequence,
    RemoveHeader,
    /// A `metric:` telemetry block. Not in the mandatory list: authorable,
    /// but not part of the baseline step contract every front-end implements.
    Metric,
}

pub const MANDATORY_DECLARATIVE_STEP_KINDS: [DeclarativeStepKind; 42] = [
    DeclarativeStepKind::To,
    DeclarativeStepKind::Log,
    DeclarativeStepKind::SetHeader,
    DeclarativeStepKind::Throw,
    DeclarativeStepKind::SetProperty,
    DeclarativeStepKind::SetBody,
    DeclarativeStepKind::Filter,
    DeclarativeStepKind::Function,
    DeclarativeStepKind::Choice,
    DeclarativeStepKind::Split,
    DeclarativeStepKind::Aggregate,
    DeclarativeStepKind::WireTap,
    DeclarativeStepKind::Multicast,
    DeclarativeStepKind::Stop,
    DeclarativeStepKind::Script,
    DeclarativeStepKind::StreamCache,
    DeclarativeStepKind::Validate,
    DeclarativeStepKind::ConvertBodyTo,
    DeclarativeStepKind::Marshal,
    DeclarativeStepKind::Unmarshal,
    DeclarativeStepKind::Bean,
    DeclarativeStepKind::DynamicRouter,
    DeclarativeStepKind::LoadBalance,
    DeclarativeStepKind::RoutingSlip,
    DeclarativeStepKind::Throttle,
    DeclarativeStepKind::RecipientList,
    DeclarativeStepKind::Delay,
    DeclarativeStepKind::Loop,
    DeclarativeStepKind::Enrich,
    DeclarativeStepKind::PollEnrich,
    DeclarativeStepKind::DoTry,
    DeclarativeStepKind::IdempotentConsumer,
    DeclarativeStepKind::Cache,
    DeclarativeStepKind::CacheInvalidate,
    DeclarativeStepKind::CachePeekStale,
    DeclarativeStepKind::CacheClear,
    DeclarativeStepKind::CacheStats,
    DeclarativeStepKind::ClaimCheck,
    DeclarativeStepKind::Sampling,
    DeclarativeStepKind::Sort,
    DeclarativeStepKind::Resequence,
    DeclarativeStepKind::RemoveHeader,
];

pub fn is_rust_only_kind(kind: DeclarativeStepKind) -> bool {
    matches!(
        kind,
        DeclarativeStepKind::Process
            | DeclarativeStepKind::ProcessFn
            | DeclarativeStepKind::MapBody
            | DeclarativeStepKind::SetBodyFn
            | DeclarativeStepKind::SetHeaderFn
            | DeclarativeStepKind::SetHeaderIfAbsent
            | DeclarativeStepKind::ContentNegotiation
    )
}

pub fn mandatory_declarative_step_kinds() -> &'static [DeclarativeStepKind] {
    &MANDATORY_DECLARATIVE_STEP_KINDS
}

pub const fn assert_contract_coverage(implemented: &[DeclarativeStepKind]) {
    let mut i = 0;
    while i < MANDATORY_DECLARATIVE_STEP_KINDS.len() {
        let required = MANDATORY_DECLARATIVE_STEP_KINDS[i];
        let mut found = false;

        let mut j = 0;
        while j < implemented.len() {
            if implemented[j] as u8 == required as u8 {
                found = true;
                break;
            }
            j += 1;
        }

        if !found {
            panic!("DSL is missing mandatory declarative step");
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_rust_only_kind_true() {
        assert!(is_rust_only_kind(DeclarativeStepKind::Process));
        assert!(is_rust_only_kind(DeclarativeStepKind::ProcessFn));
        assert!(is_rust_only_kind(DeclarativeStepKind::MapBody));
        assert!(is_rust_only_kind(DeclarativeStepKind::SetBodyFn));
        assert!(is_rust_only_kind(DeclarativeStepKind::SetHeaderFn));
        assert!(is_rust_only_kind(DeclarativeStepKind::SetHeaderIfAbsent));
        assert!(is_rust_only_kind(DeclarativeStepKind::ContentNegotiation));
    }

    #[test]
    fn is_rust_only_kind_false() {
        assert!(!is_rust_only_kind(DeclarativeStepKind::To));
        assert!(!is_rust_only_kind(DeclarativeStepKind::Log));
        assert!(!is_rust_only_kind(DeclarativeStepKind::Filter));
        assert!(!is_rust_only_kind(DeclarativeStepKind::Choice));
        assert!(!is_rust_only_kind(DeclarativeStepKind::Multicast));
    }

    #[test]
    fn mandatory_kinds_has_42_entries() {
        assert_eq!(MANDATORY_DECLARATIVE_STEP_KINDS.len(), 42);
        assert_eq!(mandatory_declarative_step_kinds().len(), 42);
        assert!(
            mandatory_declarative_step_kinds().contains(&DeclarativeStepKind::Throw),
            "the throw step is a mandatory declarative kind"
        );
    }

    #[test]
    fn assert_contract_coverage_passes_with_all() {
        assert_contract_coverage(&MANDATORY_DECLARATIVE_STEP_KINDS);
    }

    #[test]
    #[should_panic(expected = "DSL is missing mandatory declarative step")]
    fn assert_contract_coverage_panics_on_missing() {
        assert_contract_coverage(&[DeclarativeStepKind::To, DeclarativeStepKind::Log]);
    }

    #[test]
    fn kind_equality() {
        assert_eq!(DeclarativeStepKind::To, DeclarativeStepKind::To);
        assert_ne!(DeclarativeStepKind::To, DeclarativeStepKind::Log);
    }
}
