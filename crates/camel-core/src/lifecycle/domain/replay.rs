use std::collections::{BTreeMap, BTreeSet};

use crate::lifecycle::domain::{RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent};

/// Applies a single [`RuntimeEvent`] to an optional `(state, version)` snapshot
/// for one route, returning the resulting `(state, version)` or `None` when the
/// route is removed.
///
/// Transition rules:
/// - [`RuntimeEvent::RouteRegistered`] resets the route to
///   [`RouteRuntimeState::Registered`] at version `0`.
/// - [`RuntimeEvent::RouteRemoved`] returns `None`.
/// - [`RuntimeEvent::RouteStarted`] from [`RouteRuntimeState::Starting`]
///   confirms the two-phase start without incrementing `version`.
/// - All other events advance `version` with saturating addition
///   (`saturating_add(1)`), starting from `0` when no prior state exists.
#[must_use]
pub fn apply_route_event(
    current: Option<(&RouteRuntimeState, u64)>,
    event: &RuntimeEvent,
) -> Option<(RouteRuntimeState, u64)> {
    match event {
        RuntimeEvent::RouteRegistered { .. } => Some((RouteRuntimeState::Registered, 0)),
        RuntimeEvent::RouteRemoved { .. } => None,
        _ => {
            let next_state = RouteRuntimeAggregate::state_from_event(event)?;
            let (current_state, current_version) = match current {
                Some((state, version)) => (Some(state), version),
                None => (None, 0),
            };
            let increment_version = !matches!(
                (event, current_state),
                (
                    RuntimeEvent::RouteStarted { .. },
                    Some(RouteRuntimeState::Starting)
                )
            );
            let next_version = if increment_version {
                current_version.saturating_add(1)
            } else {
                current_version
            };
            Some((next_state, next_version))
        }
    }
}

/// Deterministic multi-route state reconstructed by replaying [`RuntimeEvent`]s.
///
/// After every [`replay_step`], the key sets of `routes`, `statuses`, and
/// `recovered` remain identical.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplayState {
    /// Reconstructed [`RouteRuntimeAggregate`] keyed by route identifier.
    pub routes: BTreeMap<String, RouteRuntimeAggregate>,
    /// Canonical status label keyed by route identifier.
    pub statuses: BTreeMap<String, String>,
    /// Route identifiers present after replay that require recovery handling.
    pub recovered: BTreeSet<String>,
}

/// Applies one [`RuntimeEvent`] to a mutable [`ReplayState`].
///
/// Updates `routes`, `statuses`, and `recovered` when [`apply_route_event`]
/// yields a next state, or removes the route identifier from all three
/// collections on [`RuntimeEvent::RouteRemoved`].
pub fn replay_step(state: &mut ReplayState, event: &RuntimeEvent) {
    let route_id = event.route_id();
    let current = state
        .routes
        .get(route_id)
        .map(|agg| (agg.state(), agg.version()));

    match apply_route_event(current, event) {
        Some((next_state, next_version)) => {
            let label = next_state.label().to_string();
            state.routes.insert(
                route_id.to_string(),
                RouteRuntimeAggregate::from_snapshot(route_id, next_state, next_version),
            );
            state.statuses.insert(route_id.to_string(), label);
            state.recovered.insert(route_id.to_string());
        }
        None => {
            state.routes.remove(route_id);
            state.statuses.remove(route_id);
            state.recovered.remove(route_id);
        }
    }
}

/// Folds [`replay_step`] over a slice of [`RuntimeEvent`]s starting from an
/// empty [`ReplayState`].
#[must_use]
pub fn replay_log(events: &[RuntimeEvent]) -> ReplayState {
    let mut state = ReplayState::default();
    for event in events {
        replay_step(&mut state, event);
    }
    state
}

/// Per-route compaction cutoffs derived from journal sequence numbers.
///
/// Tracks the highest observed sequence number for [`RuntimeEvent::RouteRemoved`]
/// and [`RuntimeEvent::RouteRegistered`] per route so superseded history can be
/// dropped while preserving [`replay_log`] equivalence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactCutoffs {
    /// Highest observed sequence number of [`RuntimeEvent::RouteRemoved`] per route.
    pub last_removed_seq: BTreeMap<String, u64>,
    /// Highest observed sequence number of [`RuntimeEvent::RouteRegistered`] per route.
    pub last_registered_seq: BTreeMap<String, u64>,
}

