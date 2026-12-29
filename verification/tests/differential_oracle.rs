//! Differential `proptest` oracle binding verified `camel-verification` `exec`
//! functions under ghost-erasure to production `camel-core` replay, compaction,
//! and live `RouteRuntimeAggregate` transitions (ADR-0107 Pilot 1).

use std::collections::{BTreeMap, BTreeSet};

use camel_core::lifecycle_replay_core::{
    CompactCutoffs, ReplayState, apply_route_event, compact_cutoffs, compact_entries, replay_log,
    replay_step,
};
use camel_core::{RouteLifecycleCommand, RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent};
use camel_verification::{
    ErrorTag, ModelAggregate, ModelCommand, ModelCompactCutoffs, ModelEvent, ModelGenerationOp,
    ModelLiveStep, ModelReplayState, ModelState, ModelStatusLabel, RouteId, model_apply_command,
    model_apply_route_event, model_begin_start, model_compact_cutoffs, model_compact_entries,
    model_confirm_start, model_fail, model_register, model_replay_log, model_replay_step,
};
use proptest::collection::vec;
use proptest::prelude::{
    ProptestConfig, Strategy, any, prop_assert, prop_assert_eq, prop_oneof, proptest,
};
use proptest::test_runner::FileFailurePersistence;

fn oracle_proptest_config() -> ProptestConfig {
    ProptestConfig {
        cases: 10_000,
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..ProptestConfig::default()
    }
}

fn route_name(id: RouteId) -> String {
    format!("r{id}")
}

fn error_name(tag: ErrorTag) -> String {
    format!("e{tag}")
}

fn to_core_state(state: ModelState) -> RouteRuntimeState {
    match state {
        ModelState::Registered => RouteRuntimeState::Registered,
        ModelState::Starting => RouteRuntimeState::Starting,
        ModelState::Started => RouteRuntimeState::Started,
        ModelState::Suspended => RouteRuntimeState::Suspended,
        ModelState::Stopping => RouteRuntimeState::Stopping,
        ModelState::Stopped => RouteRuntimeState::Stopped,
        ModelState::Failed(tag) => RouteRuntimeState::Failed(error_name(tag)),
    }
}

fn to_core_label(label: ModelStatusLabel) -> &'static str {
    match label {
        ModelStatusLabel::Registered => "Registered",
        ModelStatusLabel::Starting => "Starting",
        ModelStatusLabel::Started => "Started",
        ModelStatusLabel::Suspended => "Suspended",
        ModelStatusLabel::Stopping => "Stopping",
        ModelStatusLabel::Stopped => "Stopped",
        ModelStatusLabel::Failed => "Failed",
    }
}

fn to_core_command(cmd: ModelCommand) -> RouteLifecycleCommand {
    match cmd {
        ModelCommand::Start => RouteLifecycleCommand::Start,
        ModelCommand::Stop => RouteLifecycleCommand::Stop,
        ModelCommand::Suspend => RouteLifecycleCommand::Suspend,
        ModelCommand::Resume => RouteLifecycleCommand::Resume,
        ModelCommand::Reload => RouteLifecycleCommand::Reload,
        ModelCommand::Fail(tag) => RouteLifecycleCommand::Fail(error_name(tag)),
        ModelCommand::Remove => RouteLifecycleCommand::Remove,
    }
}

