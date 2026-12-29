//! Verus formal model and unbounded proofs for the ADR-0018 route lifecycle
//! replay and compaction core (ADR-0107 Pilot 1).

#[cfg(verus_keep_ghost)]
#[allow(unused_imports)]
use vstd::prelude::old;
#[allow(unused_imports)]
use vstd::prelude::{Map, Seq, Set, SpecAdd, SpecOrd, SpecSub, View, int, seq, verus};

verus! {

broadcast use vstd::group_vstd_default;

/// Numeric route identifier mirroring `String` route IDs in `camel-core`.
pub type RouteId = u64;

/// Numeric error tag mirroring `String` error payloads in `camel-core`.
pub type ErrorTag = u64;

/// Pure model of `camel_core::RouteRuntimeState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelState {
    Registered,
    Starting,
    Started,
    Suspended,
    Stopping,
    Stopped,
    Failed(ErrorTag),
}

/// Pure model of `RouteRuntimeState::label(&self)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelStatusLabel {
    Registered,
    Starting,
    Started,
    Suspended,
    Stopping,
    Stopped,
    Failed,
}

/// Pure model of `camel_core::RouteLifecycleCommand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelCommand {
    Start,
    Stop,
    Suspend,
    Resume,
    Reload,
    Fail(ErrorTag),
    Remove,
}

/// Pure model of `camel_core::RuntimeEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelEvent {
    RouteRegistered { route_id: RouteId },
    RouteStartRequested { route_id: RouteId },
    RouteStarted { route_id: RouteId },
    RouteFailed { route_id: RouteId, error: ErrorTag },
    RouteStopped { route_id: RouteId },
    RouteSuspended { route_id: RouteId },
    RouteResumed { route_id: RouteId },
    RouteReloaded { route_id: RouteId },
    RouteRemoved { route_id: RouteId },
}

/// Pure model of `camel_core::RouteRuntimeAggregate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelAggregate {
    pub route_id: RouteId,
    pub state: ModelState,
    pub version: u64,
}

/// Single live mutation operation on an active aggregate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelLiveStep {
    Command(ModelCommand),
    BeginStart,
    ConfirmStart,
    Fail(ErrorTag),
}

/// Operation in a single-route lifecycle history with terminal `Remove` and re-`Register`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelGenerationOp {
    Register,
    Step(ModelLiveStep),
}

/// Ghost map/set view of `ModelReplayState`.
pub ghost struct SpecReplayState {
    pub routes: Map<RouteId, ModelAggregate>,
    pub statuses: Map<RouteId, ModelStatusLabel>,
    pub recovered: Set<RouteId>,
}

/// Ghost map view of `ModelCompactCutoffs`.
pub ghost struct SpecCompactCutoffs {
    pub last_removed_seq: Map<RouteId, u64>,
    pub last_registered_seq: Map<RouteId, u64>,
}

/// Pure model of `camel_core::lifecycle_replay_core::ReplayState`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelReplayState {
    pub routes: Vec<(RouteId, ModelAggregate)>,
    pub statuses: Vec<(RouteId, ModelStatusLabel)>,
    pub recovered: Vec<RouteId>,
}

/// Pure model of `camel_core::lifecycle_replay_core::CompactCutoffs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelCompactCutoffs {
    pub last_removed_seq: Vec<(RouteId, u64)>,
    pub last_registered_seq: Vec<(RouteId, u64)>,
}

pub open spec fn spec_assoc_to_map<V>(xs: Seq<(RouteId, V)>) -> Map<RouteId, V>
    decreases xs.len(),
{
    if xs.len() == 0 {
        Map::empty()
    } else {
        spec_assoc_to_map(xs.drop_last()).insert(xs.last().0, xs.last().1)
    }
}

pub open spec fn spec_vec_to_set(xs: Seq<RouteId>) -> Set<RouteId>
    decreases xs.len(),
{
    if xs.len() == 0 {
        Set::empty()
    } else {
        spec_vec_to_set(xs.drop_last()).insert(xs.last())
    }
}

impl View for ModelReplayState {
    type V = SpecReplayState;

    open spec fn view(&self) -> SpecReplayState {
        SpecReplayState {
            routes: spec_assoc_to_map(self.routes@),
            statuses: spec_assoc_to_map(self.statuses@),
            recovered: spec_vec_to_set(self.recovered@),
        }
    }
}

impl View for ModelCompactCutoffs {
    type V = SpecCompactCutoffs;

    open spec fn view(&self) -> SpecCompactCutoffs {
        SpecCompactCutoffs {
            last_removed_seq: spec_assoc_to_map(self.last_removed_seq@),
            last_registered_seq: spec_assoc_to_map(self.last_registered_seq@),
        }
    }
}

fn assoc_get<V: Copy>(xs: &Vec<(RouteId, V)>, k: RouteId) -> (res: Option<V>)
    ensures
        res == if spec_assoc_to_map(xs@).contains_key(k) {
            Some(spec_assoc_to_map(xs@)[k])
        } else {
            None
        },
{
    let mut i: usize = xs.len();
    proof {
        assert(xs@.take(xs@.len() as int) =~= xs@);
    }
    while i > 0
        invariant
            0 <= i <= xs.len(),
            spec_assoc_to_map(xs@).contains_key(k) == spec_assoc_to_map(xs@.take(i as int)).contains_key(k),
            spec_assoc_to_map(xs@).contains_key(k) ==> spec_assoc_to_map(xs@)[k] == spec_assoc_to_map(xs@.take(i as int))[k],
        decreases i,
    {
        i = i - 1;
        proof {
            assert(xs@.take((i + 1) as int).drop_last() =~= xs@.take(i as int));
        }
        if xs[i].0 == k {
            return Some(xs[i].1);
        }
    }
    None
}

fn assoc_remove<V: Copy>(xs: &mut Vec<(RouteId, V)>, k: RouteId)
    ensures
        spec_assoc_to_map(final(xs)@) =~= spec_assoc_to_map(old(xs)@).remove(k),
{
    let mut out: Vec<(RouteId, V)> = Vec::new();
    let mut i: usize = 0;
    while i < xs.len()
        invariant
            0 <= i <= xs.len(),
            spec_assoc_to_map(out@) =~= spec_assoc_to_map(xs@.take(i as int)).remove(k),
        decreases xs.len() - i,
    {
        let entry = xs[i];
        if entry.0 != k {
            let ghost prev_out = out@;
            out.push(entry);
            proof {
                assert(out@.drop_last() =~= prev_out);
            }
        }
        proof {
            assert(xs@.take((i + 1) as int).drop_last() =~= xs@.take(i as int));
        }
        i = i + 1;
    }
    proof {
        assert(xs@.take(xs@.len() as int) =~= xs@);
    }
    *xs = out;
}

