//! Rhai size-check canary (bd rc-m01r9, ADR-0104).
//!
//! These tests pin the rhai 1.27 facts that made a lazy custom-type property
//! view unsound. They are a canary, not a feature test: if a rhai upgrade moves
//! any of them, the wording of ADR-0104 (and the viability of a future lazy
//! view) must be re-examined, and this file is where that shows up.
//!
//! 1. A custom type registered under the name `"map"` reports `type_of` as
//!    `"map"` (identity parity), and indexer get/set work on it.
//! 2. rhai dispatches by concrete `TypeId`: the custom type does NOT inherit
//!    native Map functions (`get`, `is_empty`, `to_json` fail) — a view would
//!    have to register the whole surface.
//! 3. Plain map assignment deep-copies (no aliasing); `into_shared` aliases, so
//!    cross-evaluation sharing is unsound.
//! 4. `max_map_size`: a dot write checks the receiver aggregate and refuses; an
//!    index write on the same fixture checks only the item and commits.
//!
//! Fact 4 is the structural reason the view was withdrawn: rhai sizes a custom
//! type as zero (`calc_data_sizes`), so a handle registered as `"map"` escapes
//! the aggregate check that eager binding gets for free, and no setter-side rule
//! can tell a dot-write fallback from a plain index write. See ADR-0104,
//! "Alternatives considered".

use rhai::Dynamic;
use rhai::Engine;
use rhai::Map;
use rhai::Scope;

/// A minimal custom type: one integer payload served through the indexer.
#[derive(Clone)]
struct ChunkView {
    payload: i64,
}

#[test]
fn canary_custom_type_named_map_identity_and_indexer() {
    let mut engine = Engine::new_raw();
    engine.register_type_with_name::<ChunkView>("map");
    engine.register_indexer_get(|view: &mut ChunkView, _key: String| -> i64 { view.payload });
    engine.register_indexer_set(|view: &mut ChunkView, _key: String, value: i64| {
        view.payload = value;
    });

    let mut scope = Scope::new();
    scope.push("view", ChunkView { payload: 41 });

    let type_of = engine
        .eval_with_scope::<String>(&mut scope.clone(), "type_of(view)")
        .expect("type_of evaluates");
    assert_eq!(
        type_of, "map",
        "custom type registered as \"map\" must report map identity"
    );

    let got: i64 = engine
        .eval_with_scope(&mut scope.clone(), r#"view["k3"]"#)
        .expect("index get works");
    assert_eq!(got, 41, "indexer get must serve the payload");

    let after_set: i64 = engine
        .eval_with_scope(&mut scope, r#"view["k3"] = 42; view["k3"]"#)
        .expect("index set works");
    assert_eq!(after_set, 42, "indexer set must land");
}

#[test]
fn canary_type_id_dispatch_excludes_native_map_fns() {
    // rhai dispatches by TypeId: registering under the NAME "map" does not
    // give the custom type the native Map function surface. The control proves
    // the functions EXIST for real maps on the same engine (full package
    // engine, not new_raw), so a failure on the view is dispatch, not
    // absence.
    let mut engine = Engine::new();
    engine.register_type_with_name::<ChunkView>("map");

    let mut control = Scope::new();
    control.push("m", Map::new());
    let control_ok = engine.eval_with_scope::<Dynamic>(&mut control, r#"get(m, "k")"#);
    assert!(
        control_ok.is_ok(),
        "control: native map fn must exist for real maps"
    );

    let mut scope = Scope::new();
    scope.push("view", ChunkView { payload: 41 });

    for expr in [r#"get(view, "k3")"#, "view.is_empty()", "to_json(view)"] {
        let outcome = engine.eval_with_scope::<Dynamic>(&mut scope.clone(), expr);
        assert!(
            outcome.is_err(),
            "native map function must NOT reach a custom type: {expr}"
        );
    }
}

#[test]
fn canary_map_assignment_copies_shared_aliases() {
    let engine = Engine::new_raw();

    // Plain maps: assignment deep-copies; writes through one variable do not
    // reach the other.
    let plain = {
        let mut inner = Map::new();
        inner.insert("k0".into(), Dynamic::from(1_i64));
        Dynamic::from(inner)
    };
    let mut scope = Scope::new();
    scope.push("plain", plain.clone());
    scope.push("plain_copy", plain);
    let copy_read: i64 = engine
        .eval_with_scope(&mut scope, r#"plain["k0"] = 99; plain_copy["k0"]"#)
        .expect("plain write contrast");
    assert_eq!(copy_read, 1, "plain map assignment must not alias");

    // Shared maps: writes go through every handle — cross-eval sharing would
    // leak tentative mutations, so the design rejects it.
    let shared = {
        let mut inner = Map::new();
        inner.insert("k0".into(), Dynamic::from(1_i64));
        Dynamic::from(inner).into_shared()
    };
    let mut scope2 = Scope::new();
    scope2.push("shared_big", shared.clone());
    scope2.push("alias", shared);
    engine
        .eval_with_scope::<()>(&mut scope2.clone(), r#"shared_big["k0"] = 99"#)
        .expect("shared write");
    let alias_read: i64 = engine
        .eval_with_scope(&mut scope2, r#"alias["k0"]"#)
        .expect("alias read");
    assert_eq!(
        alias_read, 99,
        "shared handles must alias (the hazard the design rejects)"
    );
}

#[test]
fn canary_max_map_size_dot_write_checks_index_write_does_not() {
    // Dot write: the receiver aggregate is checked and the over-limit write
    // is refused (the shape every canonical limit scenario pins).
    let mut limited = Engine::new_raw();
    limited.set_max_map_size(4);
    let dot_refused = limited
        .eval::<Dynamic>(
            r#"
let m = #{};
m.x = #{a: 1, b: 2, c: 3, d: 4};
m
"#,
        )
        .is_err();
    assert!(
        dot_refused,
        "dot write over the aggregate limit must refuse"
    );

    // Index write on the same fixture: rhai checks only the written item, so
    // the same content commits — the parity the view's indexer would have had
    // to replicate, and could not for a dot-write fallback.
    let index_accepted = limited
        .eval::<Dynamic>(
            r#"
let m = #{};
m["x"] = #{a: 1, b: 2, c: 3, d: 4};
m
"#,
        )
        .is_ok();
    assert!(
        index_accepted,
        "index write over the aggregate limit must commit (item check only)"
    );
}