fn to_core_event(ev: ModelEvent) -> RuntimeEvent {
    match ev {
        ModelEvent::RouteRegistered { route_id } => RuntimeEvent::RouteRegistered {
            route_id: route_name(route_id),
        },
        ModelEvent::RouteStartRequested { route_id } => RuntimeEvent::RouteStartRequested {
            route_id: route_name(route_id),
        },
        ModelEvent::RouteStarted { route_id } => RuntimeEvent::RouteStarted {
            route_id: route_name(route_id),
        },
        ModelEvent::RouteFailed { route_id, error } => RuntimeEvent::RouteFailed {
            route_id: route_name(route_id),
            error: error_name(error),
        },
        ModelEvent::RouteStopped { route_id } => RuntimeEvent::RouteStopped {
            route_id: route_name(route_id),
        },
        ModelEvent::RouteSuspended { route_id } => RuntimeEvent::RouteSuspended {
            route_id: route_name(route_id),
        },
        ModelEvent::RouteResumed { route_id } => RuntimeEvent::RouteResumed {
            route_id: route_name(route_id),
        },
        ModelEvent::RouteReloaded { route_id } => RuntimeEvent::RouteReloaded {
            route_id: route_name(route_id),
        },
        ModelEvent::RouteRemoved { route_id } => RuntimeEvent::RouteRemoved {
            route_id: route_name(route_id),
        },
    }
}

fn model_replay_to_core(state: &ModelReplayState) -> ReplayState {
    let mut routes = BTreeMap::new();
    for &(id, agg) in &state.routes {
        let name = route_name(id);
        routes.insert(
            name.clone(),
            RouteRuntimeAggregate::from_snapshot(name, to_core_state(agg.state), agg.version),
        );
    }
    let mut statuses = BTreeMap::new();
    for &(id, label) in &state.statuses {
        statuses.insert(route_name(id), to_core_label(label).to_string());
    }
    let mut recovered = BTreeSet::new();
    for &id in &state.recovered {
        recovered.insert(route_name(id));
    }
    ReplayState {
        routes,
        statuses,
        recovered,
    }
}

fn model_cutoffs_to_core(cutoffs: &ModelCompactCutoffs) -> CompactCutoffs {
    let mut last_removed_seq = BTreeMap::new();
    for &(id, seq_no) in &cutoffs.last_removed_seq {
        last_removed_seq.insert(route_name(id), seq_no);
    }
    let mut last_registered_seq = BTreeMap::new();
    for &(id, seq_no) in &cutoffs.last_registered_seq {
        last_registered_seq.insert(route_name(id), seq_no);
    }
    CompactCutoffs {
        last_removed_seq,
        last_registered_seq,
    }
}

fn arb_state() -> impl Strategy<Value = ModelState> {
    prop_oneof![
        proptest::strategy::Just(ModelState::Registered),
        proptest::strategy::Just(ModelState::Starting),
        proptest::strategy::Just(ModelState::Started),
        proptest::strategy::Just(ModelState::Suspended),
        proptest::strategy::Just(ModelState::Stopping),
        proptest::strategy::Just(ModelState::Stopped),
        (0u64..4).prop_map(ModelState::Failed),
    ]
}

fn arb_command() -> impl Strategy<Value = ModelCommand> {
    prop_oneof![
        proptest::strategy::Just(ModelCommand::Start),
        proptest::strategy::Just(ModelCommand::Stop),
        proptest::strategy::Just(ModelCommand::Suspend),
        proptest::strategy::Just(ModelCommand::Resume),
        proptest::strategy::Just(ModelCommand::Reload),
        (0u64..4).prop_map(ModelCommand::Fail),
        proptest::strategy::Just(ModelCommand::Remove),
    ]
}

fn arb_live_step() -> impl Strategy<Value = ModelLiveStep> {
    prop_oneof![
        arb_command().prop_map(ModelLiveStep::Command),
        proptest::strategy::Just(ModelLiveStep::BeginStart),
        proptest::strategy::Just(ModelLiveStep::ConfirmStart),
        (0u64..4).prop_map(ModelLiveStep::Fail),
    ]
}

fn arb_generation_op() -> impl Strategy<Value = ModelGenerationOp> {
    prop_oneof![
        1 => proptest::strategy::Just(ModelGenerationOp::Register),
        6 => arb_live_step().prop_map(ModelGenerationOp::Step),
    ]
}