fn assoc_insert<V: Copy>(xs: &mut Vec<(RouteId, V)>, k: RouteId, v: V)
    ensures
        spec_assoc_to_map(final(xs)@) =~= spec_assoc_to_map(old(xs)@).insert(k, v),
{
    assoc_remove(xs, k);
    let ghost prev = xs@;
    xs.push((k, v));
    proof {
        assert(xs@.drop_last() =~= prev);
    }
}

fn set_remove(xs: &mut Vec<RouteId>, k: RouteId)
    ensures
        spec_vec_to_set(final(xs)@) =~= spec_vec_to_set(old(xs)@).remove(k),
{
    let mut out: Vec<RouteId> = Vec::new();
    let mut i: usize = 0;
    while i < xs.len()
        invariant
            0 <= i <= xs.len(),
            spec_vec_to_set(out@) =~= spec_vec_to_set(xs@.take(i as int)).remove(k),
        decreases xs.len() - i,
    {
        let entry = xs[i];
        if entry != k {
            let ghost prev_out = out@;
            out.push(entry);
            proof {
                assert(out@.drop_last() =~= prev_out);
            }
        }
        proof {
            assert(xs@.take((i + 1) as int).drop_last() =~= xs@.take(i as int));
        }
        i = i + 1;
    }
    proof {
        assert(xs@.take(xs@.len() as int) =~= xs@);
    }
    *xs = out;
}

fn set_insert(xs: &mut Vec<RouteId>, k: RouteId)
    ensures
        spec_vec_to_set(final(xs)@) =~= spec_vec_to_set(old(xs)@).insert(k),
{
    set_remove(xs, k);
    let ghost prev = xs@;
    xs.push(k);
    proof {
        assert(xs@.drop_last() =~= prev);
    }
}

pub open spec fn spec_event_route_id(event: ModelEvent) -> RouteId {
    match event {
        ModelEvent::RouteRegistered { route_id }
        | ModelEvent::RouteStartRequested { route_id }
        | ModelEvent::RouteStarted { route_id }
        | ModelEvent::RouteFailed { route_id, .. }
        | ModelEvent::RouteStopped { route_id }
        | ModelEvent::RouteSuspended { route_id }
        | ModelEvent::RouteResumed { route_id }
        | ModelEvent::RouteReloaded { route_id }
        | ModelEvent::RouteRemoved { route_id } => route_id,
    }
}

pub open spec fn spec_state_label(state: ModelState) -> ModelStatusLabel {
    match state {
        ModelState::Registered => ModelStatusLabel::Registered,
        ModelState::Starting => ModelStatusLabel::Starting,
        ModelState::Started => ModelStatusLabel::Started,
        ModelState::Suspended => ModelStatusLabel::Suspended,
        ModelState::Stopping => ModelStatusLabel::Stopping,
        ModelState::Stopped => ModelStatusLabel::Stopped,
        ModelState::Failed(_) => ModelStatusLabel::Failed,
    }
}

pub open spec fn spec_state_from_event(event: ModelEvent) -> Option<ModelState> {
    match event {
        ModelEvent::RouteRegistered { .. } => Some(ModelState::Registered),
        ModelEvent::RouteRemoved { .. } => None,
        ModelEvent::RouteFailed { error, .. } => Some(ModelState::Failed(error)),
        ModelEvent::RouteStartRequested { .. } => Some(ModelState::Starting),
        ModelEvent::RouteStarted { .. }
        | ModelEvent::RouteResumed { .. }
        | ModelEvent::RouteReloaded { .. } => Some(ModelState::Started),
        ModelEvent::RouteSuspended { .. } => Some(ModelState::Suspended),
        ModelEvent::RouteStopped { .. } => Some(ModelState::Stopped),
    }
}

pub open spec fn spec_next_version(
    current_state: Option<ModelState>,
    current_version: u64,
    event: ModelEvent,
) -> u64 {
    let inc = !matches!(
        (event, current_state),
        (ModelEvent::RouteStarted { .. }, Some(ModelState::Starting))
    );
    if inc && current_version < u64::MAX { (current_version + 1) as u64 } else { current_version }
}

pub open spec fn spec_apply_route_event(
    current: Option<(ModelState, u64)>,
    event: ModelEvent,
) -> Option<(ModelState, u64)> {
    match event {
        ModelEvent::RouteRegistered { .. } => Some((ModelState::Registered, 0)),
        ModelEvent::RouteRemoved { .. } => None,
        _ => match spec_state_from_event(event) {
            None => None,
            Some(next_state) => {
                let (cur_state, cur_ver) = match current {
                    Some((s, v)) => (Some(s), v),
                    None => (None, 0u64),
                };
                Some((next_state, spec_next_version(cur_state, cur_ver, event)))
            }
        },
    }
}

pub open spec fn spec_replay_step(state: SpecReplayState, event: ModelEvent) -> SpecReplayState {
    let r = spec_event_route_id(event);
    let current = if state.routes.contains_key(r) {
        Some((state.routes[r].state, state.routes[r].version))
    } else {
        None
    };
    match spec_apply_route_event(current, event) {
        Some((s, v)) => SpecReplayState {
            routes: state.routes.insert(r, ModelAggregate { route_id: r, state: s, version: v }),
            statuses: state.statuses.insert(r, spec_state_label(s)),
            recovered: state.recovered.insert(r),
        },
        None => SpecReplayState {
            routes: state.routes.remove(r),
            statuses: state.statuses.remove(r),
            recovered: state.recovered.remove(r),
        },
    }
}

pub open spec fn spec_replay_log(events: Seq<ModelEvent>) -> SpecReplayState
    decreases events.len(),
{
    if events.len() == 0 {
        SpecReplayState { routes: Map::empty(), statuses: Map::empty(), recovered: Set::empty() }
    } else {
        spec_replay_step(spec_replay_log(events.drop_last()), events.last())
    }
}

pub open spec fn spec_observe_cutoff(
    c: SpecCompactCutoffs,
    seq_no: u64,
    event: ModelEvent,
) -> SpecCompactCutoffs {
    match event {
        ModelEvent::RouteRemoved { route_id } => {
            let v = if c.last_removed_seq.contains_key(route_id) && c.last_removed_seq[route_id] >= seq_no {
                c.last_removed_seq[route_id]
            } else { seq_no };
            SpecCompactCutoffs { last_removed_seq: c.last_removed_seq.insert(route_id, v), last_registered_seq: c.last_registered_seq }
        }
        ModelEvent::RouteRegistered { route_id } => {
            let v = if c.last_registered_seq.contains_key(route_id) && c.last_registered_seq[route_id] >= seq_no {
                c.last_registered_seq[route_id]
            } else { seq_no };
            SpecCompactCutoffs { last_removed_seq: c.last_removed_seq, last_registered_seq: c.last_registered_seq.insert(route_id, v) }
        }
        _ => c,
    }
}