impl CompactCutoffs {
    /// Records `seq` for `event` when it establishes a removal or registration
    /// cutoff, keeping the maximum sequence number per route regardless of
    /// observation order.
    pub fn observe(&mut self, seq: u64, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::RouteRemoved { route_id } => {
                self.last_removed_seq
                    .entry(route_id.clone())
                    .and_modify(|cur| *cur = (*cur).max(seq))
                    .or_insert(seq);
            }
            RuntimeEvent::RouteRegistered { route_id } => {
                self.last_registered_seq
                    .entry(route_id.clone())
                    .and_modify(|cur| *cur = (*cur).max(seq))
                    .or_insert(seq);
            }
            _ => {}
        }
    }

    /// Returns `true` when neither removal nor registration cutoffs have been
    /// recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.last_removed_seq.is_empty() && self.last_registered_seq.is_empty()
    }

    /// Returns `true` when the journal entry `(seq, event)` is superseded by a
    /// recorded cutoff for its route.
    #[must_use]
    pub fn should_drop(&self, seq: u64, event: &RuntimeEvent) -> bool {
        let route_id = event.route_id();
        self.last_removed_seq
            .get(route_id)
            .is_some_and(|&cutoff| seq <= cutoff)
            || self
                .last_registered_seq
                .get(route_id)
                .is_some_and(|&checkpoint| seq < checkpoint)
    }
}

/// Computes [`CompactCutoffs`] by folding [`CompactCutoffs::observe`] over an
/// iterator of `(seq, &RuntimeEvent)` entries.
#[must_use]
pub fn compact_cutoffs<'a>(
    entries: impl IntoIterator<Item = (u64, &'a RuntimeEvent)>,
) -> CompactCutoffs {
    let mut cutoffs = CompactCutoffs::default();
    for (seq, event) in entries {
        cutoffs.observe(seq, event);
    }
    cutoffs
}