fn arb_event() -> impl Strategy<Value = ModelEvent> {
    let rid = 0u64..6;
    let err = 0u64..4;
    prop_oneof![
        rid.clone().prop_map(|route_id| ModelEvent::RouteRegistered { route_id }),
        rid.clone().prop_map(|route_id| ModelEvent::RouteStartRequested { route_id }),
        rid.clone().prop_map(|route_id| ModelEvent::RouteStarted { route_id }),
        (rid.clone(), err).prop_map(|(route_id, error)| ModelEvent::RouteFailed { route_id, error }),
        rid.clone().prop_map(|route_id| ModelEvent::RouteStopped { route_id }),
        rid.clone().prop_map(|route_id| ModelEvent::RouteSuspended { route_id }),
        rid.clone().prop_map(|route_id| ModelEvent::RouteResumed { route_id }),
        rid.clone().prop_map(|route_id| ModelEvent::RouteReloaded { route_id }),
        rid.prop_map(|route_id| ModelEvent::RouteRemoved { route_id }),
    ]
}

fn arb_strictly_ascending_entries() -> impl Strategy<Value = Vec<(u64, ModelEvent)>> {
    vec((1u64..=100, arb_event()), 0..=40).prop_map(|pairs| {
        let mut seq_no = 0u64;
        let mut out = Vec::with_capacity(pairs.len());
        for (delta, ev) in pairs {
            seq_no = seq_no.saturating_add(delta);
            out.push((seq_no, ev));
        }
        out
    })
}

fn arb_boundary_version() -> impl Strategy<Value = u64> {
    prop_oneof![
        2 => proptest::strategy::Just(0u64),
        2 => proptest::strategy::Just(1u64),
        2 => proptest::strategy::Just(u64::MAX - 2),
        2 => proptest::strategy::Just(u64::MAX - 1),
        4 => proptest::strategy::Just(u64::MAX),
        4 => any::<u64>(),
    ]
}

fn exec_model_step(agg: &mut ModelAggregate, step: ModelLiveStep) -> Result<Vec<ModelEvent>, ()> {
    match step {
        ModelLiveStep::Command(cmd) => model_apply_command(agg, cmd),
        ModelLiveStep::BeginStart => model_begin_start(agg),
        ModelLiveStep::ConfirmStart => model_confirm_start(agg),
        ModelLiveStep::Fail(tag) => Ok(model_fail(agg, tag)),
    }
}

fn exec_core_step(
    agg: &mut RouteRuntimeAggregate,
    step: ModelLiveStep,
) -> Result<Vec<RuntimeEvent>, ()> {
    match step {
        ModelLiveStep::Command(cmd) => agg.apply_command(to_core_command(cmd)).map_err(|_| ()),
        ModelLiveStep::BeginStart => agg.begin_start().map_err(|_| ()),
        ModelLiveStep::ConfirmStart => agg.confirm_start().map_err(|_| ()),
        ModelLiveStep::Fail(tag) => Ok(agg.fail(error_name(tag))),
    }
}

fn fold_model_events(
    initial: Option<(ModelState, u64)>,
    events: &[ModelEvent],
) -> Option<(ModelState, u64)> {
    let mut cur = initial;
    for &ev in events {
        cur = model_apply_route_event(cur, ev);
    }
    cur
}

fn fold_core_events(
    initial: Option<(RouteRuntimeState, u64)>,
    events: &[RuntimeEvent],
) -> Option<(RouteRuntimeState, u64)> {
    let mut cur = initial;
    for ev in events {
        let cur_ref = cur.as_ref().map(|(s, v)| (s, *v));
        cur = apply_route_event(cur_ref, ev);
    }
    cur
}