pub open spec fn spec_compact_cutoffs(entries: Seq<(u64, ModelEvent)>) -> SpecCompactCutoffs
    decreases entries.len(),
{
    if entries.len() == 0 {
        SpecCompactCutoffs { last_removed_seq: Map::empty(), last_registered_seq: Map::empty() }
    } else {
        spec_observe_cutoff(spec_compact_cutoffs(entries.drop_last()), entries.last().0, entries.last().1)
    }
}

pub open spec fn spec_should_drop(c: SpecCompactCutoffs, seq_no: u64, event: ModelEvent) -> bool {
    let r = spec_event_route_id(event);
    (c.last_removed_seq.contains_key(r) && seq_no <= c.last_removed_seq[r])
        || (c.last_registered_seq.contains_key(r) && seq_no < c.last_registered_seq[r])
}

pub open spec fn spec_filter_entries(
    entries: Seq<(u64, ModelEvent)>,
    c: SpecCompactCutoffs,
) -> Seq<(u64, ModelEvent)>
    decreases entries.len(),
{
    if entries.len() == 0 {
        Seq::empty()
    } else {
        let p = spec_filter_entries(entries.drop_last(), c);
        if spec_should_drop(c, entries.last().0, entries.last().1) { p } else { p.push(entries.last()) }
    }
}

pub open spec fn spec_compact_entries(entries: Seq<(u64, ModelEvent)>) -> Seq<(u64, ModelEvent)> {
    spec_filter_entries(entries, spec_compact_cutoffs(entries))
}

pub open spec fn spec_events(entries: Seq<(u64, ModelEvent)>) -> Seq<ModelEvent> {
    entries.map_values(|e: (u64, ModelEvent)| e.1)
}

pub open spec fn spec_strictly_ascending(entries: Seq<(u64, ModelEvent)>) -> bool {
    forall|i: int, j: int| 0 <= i < j < entries.len() ==> entries[i].0 < entries[j].0
}

pub open spec fn spec_replay_route(events: Seq<ModelEvent>, r: RouteId) -> Option<(ModelState, u64)>
    decreases events.len(),
{
    if events.len() == 0 {
        None
    } else {
        let prev = spec_replay_route(events.drop_last(), r);
        if spec_event_route_id(events.last()) == r {
            spec_apply_route_event(prev, events.last())
        } else { prev }
    }
}

pub open spec fn spec_fold_route_events(
    cur: Option<(ModelState, u64)>,
    evs: Seq<ModelEvent>,
) -> Option<(ModelState, u64)>
    decreases evs.len(),
{
    if evs.len() == 0 { cur } else {
        spec_apply_route_event(spec_fold_route_events(cur, evs.drop_last()), evs.last())
    }
}

pub open spec fn spec_apply_live_step(
    agg: ModelAggregate,
    step: ModelLiveStep,
) -> Option<(Option<ModelAggregate>, Seq<ModelEvent>)> {
    let r = agg.route_id;
    let inc_v = if agg.version < u64::MAX { (agg.version + 1) as u64 } else { agg.version };
    match (step, agg.state) {
        (ModelLiveStep::Command(ModelCommand::Start), ModelState::Registered | ModelState::Stopped) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Started, version: inc_v }),
                seq![ModelEvent::RouteStartRequested { route_id: r }, ModelEvent::RouteStarted { route_id: r }])),
        (ModelLiveStep::Command(ModelCommand::Start), ModelState::Started) =>
            Some((Some(agg), Seq::empty())),
        (ModelLiveStep::Command(ModelCommand::Stop), ModelState::Started | ModelState::Suspended | ModelState::Failed(_)) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Stopped, version: inc_v }),
                seq![ModelEvent::RouteStopped { route_id: r }])),
        (ModelLiveStep::Command(ModelCommand::Stop), ModelState::Stopped) =>
            Some((Some(agg), Seq::empty())),
        (ModelLiveStep::Command(ModelCommand::Suspend), ModelState::Started) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Suspended, version: inc_v }),
                seq![ModelEvent::RouteSuspended { route_id: r }])),
        (ModelLiveStep::Command(ModelCommand::Suspend), ModelState::Suspended) =>
            Some((Some(agg), Seq::empty())),
        (ModelLiveStep::Command(ModelCommand::Resume), ModelState::Suspended) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Started, version: inc_v }),
                seq![ModelEvent::RouteResumed { route_id: r }])),
        (ModelLiveStep::Command(ModelCommand::Resume), ModelState::Started) =>
            Some((Some(agg), Seq::empty())),
        (ModelLiveStep::Command(ModelCommand::Reload), ModelState::Started | ModelState::Suspended | ModelState::Stopped | ModelState::Failed(_)) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Started, version: inc_v }),
                seq![ModelEvent::RouteReloaded { route_id: r }])),
        (ModelLiveStep::Command(ModelCommand::Fail(error)), _) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Failed(error), version: inc_v }),
                seq![ModelEvent::RouteFailed { route_id: r, error }])),
        (ModelLiveStep::Command(ModelCommand::Remove), ModelState::Registered | ModelState::Stopped) =>
            Some((None, seq![ModelEvent::RouteRemoved { route_id: r }])),
        (ModelLiveStep::BeginStart, ModelState::Registered | ModelState::Stopped) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Starting, version: inc_v }),
                seq![ModelEvent::RouteStartRequested { route_id: r }])),
        (ModelLiveStep::BeginStart, ModelState::Starting | ModelState::Started) =>
            Some((Some(agg), Seq::empty())),
        (ModelLiveStep::ConfirmStart, ModelState::Starting) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Started, version: agg.version }),
                seq![ModelEvent::RouteStarted { route_id: r }])),
        (ModelLiveStep::ConfirmStart, ModelState::Started) =>
            Some((Some(agg), Seq::empty())),
        (ModelLiveStep::Fail(error), _) =>
            Some((Some(ModelAggregate { route_id: r, state: ModelState::Failed(error), version: inc_v }),
                seq![ModelEvent::RouteFailed { route_id: r, error }])),
        _ => None,
    }
}

