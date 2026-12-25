use camel_core::lifecycle_replay_core::{
    CompactCutoffs, ReplayState, apply_route_event, compact_cutoffs, compact_entries, replay_log,
    replay_step,
};
use camel_core::{RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent};

#[test]
fn external_consumer_uses_lifecycle_replay_core_without_default_features() {
    let entries = vec![
        (
            0,
            RuntimeEvent::RouteRegistered {
                route_id: "r1".into(),
            },
        ),
        (
            1,
            RuntimeEvent::RouteStartRequested {
                route_id: "r1".into(),
            },
        ),
        (
            2,
            RuntimeEvent::RouteStarted {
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
            RuntimeEvent::RouteStarted {
                route_id: "r1".into(),
            },
        ),
        (
            5,
            RuntimeEvent::RouteRegistered {
                route_id: "r2".into(),
            },
        ),
        (
            6,
            RuntimeEvent::RouteRemoved {
                route_id: "r2".into(),
            },
        ),
    ];

    // Exercise apply_route_event directly
    assert_eq!(
        apply_route_event(
            Some((&RouteRuntimeState::Starting, 1)),
            &RuntimeEvent::RouteStarted {
                route_id: "r1".into(),
            }
        ),
        Some((RouteRuntimeState::Started, 1))
    );

    // Exercise CompactCutoffs derives and API
    let empty_cutoffs = CompactCutoffs::default();
    assert!(empty_cutoffs.is_empty());
    let cutoffs = compact_cutoffs(entries.iter().map(|(seq, ev)| (*seq, ev)));
    assert_eq!(cutoffs.clone(), cutoffs);
    assert!(!format!("{cutoffs:?}").is_empty());
    assert!(cutoffs.should_drop(0, &entries[0].1));
    assert!(!cutoffs.should_drop(3, &entries[3].1));

    // Exercise compact_entries + replay_log + replay_step + ReplayState derives
    let compacted = compact_entries(&entries);
    let raw_events: Vec<RuntimeEvent> = entries.into_iter().map(|(_, ev)| ev).collect();
    let compacted_events: Vec<RuntimeEvent> = compacted.into_iter().map(|(_, ev)| ev).collect();

    let mut stepped = ReplayState::default();
    for event in &compacted_events {
        replay_step(&mut stepped, event);
    }
    let from_log = replay_log(&raw_events);
    let from_compacted = replay_log(&compacted_events);

    assert_eq!(stepped, from_log);
    assert_eq!(from_compacted, from_log);
    assert_eq!(from_log.clone(), from_log);
    assert!(!format!("{from_log:?}").is_empty());
    assert_eq!(
        from_log.routes.get("r1"),
        Some(&RouteRuntimeAggregate::from_snapshot(
            "r1",
            RouteRuntimeState::Started,
            1,
        ))
    );
    assert_eq!(
        from_log.statuses.get("r1").map(String::as_str),
        Some("Started")
    );
    assert!(from_log.recovered.contains("r1"));
    assert!(!from_log.routes.contains_key("r2"));
}