proptest! {
    #![proptest_config(oracle_proptest_config())]

    #[test]
    fn prop_compaction_and_replay_differential_oracle(
        entries in arb_strictly_ascending_entries()
    ) {
        let core_entries: Vec<(u64, RuntimeEvent)> = entries
            .iter()
            .map(|&(seq_no, ev)| (seq_no, to_core_event(ev)))
            .collect();

        let m_cutoffs = model_compact_cutoffs(&entries);
        let c_cutoffs = compact_cutoffs(core_entries.iter().map(|(s, ev)| (*s, ev)));
        prop_assert_eq!(model_cutoffs_to_core(&m_cutoffs), c_cutoffs);

        let m_compacted = model_compact_entries(&entries);
        let c_compacted = compact_entries(&core_entries);

        let m_compacted_seqs: Vec<u64> = m_compacted.iter().map(|(s, _)| *s).collect();
        let c_compacted_seqs: Vec<u64> = c_compacted.iter().map(|(s, _)| *s).collect();
        prop_assert_eq!(m_compacted_seqs, c_compacted_seqs);

        let m_compacted_as_core: Vec<(u64, RuntimeEvent)> = m_compacted
            .iter()
            .map(|&(s, ev)| (s, to_core_event(ev)))
            .collect();
        prop_assert_eq!(&m_compacted_as_core, &c_compacted);

        let m_raw_events: Vec<ModelEvent> = entries.iter().map(|&(_, ev)| ev).collect();
        let c_raw_events: Vec<RuntimeEvent> = core_entries.iter().map(|(_, ev)| ev.clone()).collect();
        let m_comp_events: Vec<ModelEvent> = m_compacted.iter().map(|&(_, ev)| ev).collect();
        let c_comp_events: Vec<RuntimeEvent> = c_compacted.iter().map(|(_, ev)| ev.clone()).collect();

        let m_raw_replay = model_replay_log(&m_raw_events);
        let c_raw_replay = replay_log(&c_raw_events);
        let m_comp_replay = model_replay_log(&m_comp_events);
        let c_comp_replay = replay_log(&c_comp_events);

        // Also check step-by-step replay_step parity on raw events.
        let mut m_stepped = ModelReplayState::default();
        let mut c_stepped = ReplayState::default();
        for (&m_ev, c_ev) in m_raw_events.iter().zip(c_raw_events.iter()) {
            model_replay_step(&mut m_stepped, m_ev);
            replay_step(&mut c_stepped, c_ev);
        }
        prop_assert_eq!(model_replay_to_core(&m_stepped), c_stepped);

        let m_raw_as_core = model_replay_to_core(&m_raw_replay);
        let m_comp_as_core = model_replay_to_core(&m_comp_replay);

        prop_assert_eq!(&m_raw_as_core, &c_raw_replay);
        prop_assert_eq!(&m_comp_as_core, &c_comp_replay);
        prop_assert_eq!(&c_comp_replay, &c_raw_replay);

        let route_keys: BTreeSet<&String> = c_raw_replay.routes.keys().collect();
        let status_keys: BTreeSet<&String> = c_raw_replay.statuses.keys().collect();
        let recovered_keys: BTreeSet<&String> = c_raw_replay.recovered.iter().collect();
        prop_assert_eq!(&route_keys, &status_keys);
        prop_assert_eq!(&route_keys, &recovered_keys);
    }

    #[test]
    fn prop_live_aggregate_sequence_differential_oracle(
        route_id in 0u64..4,
        tail_ops in vec(arb_generation_op(), 0..=39)
    ) {
        let mut ops = Vec::with_capacity(tail_ops.len() + 1);
        ops.push(ModelGenerationOp::Register);
        ops.extend(tail_ops);

        let rname = route_name(route_id);
        let mut m_active: Option<ModelAggregate> = None;
        let mut c_active: Option<RouteRuntimeAggregate> = None;
        let mut m_log: Vec<ModelEvent> = Vec::new();
        let mut c_log: Vec<RuntimeEvent> = Vec::new();

        for op in ops {
            match op {
                ModelGenerationOp::Register => {
                    let (m_agg, m_evs) = model_register(route_id);
                    let (c_agg, c_evs) = RouteRuntimeAggregate::register(rname.clone());
                    let m_evs_core: Vec<RuntimeEvent> =
                        m_evs.iter().copied().map(to_core_event).collect();
                    prop_assert_eq!(&m_evs_core, &c_evs);
                    prop_assert_eq!(to_core_state(m_agg.state), c_agg.state().clone());
                    prop_assert_eq!(m_agg.version, c_agg.version());
                    m_log.extend(m_evs);
                    c_log.extend(c_evs);
                    m_active = Some(m_agg);
                    c_active = Some(c_agg);
                }
                ModelGenerationOp::Step(step) => {
                    if let (Some(mut m_agg), Some(mut c_agg)) = (m_active.take(), c_active.take()) {
                        let m_res = exec_model_step(&mut m_agg, step);
                        let c_res = exec_core_step(&mut c_agg, step);
                        match (m_res, c_res) {
                            (Ok(m_evs), Ok(c_evs)) => {
                                let m_evs_core: Vec<RuntimeEvent> =
                                    m_evs.iter().copied().map(to_core_event).collect();
                                prop_assert_eq!(&m_evs_core, &c_evs);
                                prop_assert_eq!(to_core_state(m_agg.state), c_agg.state().clone());
                                prop_assert_eq!(m_agg.version, c_agg.version());
                                let is_remove = matches!(
                                    step,
                                    ModelLiveStep::Command(ModelCommand::Remove)
                                );
                                m_log.extend(m_evs);
                                c_log.extend(c_evs);
                                if !is_remove {
                                    m_active = Some(m_agg);
                                    c_active = Some(c_agg);
                                }
                            }
                            (Err(()), Err(())) => {
                                prop_assert_eq!(to_core_state(m_agg.state), c_agg.state().clone());
                                prop_assert_eq!(m_agg.version, c_agg.version());
                                m_active = Some(m_agg);
                                c_active = Some(c_agg);
                            }
                            (m_other, c_other) => {
                                prop_assert!(
                                    false,
                                    "verdict divergence: model={:?} core={:?}",
                                    m_other,
                                    c_other
                                );
                            }
                        }
                    }
                }
            }
        }

        let m_replayed = model_replay_to_core(&model_replay_log(&m_log));
        let c_replayed = replay_log(&c_log);
        prop_assert_eq!(&m_replayed, &c_replayed);

        match (&m_active, &c_active) {
            (Some(m_agg), Some(c_agg)) => {
                let expected = RouteRuntimeAggregate::from_snapshot(
                    rname.clone(),
                    to_core_state(m_agg.state),
                    m_agg.version,
                );
                prop_assert_eq!(&expected, c_agg);
                prop_assert_eq!(c_replayed.routes.get(&rname), Some(c_agg));
                prop_assert_eq!(
                    c_replayed.statuses.get(&rname).map(String::as_str),
                    Some(c_agg.state_label())
                );
                prop_assert!(c_replayed.recovered.contains(&rname));
            }
            (None, None) => {
                prop_assert!(!c_replayed.routes.contains_key(&rname));
                prop_assert!(!c_replayed.statuses.contains_key(&rname));
                prop_assert!(!c_replayed.recovered.contains(&rname));
            }
            _ => {
                prop_assert!(false, "active generation mismatch");
            }
        }
    }

    #[test]
    fn prop_single_step_arbitrary_state_and_u64_max_oracle(
        state in arb_state(),
        version in arb_boundary_version(),
        step in arb_live_step()
    ) {
        let route_id: RouteId = 7;
        let rname = route_name(route_id);
        let mut m_agg = ModelAggregate {
            route_id,
            state,
            version,
        };
        let mut c_agg = RouteRuntimeAggregate::from_snapshot(rname, to_core_state(state), version);

        let m_res = exec_model_step(&mut m_agg, step);
        let c_res = exec_core_step(&mut c_agg, step);

        match (m_res, c_res) {
            (Ok(m_evs), Ok(c_evs)) => {
                let m_evs_core: Vec<RuntimeEvent> =
                    m_evs.iter().copied().map(to_core_event).collect();
                prop_assert_eq!(&m_evs_core, &c_evs);
                prop_assert_eq!(to_core_state(m_agg.state), c_agg.state().clone());
                prop_assert_eq!(m_agg.version, c_agg.version());

                let m_folded = fold_model_events(Some((state, version)), &m_evs);
                let c_folded = fold_core_events(Some((to_core_state(state), version)), &c_evs);
                let m_folded_core = m_folded.map(|(s, v)| (to_core_state(s), v));
                prop_assert_eq!(&m_folded_core, &c_folded);

                if matches!(step, ModelLiveStep::Command(ModelCommand::Remove)) {
                    prop_assert!(c_folded.is_none());
                } else {
                    prop_assert_eq!(c_folded, Some((c_agg.state().clone(), c_agg.version())));
                }
            }
            (Err(()), Err(())) => {
                prop_assert_eq!(m_agg.state, state);
                prop_assert_eq!(m_agg.version, version);
                prop_assert_eq!(c_agg.state(), &to_core_state(state));
                prop_assert_eq!(c_agg.version(), version);
            }
            (m_other, c_other) => {
                prop_assert!(
                    false,
                    "single-step verdict divergence: model={:?} core={:?}",
                    m_other,
                    c_other
                );
            }
        }
    }
}