pub open spec fn spec_run_generation_ops(
    r: RouteId,
    ops: Seq<ModelGenerationOp>,
) -> (Option<ModelAggregate>, Seq<ModelEvent>)
    decreases ops.len(),
{
    if ops.len() == 0 {
        (None, Seq::empty())
    } else {
        let (cur, log) = spec_run_generation_ops(r, ops.drop_last());
        match ops.last() {
            ModelGenerationOp::Register => (
                Some(ModelAggregate { route_id: r, state: ModelState::Registered, version: 0 }),
                log.push(ModelEvent::RouteRegistered { route_id: r }),
            ),
            ModelGenerationOp::Step(step) => match cur {
                None => (None, log),
                Some(agg) => match spec_apply_live_step(agg, step) {
                    None => (Some(agg), log),
                    Some((next_opt, evs)) => (next_opt, log + evs),
                },
            },
        }
    }
}

/// Verified exec projection of `RuntimeEvent::route_id`.
pub fn model_event_route_id(event: ModelEvent) -> (res: RouteId)
    ensures
        res == spec_event_route_id(event),
{
    match event {
        ModelEvent::RouteRegistered { route_id }
        | ModelEvent::RouteStartRequested { route_id }
        | ModelEvent::RouteStarted { route_id }
        | ModelEvent::RouteFailed { route_id, .. }
        | ModelEvent::RouteStopped { route_id }
        | ModelEvent::RouteSuspended { route_id }
        | ModelEvent::RouteResumed { route_id }
        | ModelEvent::RouteReloaded { route_id }
        | ModelEvent::RouteRemoved { route_id } => route_id,
    }
}

/// Verified exec projection of `RouteRuntimeState::label`.
pub fn model_state_label(state: ModelState) -> (res: ModelStatusLabel)
    ensures
        res == spec_state_label(state),
{
    match state {
        ModelState::Registered => ModelStatusLabel::Registered,
        ModelState::Starting => ModelStatusLabel::Starting,
        ModelState::Started => ModelStatusLabel::Started,
        ModelState::Suspended => ModelStatusLabel::Suspended,
        ModelState::Stopping => ModelStatusLabel::Stopping,
        ModelState::Stopped => ModelStatusLabel::Stopped,
        ModelState::Failed(_) => ModelStatusLabel::Failed,
    }
}

/// Verified exec projection of `RouteRuntimeAggregate::state_from_event`.
pub fn model_state_from_event(event: ModelEvent) -> (res: Option<ModelState>)
    ensures
        res == spec_state_from_event(event),
{
    match event {
        ModelEvent::RouteRegistered { .. } => Some(ModelState::Registered),
        ModelEvent::RouteRemoved { .. } => None,
        ModelEvent::RouteFailed { error, .. } => Some(ModelState::Failed(error)),
        ModelEvent::RouteStartRequested { .. } => Some(ModelState::Starting),
        ModelEvent::RouteStarted { .. }
        | ModelEvent::RouteResumed { .. }
        | ModelEvent::RouteReloaded { .. } => Some(ModelState::Started),
        ModelEvent::RouteSuspended { .. } => Some(ModelState::Suspended),
        ModelEvent::RouteStopped { .. } => Some(ModelState::Stopped),
    }
}

fn model_next_version(
    current_state: Option<ModelState>,
    current_version: u64,
    event: ModelEvent,
) -> (res: u64)
    ensures
        res == spec_next_version(current_state, current_version, event),
{
    let inc = !matches!(
        (event, current_state),
        (ModelEvent::RouteStarted { .. }, Some(ModelState::Starting))
    );
    if inc && current_version < u64::MAX { current_version + 1 } else { current_version }
}

/// Verified exec projection of `camel_core::lifecycle_replay_core::apply_route_event`.
pub fn model_apply_route_event(
    current: Option<(ModelState, u64)>,
    event: ModelEvent,
) -> (res: Option<(ModelState, u64)>)
    ensures
        res == spec_apply_route_event(current, event),
{
    match event {
        ModelEvent::RouteRegistered { .. } => Some((ModelState::Registered, 0)),
        ModelEvent::RouteRemoved { .. } => None,
        _ => match model_state_from_event(event) {
            None => None,
            Some(next_state) => {
                let (cur_state, cur_ver) = match current {
                    Some((s, v)) => (Some(s), v),
                    None => (None, 0u64),
                };
                Some((next_state, model_next_version(cur_state, cur_ver, event)))
            }
        },
    }
}

/// Verified exec projection of `camel_core::lifecycle_replay_core::replay_step`.
pub fn model_replay_step(state: &mut ModelReplayState, event: ModelEvent)
    ensures
        final(state)@ =~= spec_replay_step(old(state)@, event),
{
    let route_id = model_event_route_id(event);
    let current = match assoc_get(&state.routes, route_id) {
        Some(agg) => Some((agg.state, agg.version)),
        None => None,
    };
    match model_apply_route_event(current, event) {
        Some((next_state, next_version)) => {
            let label = model_state_label(next_state);
            assoc_insert(
                &mut state.routes,
                route_id,
                ModelAggregate {
                    route_id,
                    state: next_state,
                    version: next_version,
                },
            );
            assoc_insert(&mut state.statuses, route_id, label);
            set_insert(&mut state.recovered, route_id);
        }
        None => {
            assoc_remove(&mut state.routes, route_id);
            assoc_remove(&mut state.statuses, route_id);
            set_remove(&mut state.recovered, route_id);
        }
    }
}

/// Verified exec projection of `camel_core::lifecycle_replay_core::replay_log`.
pub fn model_replay_log(events: &[ModelEvent]) -> (state: ModelReplayState)
    ensures
        state@ =~= spec_replay_log(events@),
{
    let mut state = ModelReplayState {
        routes: Vec::new(),
        statuses: Vec::new(),
        recovered: Vec::new(),
    };
    let mut i: usize = 0;
    while i < events.len()
        invariant
            0 <= i <= events.len(),
            state@ =~= spec_replay_log(events@.take(i as int)),
        decreases events.len() - i,
    {
        model_replay_step(&mut state, events[i]);
        proof {
            assert(events@.take((i + 1) as int).drop_last() =~= events@.take(i as int));
        }
        i = i + 1;
    }
    proof {
        assert(events@.take(events@.len() as int) =~= events@);
    }
    state
}