/// Filters sequence-tagged journal entries using [`compact_cutoffs`], dropping
/// superseded entries while preserving the relative order of surviving entries.
#[must_use]
pub fn compact_entries(entries: &[(u64, RuntimeEvent)]) -> Vec<(u64, RuntimeEvent)> {
    let cutoffs = compact_cutoffs(entries.iter().map(|(seq, ev)| (*seq, ev)));
    if cutoffs.is_empty() {
        return entries.to_vec();
    }
    entries
        .iter()
        .filter(|(seq, ev)| !cutoffs.should_drop(*seq, ev))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::domain::RouteLifecycleCommand;

    fn assert_domain_invariant(state: &ReplayState) {
        let route_keys: BTreeSet<&String> = state.routes.keys().collect();
        let status_keys: BTreeSet<&String> = state.statuses.keys().collect();
        let recovered_keys: BTreeSet<&String> = state.recovered.iter().collect();
        assert_eq!(route_keys, status_keys);
        assert_eq!(route_keys, recovered_keys);
    }

    #[test]
    fn live_command_sequence_and_replay_log_converge() {
        let (mut agg, mut log) = RouteRuntimeAggregate::register("r1");

        log.extend(agg.begin_start().unwrap());
        log.extend(agg.confirm_start().unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Start).unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Suspend).unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Suspend).unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Resume).unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Resume).unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Reload).unwrap());
        log.extend(
            agg.apply_command(RouteLifecycleCommand::Fail("err".into()))
                .unwrap(),
        );
        log.extend(agg.apply_command(RouteLifecycleCommand::Stop).unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Stop).unwrap());
        log.extend(agg.apply_command(RouteLifecycleCommand::Start).unwrap());

        let replayed = replay_log(&log);
        assert_domain_invariant(&replayed);
        assert_eq!(replayed.routes.get("r1"), Some(&agg));
        assert_eq!(
            replayed.statuses.get("r1").map(String::as_str),
            Some(agg.state_label())
        );
        assert!(replayed.recovered.contains("r1"));
    }

    #[test]
    fn standalone_vs_two_phase_route_started_version_deltas() {
        let single_legacy = replay_log(&[
            RuntimeEvent::RouteRegistered {
                route_id: "r-legacy".into(),
            },
            RuntimeEvent::RouteStarted {
                route_id: "r-legacy".into(),
            },
        ]);
        assert_eq!(
            single_legacy.routes.get("r-legacy"),
            Some(&RouteRuntimeAggregate::from_snapshot(
                "r-legacy",
                RouteRuntimeState::Started,
                1,
            ))
        );

        let log = vec![
            RuntimeEvent::RouteRegistered {
                route_id: "r-two-phase".into(),
            },
            RuntimeEvent::RouteStartRequested {
                route_id: "r-two-phase".into(),
            },
            RuntimeEvent::RouteStarted {
                route_id: "r-two-phase".into(),
            },
            RuntimeEvent::RouteRegistered {
                route_id: "r-legacy".into(),
            },
            RuntimeEvent::RouteStarted {
                route_id: "r-legacy".into(),
            },
            RuntimeEvent::RouteStarted {
                route_id: "r-legacy".into(),
            },
        ];

        let replayed = replay_log(&log);
        assert_domain_invariant(&replayed);
        assert_eq!(
            replayed.routes.get("r-two-phase"),
            Some(&RouteRuntimeAggregate::from_snapshot(
                "r-two-phase",
                RouteRuntimeState::Started,
                1,
            ))
        );
        assert_eq!(
            replayed.routes.get("r-legacy"),
            Some(&RouteRuntimeAggregate::from_snapshot(
                "r-legacy",
                RouteRuntimeState::Started,
                2,
            ))
        );
    }

    #[test]
    fn replay_step_saturates_at_u64_max() {
        let mut state = ReplayState::default();
        state.routes.insert(
            "r1".into(),
            RouteRuntimeAggregate::from_snapshot("r1", RouteRuntimeState::Started, u64::MAX),
        );
        state.statuses.insert("r1".into(), "Started".into());
        state.recovered.insert("r1".into());

        replay_step(
            &mut state,
            &RuntimeEvent::RouteStopped {
                route_id: "r1".into(),
            },
        );

        assert_domain_invariant(&state);
        assert_eq!(
            state.routes.get("r1"),
            Some(&RouteRuntimeAggregate::from_snapshot(
                "r1",
                RouteRuntimeState::Stopped,
                u64::MAX,
            ))
        );
        assert_eq!(
            state.statuses.get("r1").map(String::as_str),
            Some("Stopped")
        );
        assert!(state.recovered.contains("r1"));
    }

    #[test]
    fn replay_step_reregister_resets_and_remove_clears_collections() {
        let mut state = ReplayState::default();
        let initial = [
            RuntimeEvent::RouteRegistered {
                route_id: "r1".into(),
            },
            RuntimeEvent::RouteStartRequested {
                route_id: "r1".into(),
            },
            RuntimeEvent::RouteStarted {
                route_id: "r1".into(),
            },
            RuntimeEvent::RouteSuspended {
                route_id: "r1".into(),
            },
            RuntimeEvent::RouteResumed {
                route_id: "r1".into(),
            },
        ];

        for event in &initial {
            replay_step(&mut state, event);
            assert_domain_invariant(&state);
        }
        assert_eq!(
            state.routes.get("r1"),
            Some(&RouteRuntimeAggregate::from_snapshot(
                "r1",
                RouteRuntimeState::Started,
                3,
            ))
        );

        replay_step(
            &mut state,
            &RuntimeEvent::RouteRegistered {
                route_id: "r1".into(),
            },
        );
        assert_domain_invariant(&state);
        assert_eq!(
            state.routes.get("r1"),
            Some(&RouteRuntimeAggregate::from_snapshot(
                "r1",
                RouteRuntimeState::Registered,
                0,
            ))
        );
        assert_eq!(
            state.statuses.get("r1").map(String::as_str),
            Some("Registered")
        );
        assert!(state.recovered.contains("r1"));

        replay_step(
            &mut state,
            &RuntimeEvent::RouteRemoved {
                route_id: "r1".into(),
            },
        );
        assert_domain_invariant(&state);
        assert!(!state.routes.contains_key("r1"));
        assert!(!state.statuses.contains_key("r1"));
        assert!(!state.recovered.contains("r1"));
        assert!(state.routes.is_empty());
        assert!(state.statuses.is_empty());
        assert!(state.recovered.is_empty());
    }

    #[test]
    fn compact_entries_removal_cutoff_preserves_reregistration() {
        let entries = vec![
            (
                0,
                RuntimeEvent::RouteRegistered {
                    route_id: "r1".into(),
                },
            ),
            (
                1,
                RuntimeEvent::RouteStarted {
                    route_id: "r1".into(),
                },
            ),
            (
                2,
                RuntimeEvent::RouteRemoved {
                    route_id: "r1".into(),
                },
            ),
            (
                3,
                RuntimeEvent::RouteRegistered {
                    route_id: "r1".into(),
                },
            ),
            (
                4,
                RuntimeEvent::RouteStartRequested {
                    route_id: "r1".into(),
                },
            ),
        ];

        let compacted = compact_entries(&entries);
        let retained_seqs: Vec<u64> = compacted.iter().map(|(seq, _)| *seq).collect();
        assert_eq!(retained_seqs, vec![3, 4]);

        let original_events: Vec<RuntimeEvent> = entries.into_iter().map(|(_, ev)| ev).collect();
        let compacted_events: Vec<RuntimeEvent> = compacted.into_iter().map(|(_, ev)| ev).collect();
        assert_eq!(replay_log(&compacted_events), replay_log(&original_events));
    }

    #[test]
    fn compact_entries_register_checkpoint_collapses_generations() {
        let mut entries = Vec::new();
        let mut seq = 0u64;
        for _ in 0..3 {
            entries.push((
                seq,
                RuntimeEvent::RouteRegistered {
                    route_id: "r1".into(),
                },
            ));
            seq += 1;
            entries.push((
                seq,
                RuntimeEvent::RouteStartRequested {
                    route_id: "r1".into(),
                },
            ));
            seq += 1;
            entries.push((
                seq,
                RuntimeEvent::RouteStarted {
                    route_id: "r1".into(),
                },
            ));
            seq += 1;
        }

        let compacted = compact_entries(&entries);
        let retained_seqs: Vec<u64> = compacted.iter().map(|(s, _)| *s).collect();
        assert_eq!(retained_seqs, vec![6, 7, 8]);

        let original_events: Vec<RuntimeEvent> = entries.into_iter().map(|(_, ev)| ev).collect();
        let compacted_events: Vec<RuntimeEvent> = compacted.into_iter().map(|(_, ev)| ev).collect();
        assert_eq!(replay_log(&compacted_events), replay_log(&original_events));
    }

    #[test]
    fn compact_entries_interleaved_multi_route_replay_equivalence() {
        // Empty log edge case
        assert!(compact_entries(&[]).is_empty());
        assert!(compact_cutoffs(std::iter::empty()).is_empty());

        let entries = vec![
            (
                10,
                RuntimeEvent::RouteRegistered {
                    route_id: "a".into(),
                },
            ),
            (
                15,
                RuntimeEvent::RouteRegistered {
                    route_id: "b".into(),
                },
            ),
            (
                22,
                RuntimeEvent::RouteStarted {
                    route_id: "a".into(),
                },
            ),
            (
                40,
                RuntimeEvent::RouteRemoved {
                    route_id: "a".into(),
                },
            ),
            (
                41,
                RuntimeEvent::RouteRegistered {
                    route_id: "c".into(),
                },
            ),
            (
                70,
                RuntimeEvent::RouteStartRequested {
                    route_id: "b".into(),
                },
            ),
            (
                99,
                RuntimeEvent::RouteRemoved {
                    route_id: "b".into(),
                },
            ),
            (
                105,
                RuntimeEvent::RouteRegistered {
                    route_id: "b".into(),
                },
            ),
            (
                200,
                RuntimeEvent::RouteFailed {
                    route_id: "c".into(),
                    error: "boom".into(),
                },
            ),
            (
                250,
                RuntimeEvent::RouteStopped {
                    route_id: "d".into(),
                },
            ),
        ];

        let forward_cutoffs = compact_cutoffs(entries.iter().map(|(seq, ev)| (*seq, ev)));
        let reverse_cutoffs = compact_cutoffs(entries.iter().rev().map(|(seq, ev)| (*seq, ev)));
        assert_eq!(forward_cutoffs, reverse_cutoffs);

        let compacted = compact_entries(&entries);
        let original_events: Vec<RuntimeEvent> = entries.into_iter().map(|(_, ev)| ev).collect();
        let compacted_events: Vec<RuntimeEvent> = compacted.into_iter().map(|(_, ev)| ev).collect();

        let original_state = replay_log(&original_events);
        let compacted_state = replay_log(&compacted_events);
        assert_eq!(compacted_state.routes, original_state.routes);
        assert_eq!(compacted_state.statuses, original_state.statuses);
        assert_eq!(compacted_state.recovered, original_state.recovered);
        assert_eq!(compacted_state, original_state);
    }
}