#[test]
fn u64_max_and_stopping_boundary_unit_checks() {
    let states = [
        ModelState::Registered,
        ModelState::Starting,
        ModelState::Started,
        ModelState::Suspended,
        ModelState::Stopping,
        ModelState::Stopped,
        ModelState::Failed(1),
    ];
    let steps = [
        ModelLiveStep::Command(ModelCommand::Start),
        ModelLiveStep::Command(ModelCommand::Stop),
        ModelLiveStep::Command(ModelCommand::Suspend),
        ModelLiveStep::Command(ModelCommand::Resume),
        ModelLiveStep::Command(ModelCommand::Reload),
        ModelLiveStep::Command(ModelCommand::Fail(2)),
        ModelLiveStep::Command(ModelCommand::Remove),
        ModelLiveStep::BeginStart,
        ModelLiveStep::ConfirmStart,
        ModelLiveStep::Fail(1),
    ];

    for state in states {
        for step in steps {
            let route_id: RouteId = 42;
            let rname = route_name(route_id);
            let mut m_agg = ModelAggregate {
                route_id,
                state,
                version: u64::MAX,
            };
            let mut c_agg =
                RouteRuntimeAggregate::from_snapshot(rname, to_core_state(state), u64::MAX);

            let m_res = exec_model_step(&mut m_agg, step);
            let c_res = exec_core_step(&mut c_agg, step);

            match (m_res, c_res) {
                (Ok(m_evs), Ok(c_evs)) => {
                    let m_evs_core: Vec<RuntimeEvent> =
                        m_evs.iter().copied().map(to_core_event).collect();
                    assert_eq!(m_evs_core, c_evs);
                    assert_eq!(to_core_state(m_agg.state), *c_agg.state());
                    assert_eq!(m_agg.version, c_agg.version());
                    assert_eq!(m_agg.version, u64::MAX);

                    if m_evs.is_empty() {
                        assert_eq!(m_agg.state, state);
                        assert_eq!(m_agg.version, u64::MAX);
                    }

                    let m_folded = fold_model_events(Some((state, u64::MAX)), &m_evs);
                    let c_folded =
                        fold_core_events(Some((to_core_state(state), u64::MAX)), &c_evs);
                    assert_eq!(m_folded.map(|(s, v)| (to_core_state(s), v)), c_folded);

                    if matches!(step, ModelLiveStep::Command(ModelCommand::Remove)) {
                        assert!(c_folded.is_none());
                    } else {
                        assert_eq!(c_folded, Some((c_agg.state().clone(), c_agg.version())));
                    }
                }
                (Err(()), Err(())) => {
                    assert_eq!(m_agg.state, state);
                    assert_eq!(m_agg.version, u64::MAX);
                    assert_eq!(c_agg.state(), &to_core_state(state));
                    assert_eq!(c_agg.version(), u64::MAX);
                }
                (m_other, c_other) => {
                    panic!(
                        "boundary matrix divergence for state={state:?} step={step:?}: model={m_other:?} core={c_other:?}"
                    );
                }
            }
        }
    }
}