/// Verified exec projection of `camel_core::lifecycle_replay_core::compact_cutoffs`.
pub fn model_compact_cutoffs(entries: &[(u64, ModelEvent)]) -> (cutoffs: ModelCompactCutoffs)
    ensures
        cutoffs@ =~= spec_compact_cutoffs(entries@),
{
    let mut cutoffs = ModelCompactCutoffs {
        last_removed_seq: Vec::new(),
        last_registered_seq: Vec::new(),
    };
    let mut i: usize = 0;
    while i < entries.len()
        invariant
            0 <= i <= entries.len(),
            cutoffs@ =~= spec_compact_cutoffs(entries@.take(i as int)),
        decreases entries.len() - i,
    {
        let (seq_no, ev) = entries[i];
        match ev {
            ModelEvent::RouteRemoved { route_id } => {
                let next_seq = match assoc_get(&cutoffs.last_removed_seq, route_id) {
                    Some(cur) if cur >= seq_no => cur,
                    _ => seq_no,
                };
                assoc_insert(&mut cutoffs.last_removed_seq, route_id, next_seq);
            }
            ModelEvent::RouteRegistered { route_id } => {
                let next_seq = match assoc_get(&cutoffs.last_registered_seq, route_id) {
                    Some(cur) if cur >= seq_no => cur,
                    _ => seq_no,
                };
                assoc_insert(&mut cutoffs.last_registered_seq, route_id, next_seq);
            }
            _ => {}
        }
        proof {
            assert(entries@.take((i + 1) as int).drop_last() =~= entries@.take(i as int));
        }
        i = i + 1;
    }
    proof {
        assert(entries@.take(entries@.len() as int) =~= entries@);
    }
    cutoffs
}

/// Verified exec projection of `camel_core::lifecycle_replay_core::compact_entries`.
pub fn model_compact_entries(entries: &[(u64, ModelEvent)]) -> (out: Vec<(u64, ModelEvent)>)
    ensures
        out@ =~= spec_compact_entries(entries@),
{
    let cutoffs = model_compact_cutoffs(entries);
    let mut out: Vec<(u64, ModelEvent)> = Vec::new();
    let mut i: usize = 0;
    while i < entries.len()
        invariant
            0 <= i <= entries.len(),
            cutoffs@ =~= spec_compact_cutoffs(entries@),
            out@ =~= spec_filter_entries(entries@.take(i as int), cutoffs@),
        decreases entries.len() - i,
    {
        let (seq_no, ev) = entries[i];
        let route_id = model_event_route_id(ev);
        let drop_rem = match assoc_get(&cutoffs.last_removed_seq, route_id) {
            Some(cutoff) => seq_no <= cutoff,
            None => false,
        };
        let drop_reg = match assoc_get(&cutoffs.last_registered_seq, route_id) {
            Some(checkpoint) => seq_no < checkpoint,
            None => false,
        };
        if !(drop_rem || drop_reg) {
            out.push((seq_no, ev));
        }
        proof {
            assert(entries@.take((i + 1) as int).drop_last() =~= entries@.take(i as int));
        }
        i = i + 1;
    }
    proof {
        assert(entries@.take(entries@.len() as int) =~= entries@);
    }
    out
}

/// Verified exec projection of `RouteRuntimeAggregate::register`.
pub fn model_register(route_id: RouteId) -> (res: (ModelAggregate, Vec<ModelEvent>))
    ensures
        res.0 == (ModelAggregate { route_id, state: ModelState::Registered, version: 0 }),
        res.1@ =~= seq![ModelEvent::RouteRegistered { route_id }],
{
    let agg = ModelAggregate {
        route_id,
        state: ModelState::Registered,
        version: 0,
    };
    let mut events = Vec::new();
    events.push(ModelEvent::RouteRegistered { route_id });
    (agg, events)
}

fn apply_emitted_events(agg: &mut ModelAggregate, events: &Vec<ModelEvent>)
    requires
        events@.len() <= 2,
        forall|k: int| 0 <= k < events@.len() - 1 ==> !(events@[k] is RouteRemoved),
    ensures
        final(agg).route_id == old(agg).route_id,
        match spec_fold_route_events(Some((old(agg).state, old(agg).version)), events@) {
            Some((s, v)) => final(agg).state == s && final(agg).version == v,
            None => true,
        },
{
    let mut i: usize = 0;
    while i < events.len()
        invariant
            0 <= i <= events.len(),
            events@.len() <= 2,
            forall|k: int| 0 <= k < events@.len() - 1 ==> !(events@[k] is RouteRemoved),
            agg.route_id == old(agg).route_id,
            i < events.len() ==> spec_fold_route_events(Some((old(agg).state, old(agg).version)), events@.take(i as int)).is_some(),
            match spec_fold_route_events(Some((old(agg).state, old(agg).version)), events@.take(i as int)) {
                Some((s, v)) => agg.state == s && agg.version == v,
                None => true,
            },
        decreases events.len() - i,
    {
        match model_apply_route_event(Some((agg.state, agg.version)), events[i]) {
            Some((next_state, next_version)) => {
                agg.state = next_state;
                agg.version = next_version;
            }
            None => {
                if agg.version < u64::MAX {
                    agg.version = agg.version + 1;
                }
            }
        }
        proof {
            assert(events@.take((i + 1) as int).drop_last() =~= events@.take(i as int));
        }
        i = i + 1;
    }
    proof {
        assert(events@.take(events@.len() as int) =~= events@);
    }
}

/// Verified exec projection of `RouteRuntimeAggregate::apply_command`.
pub fn model_apply_command(
    agg: &mut ModelAggregate,
    cmd: ModelCommand,
) -> (res: Result<Vec<ModelEvent>, ()>)
    ensures
        final(agg).route_id == old(agg).route_id,
        match spec_apply_live_step(*old(agg), ModelLiveStep::Command(cmd)) {
            None => res.is_err() && *final(agg) == *old(agg),
            Some((next_opt, spec_evs)) => match res {
                Ok(evs) => evs@ =~= spec_evs && match next_opt {
                    Some(next) => *final(agg) == next,
                    None => true,
                },
                Err(_) => false,
            },
        },
{
    let route_id = agg.route_id;
    let mut events: Vec<ModelEvent> = Vec::new();
    match (cmd, agg.state) {
        (ModelCommand::Start, ModelState::Registered | ModelState::Stopped) => {
            events.push(ModelEvent::RouteStartRequested { route_id });
            events.push(ModelEvent::RouteStarted { route_id });
        }
        (ModelCommand::Start, ModelState::Started)
        | (ModelCommand::Stop, ModelState::Stopped)
        | (ModelCommand::Suspend, ModelState::Suspended)
        | (ModelCommand::Resume, ModelState::Started) => return Ok(events),
        (ModelCommand::Stop, ModelState::Started | ModelState::Suspended | ModelState::Failed(_)) => {
            events.push(ModelEvent::RouteStopped { route_id });
        }
        (ModelCommand::Suspend, ModelState::Started) => {
            events.push(ModelEvent::RouteSuspended { route_id });
        }
        (ModelCommand::Resume, ModelState::Suspended) => {
            events.push(ModelEvent::RouteResumed { route_id });
        }
        (
            ModelCommand::Reload,
            ModelState::Started | ModelState::Suspended | ModelState::Stopped | ModelState::Failed(_),
        ) => {
            events.push(ModelEvent::RouteReloaded { route_id });
        }
        (ModelCommand::Fail(error), _) => {
            events.push(ModelEvent::RouteFailed { route_id, error });
        }
        (ModelCommand::Remove, ModelState::Registered | ModelState::Stopped) => {
            events.push(ModelEvent::RouteRemoved { route_id });
        }
        _ => return Err(()),
    }
    proof {
        lemma_live_single_step_replay_parity(*old(agg), ModelLiveStep::Command(cmd));
        if let Some((_, se)) = spec_apply_live_step(*old(agg), ModelLiveStep::Command(cmd)) { assert(events@ =~= se); }
    }
    apply_emitted_events(agg, &events);
    Ok(events)
}

/// Verified exec projection of `RouteRuntimeAggregate::begin_start`.
pub fn model_begin_start(agg: &mut ModelAggregate) -> (res: Result<Vec<ModelEvent>, ()>)
    ensures
        final(agg).route_id == old(agg).route_id,
        match spec_apply_live_step(*old(agg), ModelLiveStep::BeginStart) {
            None => res.is_err() && *final(agg) == *old(agg),
            Some((next_opt, spec_evs)) => match res {
                Ok(evs) => evs@ =~= spec_evs && match next_opt {
                    Some(next) => *final(agg) == next,
                    None => true,
                },
                Err(_) => false,
            },
        },
{
    let route_id = agg.route_id;
    let mut events: Vec<ModelEvent> = Vec::new();
    match agg.state {
        ModelState::Registered | ModelState::Stopped => {
            events.push(ModelEvent::RouteStartRequested { route_id });
        }
        ModelState::Starting | ModelState::Started => return Ok(events),
        _ => return Err(()),
    }
    proof { lemma_live_single_step_replay_parity(*old(agg), ModelLiveStep::BeginStart); }
    apply_emitted_events(agg, &events);
    Ok(events)
}

/// Verified exec projection of `RouteRuntimeAggregate::confirm_start`.
pub fn model_confirm_start(agg: &mut ModelAggregate) -> (res: Result<Vec<ModelEvent>, ()>)
    ensures
        final(agg).route_id == old(agg).route_id,
        match spec_apply_live_step(*old(agg), ModelLiveStep::ConfirmStart) {
            None => res.is_err() && *final(agg) == *old(agg),
            Some((next_opt, spec_evs)) => match res {
                Ok(evs) => evs@ =~= spec_evs && match next_opt {
                    Some(next) => *final(agg) == next,
                    None => true,
                },
                Err(_) => false,
            },
        },
{
    let route_id = agg.route_id;
    let mut events: Vec<ModelEvent> = Vec::new();
    match agg.state {
        ModelState::Starting => {
            events.push(ModelEvent::RouteStarted { route_id });
        }
        ModelState::Started => return Ok(events),
        _ => return Err(()),
    }
    proof { lemma_live_single_step_replay_parity(*old(agg), ModelLiveStep::ConfirmStart); }
    apply_emitted_events(agg, &events);
    Ok(events)
}

/// Verified exec projection of `RouteRuntimeAggregate::fail`.
pub fn model_fail(agg: &mut ModelAggregate, error: ErrorTag) -> (evs: Vec<ModelEvent>)
    ensures
        final(agg).route_id == old(agg).route_id,
        match spec_apply_live_step(*old(agg), ModelLiveStep::Fail(error)) {
            Some((Some(next), spec_evs)) => evs@ =~= spec_evs && *final(agg) == next,
            _ => false,
        },
{
    let route_id = agg.route_id;
    let mut events: Vec<ModelEvent> = Vec::new();
    events.push(ModelEvent::RouteFailed { route_id, error });
    proof { lemma_live_single_step_replay_parity(*old(agg), ModelLiveStep::Fail(error)); }
    apply_emitted_events(agg, &events);
    events
}

// =========================================================================
// Theorem 1: Replay domain invariant & unbounded compaction equivalence
// =========================================================================

proof fn lemma_replay_log_per_route(events: Seq<ModelEvent>, r: RouteId)
    ensures
        spec_replay_log(events).routes.contains_key(r) == spec_replay_route(events, r).is_some(),
        spec_replay_log(events).statuses.contains_key(r) == spec_replay_route(events, r).is_some(),
        spec_replay_log(events).recovered.contains(r) == spec_replay_route(events, r).is_some(),
        match spec_replay_route(events, r) {
            Some((st, ver)) => spec_replay_log(events).routes[r] == (ModelAggregate { route_id: r, state: st, version: ver })
                && spec_replay_log(events).statuses[r] == spec_state_label(st),
            None => true,
        },
    decreases events.len(),
{
    if events.len() > 0 {
        lemma_replay_log_per_route(events.drop_last(), r);
    }
}

/// Theorem 1a: Replay preserves `dom(routes) == dom(statuses) == recovered` and label parity.
pub proof fn lemma_replay_domain_invariant(events: Seq<ModelEvent>)
    ensures
        spec_replay_log(events).routes.dom() =~= spec_replay_log(events).statuses.dom(),
        spec_replay_log(events).routes.dom() =~= spec_replay_log(events).recovered,
        forall|r: RouteId|
            spec_replay_log(events).routes.contains_key(r)
                ==> spec_replay_log(events).statuses[r]
                    == spec_state_label(spec_replay_log(events).routes[r].state),
    decreases events.len(),
{
    if events.len() > 0 {
        lemma_replay_domain_invariant(events.drop_last());
    }
}

proof fn lemma_cutoffs_for_route(entries: Seq<(u64, ModelEvent)>, r: RouteId)
    requires
        spec_strictly_ascending(entries),
    ensures
        spec_compact_cutoffs(entries).last_removed_seq.contains_key(r) ==> exists|idx: int|
            0 <= idx < entries.len()
                && entries[idx] == (spec_compact_cutoffs(entries).last_removed_seq[r], ModelEvent::RouteRemoved { route_id: r }),
        spec_compact_cutoffs(entries).last_registered_seq.contains_key(r) ==> exists|idx: int|
            0 <= idx < entries.len()
                && entries[idx] == (spec_compact_cutoffs(entries).last_registered_seq[r], ModelEvent::RouteRegistered { route_id: r }),
        forall|i: int| 0 <= i < entries.len() && (#[trigger] entries[i]).1 == (ModelEvent::RouteRemoved { route_id: r })
            ==> spec_compact_cutoffs(entries).last_removed_seq.contains_key(r)
                && entries[i].0 <= spec_compact_cutoffs(entries).last_removed_seq[r],
        forall|i: int| 0 <= i < entries.len() && (#[trigger] entries[i]).1 == (ModelEvent::RouteRegistered { route_id: r })
            ==> spec_compact_cutoffs(entries).last_registered_seq.contains_key(r)
                && entries[i].0 <= spec_compact_cutoffs(entries).last_registered_seq[r],
    decreases entries.len(),
{
    if entries.len() > 0 {
        let p = entries.drop_last();
        lemma_cutoffs_for_route(p, r);
        let c = spec_compact_cutoffs(entries);
        let cp = spec_compact_cutoffs(p);
        let last = entries.last();
        let li = (entries.len() - 1) as int;
        if c.last_removed_seq.contains_key(r) {
            if last.1 == (ModelEvent::RouteRemoved { route_id: r }) && (!cp.last_removed_seq.contains_key(r) || cp.last_removed_seq[r] < last.0) {
                assert(entries[li] == (c.last_removed_seq[r], ModelEvent::RouteRemoved { route_id: r }));
            } else {
                let k = choose|k: int| 0 <= k < p.len() && p[k] == (cp.last_removed_seq[r], ModelEvent::RouteRemoved { route_id: r });
                assert(entries[k] == p[k]);
            }
        }
        if c.last_registered_seq.contains_key(r) {
            if last.1 == (ModelEvent::RouteRegistered { route_id: r }) && (!cp.last_registered_seq.contains_key(r) || cp.last_registered_seq[r] < last.0) {
                assert(entries[li] == (c.last_registered_seq[r], ModelEvent::RouteRegistered { route_id: r }));
            } else {
                let k = choose|k: int| 0 <= k < p.len() && p[k] == (cp.last_registered_seq[r], ModelEvent::RouteRegistered { route_id: r });
                assert(entries[k] == p[k]);
            }
        }
        assert forall|i: int| 0 <= i < entries.len() && (#[trigger] entries[i]).1 == (ModelEvent::RouteRemoved { route_id: r })
            implies c.last_removed_seq.contains_key(r) && entries[i].0 <= c.last_removed_seq[r]
        by { if i < p.len() { assert(entries[i] == p[i]); } else { assert(entries[i] == last); } };
        assert forall|i: int| 0 <= i < entries.len() && (#[trigger] entries[i]).1 == (ModelEvent::RouteRegistered { route_id: r })
            implies c.last_registered_seq.contains_key(r) && entries[i].0 <= c.last_registered_seq[r]
        by { if i < p.len() { assert(entries[i] == p[i]); } else { assert(entries[i] == last); } };
    }
}

proof fn lemma_filter_element(entries: Seq<(u64, ModelEvent)>, c: SpecCompactCutoffs, k: int)
    requires
        0 <= k < spec_filter_entries(entries, c).len(),
    ensures
        exists|i: int|
            0 <= i < entries.len()
                && spec_filter_entries(entries, c)[k] == entries[i]
                && !spec_should_drop(c, entries[i].0, entries[i].1),
    decreases entries.len(),
{
    let p = entries.drop_last();
    let fp = spec_filter_entries(p, c);
    if spec_should_drop(c, entries.last().0, entries.last().1) || k < fp.len() {
        lemma_filter_element(p, c, k);
        let idx = choose|i: int| 0 <= i < p.len() && fp[k] == p[i] && !spec_should_drop(c, p[i].0, p[i].1);
        assert(entries[idx] == p[idx]);
    } else {
        assert(entries[(entries.len() - 1) as int] == entries.last());
    }
}

proof fn lemma_replay_route_absent(events: Seq<ModelEvent>, r: RouteId)
    requires
        forall|i: int| 0 <= i < events.len() ==> spec_event_route_id(events[i]) != r,
    ensures
        spec_replay_route(events, r).is_none(),
    decreases events.len(),
{
    if events.len() > 0 {
        lemma_replay_route_absent(events.drop_last(), r);
    }
}

proof fn lemma_replay_route_filter(
    entries: Seq<(u64, ModelEvent)>,
    c: SpecCompactCutoffs,
    r: RouteId,
    start: int,
)
    requires
        0 <= start <= entries.len(),
        start == 0
            || entries[start - 1].1 == (ModelEvent::RouteRemoved { route_id: r })
            || (start < entries.len() && entries[start].1 == (ModelEvent::RouteRegistered { route_id: r })),
        forall|i: int| 0 <= i < entries.len() && spec_event_route_id(entries[i].1) == r
            ==> (spec_should_drop(c, entries[i].0, entries[i].1) <==> i < start),
    ensures
        spec_replay_route(spec_events(spec_filter_entries(entries, c)), r)
            == spec_replay_route(spec_events(entries), r),
    decreases entries.len(),
{
    if entries.len() == 0 { return; }
    let li = (entries.len() - 1) as int;
    let p = entries.drop_last();
    let f = spec_filter_entries(entries, c);
    let fp = spec_filter_entries(p, c);
    let last = entries.last();
    assert(spec_events(entries).drop_last() =~= spec_events(p));
    if li < start {
        assert(f =~= fp);
        assert forall|k: int| 0 <= k < fp.len() implies spec_event_route_id(fp[k].1) != r by {
            lemma_filter_element(p, c, k);
        };
        lemma_replay_route_absent(spec_events(fp), r);
    } else if li == start && entries[start].1 == (ModelEvent::RouteRegistered { route_id: r }) {
        assert(spec_events(f).drop_last() =~= spec_events(fp) && spec_events(f).last() == last.1);
    } else {
        lemma_replay_route_filter(p, c, r, start);
        if !spec_should_drop(c, last.0, last.1) {
            assert(spec_events(f).drop_last() =~= spec_events(fp) && spec_events(f).last() == last.1);
        }
    }
}

/// Theorem 1b: Unbounded compaction preserves full `replay_log` state under strictly ascending seqs.
pub proof fn lemma_compaction_replay_equivalence(entries: Seq<(u64, ModelEvent)>)
    requires
        spec_strictly_ascending(entries),
    ensures
        spec_replay_log(spec_events(spec_compact_entries(entries)))
            =~= spec_replay_log(spec_events(entries)),
{
    let c = spec_compact_cutoffs(entries);
    let comp = spec_compact_entries(entries);
    let s1 = spec_replay_log(spec_events(comp));
    let s2 = spec_replay_log(spec_events(entries));
    assert forall|r: RouteId|
        #![trigger s1.routes.dom().contains(r)]
        #![trigger s2.routes.dom().contains(r)]
        #![trigger s1.statuses.dom().contains(r)]
        #![trigger s2.statuses.dom().contains(r)]
        #![trigger s1.recovered.contains(r)]
        #![trigger s2.recovered.contains(r)]
        s1.routes.dom().contains(r) == s2.routes.dom().contains(r)
            && (s1.routes.contains_key(r) ==> s1.routes[r] == s2.routes[r])
            && s1.statuses.dom().contains(r) == s2.statuses.dom().contains(r)
            && (s1.statuses.contains_key(r) ==> s1.statuses[r] == s2.statuses[r])
            && s1.recovered.contains(r) == s2.recovered.contains(r)
    by {
        lemma_cutoffs_for_route(entries, r);
        lemma_replay_log_per_route(spec_events(entries), r);
        lemma_replay_log_per_route(spec_events(comp), r);
        if !c.last_removed_seq.contains_key(r) && !c.last_registered_seq.contains_key(r) {
            lemma_replay_route_filter(entries, c, r, 0);
        } else if c.last_removed_seq.contains_key(r)
            && (!c.last_registered_seq.contains_key(r) || c.last_registered_seq[r] <= c.last_removed_seq[r])
        {
            let k = choose|idx: int| 0 <= idx < entries.len()
                && entries[idx] == (c.last_removed_seq[r], ModelEvent::RouteRemoved { route_id: r });
            lemma_replay_route_filter(entries, c, r, k + 1);
        } else {
            let k = choose|idx: int| 0 <= idx < entries.len()
                && entries[idx] == (c.last_registered_seq[r], ModelEvent::RouteRegistered { route_id: r });
            lemma_replay_route_filter(entries, c, r, k);
        }
    };
    assert(s1.routes =~= s2.routes && s1.statuses =~= s2.statuses && s1.recovered =~= s2.recovered);
}

// =========================================================================
// Theorem 2: Live-versus-replay state and version parity
// =========================================================================

/// Theorem 2a: Single-step live-vs-replay parity from arbitrary `(state, version: u64)`,
/// symbolically covering `u64::MAX` saturation, `Stopping`, idempotent no-ops,
/// two-phase start confirmation, `fail`, and terminal `Remove`.
pub proof fn lemma_live_single_step_replay_parity(agg: ModelAggregate, step: ModelLiveStep)
    ensures
        match spec_apply_live_step(agg, step) {
            None => true,
            Some((next_opt, evs)) =>
                spec_fold_route_events(Some((agg.state, agg.version)), evs) == match next_opt {
                    Some(next) => Some((next.state, next.version)),
                    None => None,
                }
                    && (forall|i: int| 0 <= i < evs.len() ==> spec_event_route_id(evs[i]) == agg.route_id)
                    && (step == ModelLiveStep::Command(ModelCommand::Remove)
                        ==> next_opt.is_none() && evs =~= seq![ModelEvent::RouteRemoved { route_id: agg.route_id }])
                    && (step != ModelLiveStep::Command(ModelCommand::Remove) ==> next_opt.is_some())
                    && (evs.len() == 0 ==> next_opt == Some(agg))
                    && match next_opt {
                        Some(next) => agg.version == u64::MAX ==> next.version == u64::MAX,
                        None => true,
                    },
        },
{
    if let Some((_, evs)) = spec_apply_live_step(agg, step) {
        let s0 = Some((agg.state, agg.version));
        assert(spec_fold_route_events(s0, Seq::empty()) == s0);
        if evs.len() == 2 {
            let e0 = evs.drop_last();
            assert(e0 =~= seq![evs[0]] && e0.drop_last() =~= Seq::<ModelEvent>::empty());
            assert(spec_fold_route_events(s0, e0) == spec_apply_route_event(s0, evs[0]));
        } else if evs.len() == 1 {
            assert(evs.drop_last() =~= Seq::<ModelEvent>::empty());
        }
    }
}

proof fn lemma_replay_route_append(a: Seq<ModelEvent>, b: Seq<ModelEvent>, r: RouteId)
    requires
        forall|i: int| 0 <= i < b.len() ==> spec_event_route_id(b[i]) == r,
    ensures
        spec_replay_route(a + b, r) == spec_fold_route_events(spec_replay_route(a, r), b),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        lemma_replay_route_append(a, b.drop_last(), r);
        assert((a + b).drop_last() =~= a + b.drop_last() && (a + b).last() == b.last());
    }
}

proof fn lemma_live_sequence_replay_route(r: RouteId, ops: Seq<ModelGenerationOp>)
    ensures
        ({
            let (live_opt, emitted) = spec_run_generation_ops(r, ops);
            match live_opt {
                Some(agg) => agg.route_id == r && spec_replay_route(emitted, r) == Some((agg.state, agg.version)),
                None => spec_replay_route(emitted, r).is_none(),
            }
        }),
    decreases ops.len(),
{
    if ops.len() == 0 { return; }
    let p = ops.drop_last();
    lemma_live_sequence_replay_route(r, p);
    let (cur, log) = spec_run_generation_ops(r, p);
    match ops.last() {
        ModelGenerationOp::Register => {
            let ev = ModelEvent::RouteRegistered { route_id: r };
            assert(log.push(ev).drop_last() =~= log && log.push(ev).last() == ev);
        }
        ModelGenerationOp::Step(step) => if let Some(agg) = cur {
            lemma_live_single_step_replay_parity(agg, step);
            if let Some((_, evs)) = spec_apply_live_step(agg, step) {
                lemma_replay_route_append(log, evs, r);
            }
        },
    }
}

/// Theorem 2b: Inductive live-vs-replay parity over arbitrary `Register`-rooted
/// generation sequences with terminal `Remove` and re-`Register`.
pub proof fn lemma_live_sequence_replay_parity(route_id: RouteId, ops: Seq<ModelGenerationOp>)
    ensures
        ({
            let (live_opt, emitted) = spec_run_generation_ops(route_id, ops);
            let replayed = spec_replay_log(emitted);
            replayed.routes.dom() =~= replayed.statuses.dom()
                && replayed.routes.dom() =~= replayed.recovered
                && match live_opt {
                    Some(agg) => agg.route_id == route_id
                        && replayed.routes.contains_key(route_id)
                        && replayed.routes[route_id] == agg
                        && replayed.statuses.contains_key(route_id)
                        && replayed.statuses[route_id] == spec_state_label(agg.state)
                        && replayed.recovered.contains(route_id),
                    None => !replayed.routes.contains_key(route_id)
                        && !replayed.statuses.contains_key(route_id)
                        && !replayed.recovered.contains(route_id),
                }
        }),
{
    let (_, emitted) = spec_run_generation_ops(route_id, ops);
    lemma_live_sequence_replay_route(route_id, ops);
    lemma_replay_domain_invariant(emitted);
    lemma_replay_log_per_route(emitted, route_id);
}

} // verus!
