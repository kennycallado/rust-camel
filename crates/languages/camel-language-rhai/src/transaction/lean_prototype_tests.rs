//! Task 1.2 spike: the native POST-type comparator and its agreement
//! contract with [`super::rhai_values_differ`].
//!
//! Phase 2 compares the post-eval [`Dynamic`] directly against the native
//! pre [`Value`]; these tests pin that for every pair the outbound
//! converter can round-trip, `match` is exactly `!differ`. Signed zero
//! (bit vs `PartialEq`) and char/blob posts (non-matching but
//! outbound-convertible) are the pinned divergences. `json_to_dynamic`
//! builds expected pre dynamics only, never inside the comparator.
//! Signed-zero divergence rows: sibling test `signed_zero_diverges_from_the_differ`.
//!
//! Extracted from `transaction.rs` as a test-only file: the `_tests.rs`
//! suffix plus `#[cfg(test)] #[path = "transaction/lean_prototype_tests.rs"]
//! mod lean_prototype;` wiring is the repo's extraction pattern (camel-api
//! metrics_tests.rs precedent). Module path stays
//! `transaction::lean_prototype`; only the file name marks it as test
//! scope for the line-based lints.

use camel_language_api::LanguageError;
use camel_language_api::Value;
use rhai::{Blob, Dynamic};
use serde_json::json;

use super::EntryDelta;
use super::rhai_values_differ;
use crate::json::JsonNumber;

/// Exact decimal token of a JSON integer above `i64::MAX`.
const WIDE: &str = "18446744073709551615";

/// Compare a post-eval [`Dynamic`] against the native pre [`Value`]
/// without converting the pre image inbound.
///
/// Dispatch is on the POST value's type and each branch constrains the pre
/// backing; a branch that does not apply is a non-match. Comparisons are
/// native and borrowed (no clone-then-cast), with no engine or
/// script-level `==`.
///
/// - int: same `as_i64`; [`JsonNumber`]: same exact token above `i64::MAX`.
/// - float: JSON float with identical bits (the `==` guard excludes NaN).
/// - bool/string/unit: exact backing; map/array: length then recurse.
/// - char/blob: no JSON backing, non-matching but outbound-convertible.
/// - FnPtr, Instant, stream marker, [`crate::json::JsonValue`], exotic:
///   refused outbound, conservative non-match.
fn dynamic_matches_json(post: &Dynamic, pre: &Value) -> bool {
    if post.is_unit() {
        return matches!(pre, Value::Null);
    }
    if let Ok(b) = post.as_bool() {
        return matches!(pre, Value::Bool(p) if *p == b);
    }
    if let Ok(i) = post.as_int() {
        return matches!(pre, Value::Number(n) if n.as_i64() == Some(i));
    }
    if let Ok(f) = post.as_float() {
        let Value::Number(n) = pre else {
            return false;
        };
        return n.as_i64().is_none()
            && n.as_u64().is_none()
            && n.as_f64()
                .is_some_and(|x| x == f && x.to_bits() == f.to_bits());
    }
    if let Some(number) = post.read_lock::<JsonNumber>() {
        let Value::Number(n) = pre else {
            return false;
        };
        return n.as_i64().is_none()
            && n.as_u64().is_some_and(|u| u.to_string() == number.as_str());
    }
    if let Ok(s) = post.as_immutable_string_ref() {
        return matches!(pre, Value::String(p) if p == s.as_str());
    }
    if let Some(map) = post.read_lock::<rhai::Map>() {
        let Value::Object(object) = pre else {
            return false;
        };
        return map.len() == object.len()
            && map.iter().all(|(key, value)| {
                object
                    .get(key.as_str())
                    .is_some_and(|p| dynamic_matches_json(value, p))
            });
    }
    if let Some(array) = post.read_lock::<rhai::Array>() {
        let Value::Array(items) = pre else {
            return false;
        };
        return array.len() == items.len()
            && array
                .iter()
                .zip(items)
                .all(|(value, p)| dynamic_matches_json(value, p));
    }
    // Char and blob have no JSON backing: non-matching but
    // outbound-convertible.
    if post.is_char() || post.is::<rhai::Blob>() {
        return false;
    }
    // Anything else is refused by the outbound converter; conservative
    // non-match.
    false
}

/// One prototype write-back operation: a whole-value assignment or a
/// removal at a native key path.
enum PathDelta {
    /// Assign `value` at `path`, creating intermediate objects.
    Set { path: Vec<String>, value: Value },
    /// Remove the entry at `path`.
    Remove { path: Vec<String> },
}

/// Test-only prototype counters: outbound conversions attempted.
#[derive(Default)]
struct PrototypeStats {
    /// Number of `dynamic_to_value` calls the build attempted.
    outbound_conversions: usize,
}

/// Convert a POST rhai map into native path deltas against the native pre
/// object, descending only where BOTH sides hold a map/object.
///
/// Added keys and changed non-map values are converted whole (one outbound
/// conversion each); equal values emit nothing; keys only present in pre
/// are removals. A refusal aborts the whole build with `Err`, so the caller
/// applies no partial patch.
fn build_path_deltas(
    post: &rhai::Map,
    pre_obj: &serde_json::Map<String, Value>,
    path: &mut Vec<String>,
    stats: &mut PrototypeStats,
    target: &str,
) -> Result<Vec<PathDelta>, LanguageError> {
    let mut deltas = Vec::new();
    for (key, post_v) in post {
        path.push(key.to_string());
        let nested = post_v.read_lock::<rhai::Map>();
        let built = match (nested.as_deref(), pre_obj.get(key.as_str())) {
            (Some(post_map), Some(Value::Object(pre_nested))) => {
                build_path_deltas(post_map, pre_nested, path, stats, target)
            }
            (_, Some(pre_v)) if dynamic_matches_json(post_v, pre_v) => Ok(Vec::new()),
            (_, _) => set_delta(path, post_v, stats, target).map(|d| vec![d]),
        };
        path.pop();
        deltas.extend(built?);
    }
    for key in pre_obj.keys() {
        if !post.contains_key(key.as_str()) {
            path.push(key.clone());
            deltas.push(PathDelta::Remove { path: path.clone() });
            path.pop();
        }
    }
    Ok(deltas)
}

/// Convert `post_v` whole and wrap it as one `Set` delta at `path`.
///
/// The counter increments for every attempted conversion, including a
/// refused one, so a test can prove both scalars were reached.
fn set_delta(
    path: &[String],
    post_v: &Dynamic,
    stats: &mut PrototypeStats,
    target: &str,
) -> Result<PathDelta, LanguageError> {
    stats.outbound_conversions += 1;
    Ok(PathDelta::Set {
        path: path.to_vec(),
        value: crate::converter::dynamic_to_value(post_v.clone(), target)?,
    })
}

/// Apply path deltas to a deep copy of the native pre value.
///
/// Existing object keys assigned in place keep their position under
/// `preserve_order`; new keys append; removals use `shift_remove` so
/// survivors keep their order. A path that does not resolve is a no-op.
fn apply_patch(pre: &Value, deltas: &[PathDelta]) -> Value {
    let mut out = pre.clone();
    for delta in deltas {
        match delta {
            PathDelta::Set { path, value } => {
                if let Some((last, parents)) = path.split_last()
                    && let Some(Value::Object(obj)) = navigate(&mut out, parents, true)
                {
                    obj.insert(last.clone(), value.clone());
                }
            }
            PathDelta::Remove { path } => {
                if let Some((last, parents)) = path.split_last()
                    && let Some(Value::Object(obj)) = navigate(&mut out, parents, false)
                {
                    obj.shift_remove(last);
                }
            }
        }
    }
    out
}

/// Walk the object chain under `value`; when `create`, missing links are
/// inserted, otherwise an absent link makes the whole path a no-op.
fn navigate<'a>(value: &'a mut Value, keys: &[String], create: bool) -> Option<&'a mut Value> {
    let mut cur = value;
    for key in keys {
        let obj = cur.as_object_mut()?;
        if !create && !obj.contains_key(key) {
            return None;
        }
        cur = obj
            .entry(key.clone())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
    }
    Some(cur)
}

/// Deterministic test-only xorshift64* RNG (no new dependency).
struct XorShift(u64);

impl XorShift {
    /// Advance the state and return the next pseudo-random word.
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// One script-like mutation step applied to the post-eval map.
enum Mutation {
    /// Assign a dynamic value at a key path, creating intermediate maps.
    Set(Vec<String>, Dynamic),
    /// Remove the entry at a key path.
    Remove(Vec<String>),
}

/// One JSON scalar of a random kind, including a wide `u64::MAX` int.
fn random_scalar(rng: &mut XorShift) -> Value {
    const TEXT: [&str; 4] = ["héllo", "мир", "漢字", "plain"];
    match rng.next_u64() % 6 {
        0 => Value::String(TEXT[(rng.next_u64() % 4) as usize].to_string()),
        1 => Value::Bool(rng.next_u64().is_multiple_of(2)),
        2 => Value::Null,
        3 => Value::from((rng.next_u64() % 2000) as i64 - 1000),
        4 => Value::from((rng.next_u64() % 16_000) as f64 / 32.0 + 0.5),
        _ => Value::from(u64::MAX),
    }
}

/// Convert one generated JSON scalar into its rhai dynamic form.
fn random_scalar_dynamic(rng: &mut XorShift) -> Dynamic {
    crate::converter::json_to_dynamic(&random_scalar(rng), "property entry")
        .expect("generated JSON converts inbound")
}

/// A random JSON object with unicode keys and nested maps/arrays.
fn random_property_map(rng: &mut XorShift, depth: u32) -> Value {
    const SUFFIX: [&str; 4] = ["", "é", "_ключ", "_漢"];
    let count = 1 + rng.next_u64() % 5;
    let mut obj = serde_json::Map::new();
    for i in 0..count {
        let key = format!("k{i}{}", SUFFIX[(rng.next_u64() % 4) as usize]);
        let value = if depth > 0 && rng.next_u64().is_multiple_of(4) {
            random_property_map(rng, depth - 1)
        } else if depth > 0 && rng.next_u64().is_multiple_of(5) {
            let len = 1 + rng.next_u64() % 3;
            Value::Array((0..len).map(|_| random_scalar(rng)).collect())
        } else {
            random_scalar(rng)
        };
        obj.insert(key, value);
    }
    Value::Object(obj)
}

/// A value the outbound converter refuses: NaN or a rejected token.
fn refusal_value(rng: &mut XorShift) -> Dynamic {
    if rng.next_u64().is_multiple_of(2) {
        Dynamic::from(f64::NAN)
    } else {
        Dynamic::from(JsonNumber::new("1.5"))
    }
}

/// Pick a random element from `items`.
fn pick<T: Clone>(rng: &mut XorShift, items: &[T]) -> T {
    items[(rng.next_u64() as usize) % items.len()].clone()
}

/// Build 3-8 script-like mutations over the map's existing paths.
///
/// Each value-bearing op has ~5% chance of a refusal value instead of a
/// JSON kind; `char`/`blob` are never generated because they convert.
fn random_mutations(rng: &mut XorShift, map: &rhai::Map) -> Vec<Mutation> {
    let (mut leaves, mut maps, mut tops) = (Vec::new(), Vec::new(), Vec::new());
    for (key, value) in map {
        let key = key.to_string();
        tops.push(key.clone());
        if let Some(inner) = value.read_lock::<rhai::Map>() {
            maps.push(key.clone());
            for inner_key in inner.keys() {
                leaves.push(vec![key.clone(), inner_key.to_string()]);
            }
        } else {
            leaves.push(vec![key]);
        }
    }
    let count = 3 + rng.next_u64() % 6;
    let mut ops = Vec::new();
    for i in 0..count {
        let refusal = rng.next_u64().is_multiple_of(20);
        let scalar = |rng: &mut XorShift| {
            if refusal {
                refusal_value(rng)
            } else {
                random_scalar_dynamic(rng)
            }
        };
        match rng.next_u64() % 5 {
            // Set-leaf at an existing leaf path to a random JSON kind.
            0 if !leaves.is_empty() => {
                ops.push(Mutation::Set(pick(rng, &leaves), scalar(rng)));
            }
            // Type-change at an existing top-level path.
            1 if !tops.is_empty() => {
                let value = if refusal {
                    refusal_value(rng)
                } else if rng.next_u64().is_multiple_of(2) {
                    Dynamic::from(rng.next_u64() as i64 % 1000)
                } else {
                    Dynamic::from((0..2).map(|_| scalar(rng)).collect::<rhai::Array>())
                };
                ops.push(Mutation::Set(vec![pick(rng, &tops)], value));
            }
            // Remove a leaf.
            2 if !leaves.is_empty() => ops.push(Mutation::Remove(pick(rng, &leaves))),
            // Add a top-level key.
            3 => ops.push(Mutation::Set(vec![format!("added_{i}")], scalar(rng))),
            // Nested set under an existing top-level map.
            _ if !maps.is_empty() => ops.push(Mutation::Set(
                vec![pick(rng, &maps), format!("nested_{i}")],
                scalar(rng),
            )),
            _ => ops.push(Mutation::Set(vec![format!("added_{i}")], scalar(rng))),
        }
    }
    ops
}

/// Apply mutation ops to the post map; paths deeper than two segments are
/// ignored (the generator never emits them).
fn apply_mutations(map: &mut rhai::Map, mutations: &[Mutation]) {
    for mutation in mutations {
        match mutation {
            Mutation::Set(path, value) => match path.as_slice() {
                [key] => {
                    map.insert(key.as_str().into(), value.clone());
                }
                [outer, inner] => {
                    let mut nested = map
                        .remove(outer.as_str())
                        .and_then(|d| d.try_cast::<rhai::Map>())
                        .unwrap_or_default();
                    nested.insert(inner.as_str().into(), value.clone());
                    map.insert(outer.as_str().into(), Dynamic::from(nested));
                }
                _ => {}
            },
            Mutation::Remove(path) => match path.as_slice() {
                [key] => {
                    map.remove(key.as_str());
                }
                [outer, inner] => {
                    if let Some(slot) = map.get_mut(outer.as_str())
                        && let Some(mut nested) = slot.write_lock::<rhai::Map>()
                    {
                        nested.remove(inner.as_str());
                    }
                }
                _ => {}
            },
        }
    }
}

/// Convert a JSON value and cast it to the root map the write-back expects.
fn inbound_map(value: &Value) -> rhai::Map {
    crate::converter::json_to_dynamic(value, "property entry")
        .expect("pre converts inbound")
        .try_cast::<rhai::Map>()
        .expect("root object binds as a map")
}

/// Apply today's entry deltas the way production does: from the original
/// map, `Set` inserts, `Remove` removes.
fn apply_entry_deltas(pre: &Value, deltas: &[(String, EntryDelta)]) -> Value {
    let mut out = pre.clone();
    let obj = out.as_object_mut().expect("pre is an object");
    for (key, delta) in deltas {
        match delta {
            EntryDelta::Set(v) => {
                obj.insert(key.clone(), v.clone());
            }
            EntryDelta::Remove => {
                obj.remove(key);
            }
        }
    }
    out
}

/// Assert `match == !differ` for one `(pre, post)` pair, using the inbound
/// conversion of `pre` as the differ's left side.
fn assert_agrees(name: &str, pre: &Value, post: &Dynamic) {
    let pre_dyn =
        crate::converter::json_to_dynamic(pre, "value").expect("pre value converts inbound");
    let matches = dynamic_matches_json(post, pre);
    assert_eq!(matches, !rhai_values_differ(&pre_dyn, post), "{name}");
}

/// Every scalar kind the outbound converter can produce, plus the two
/// non-matching but outbound-convertible post shapes.
fn scalar_rows() -> Vec<(&'static str, Value, Dynamic)> {
    // A blob is non-matching but outbound-convertible: same treatment as
    // the char row.
    let blob = Dynamic::from(Blob::from(vec![104_u8, 105]));
    vec![
        ("bool-agree", json!(true), Dynamic::from(true)),
        ("bool-differ", json!(true), Dynamic::from(false)),
        ("int-agree", json!(42_i64), Dynamic::from(42_i64)),
        ("int-differ", json!(42_i64), Dynamic::from(43_i64)),
        // Type boundary: 2 and 2.0 are different JSON and must differ.
        ("int-pre-float-post", json!(2_i64), Dynamic::from(2.0_f64)),
        ("float-pre-int-post", json!(2.0_f64), Dynamic::from(2_i64)),
        ("float-agree-bit-equal", json!(1.5), Dynamic::from(1.5_f64)),
        ("float-differ", json!(1.5), Dynamic::from(2.5_f64)),
        (
            "wide-int-agree",
            json!(u64::MAX),
            Dynamic::from(JsonNumber::new(WIDE)),
        ),
        (
            "wide-int-token-differ",
            json!(u64::MAX),
            Dynamic::from(JsonNumber::new("5")),
        ),
        (
            "json-number-vs-float",
            json!(1.5),
            Dynamic::from(JsonNumber::new("5")),
        ),
        ("unit-agree", json!(null), Dynamic::UNIT),
        ("unit-vs-int", json!(null), Dynamic::from(0_i64)),
        ("string-agree", json!("hi"), Dynamic::from("hi")),
        ("string-differ", json!("hi"), Dynamic::from("ho")),
        // json_to_dynamic never produces a char, so this row compares
        // comparator-false against differ-true.
        ("char-post", json!("x"), Dynamic::from('x')),
        // Stronger than `Value::String("x")`: equal bytes still fail the type mismatch.
        ("blob-post", json!("hi"), blob),
        // Non-finite floats are outbound-refused, hence differ-true.
        ("nan-post", json!(1.5), Dynamic::from(f64::NAN)),
    ]
}

#[test]
fn dynamic_matches_json_agrees_on_every_scalar_kind() {
    for (name, pre, post) in scalar_rows() {
        assert_agrees(name, &pre, &post);
    }
}

#[test]
fn dynamic_matches_json_agrees_on_nested_maps_and_arrays() {
    let nested = json!({"m": {"a": 1}, "arr": [1, "x"]});
    let deep = json!({"m": {"a": {"b": 2}}});
    let two_keys = json!({"m": {"a": 1, "b": 2}});
    let swapped_key = json!({"m": {"a": 1, "c": 2}});
    let deep_leaf_changed = json!({"m": {"a": {"b": 3}}});
    let arr = json!({"arr": [1, 2]});
    let nested_arr = json!({"arr": [[1, 2], [3]]});
    let map_in_arr = json!({"arr": [{"k": 1}]});
    let unicode = json!({"ключ": {"v": 1}});
    let x_map = json!({"x": {"a": 1}});
    let x_array = json!({"x": [1]});
    let rows = vec![
        ("nested-same", nested.clone(), nested.clone(), true),
        ("nested-deep-equal", deep.clone(), deep.clone(), true),
        (
            "nested-len",
            two_keys.clone(),
            json!({"m": {"a": 1}}),
            false,
        ),
        // Same length, one key absent and another extra: reaches the key
        // lookup, not the length check.
        ("nested-missing-key-same-len", two_keys, swapped_key, false),
        ("nested-deep-leaf", deep, deep_leaf_changed, false),
        ("arr-len", arr.clone(), json!({"arr": [1]}), false),
        ("arr-elem", arr, json!({"arr": [1, 3]}), false),
        ("arr-nested", nested_arr.clone(), nested_arr.clone(), true),
        ("map-in-arr", map_in_arr.clone(), map_in_arr.clone(), true),
        ("type-change-map-vs-array", x_map, x_array, false),
        ("empty-containers", json!({}), json!({}), true),
        ("unicode-keys", unicode.clone(), unicode.clone(), true),
    ];
    for (name, pre, post_value, expected) in rows {
        let pre_dyn =
            crate::converter::json_to_dynamic(&pre, "value").expect("pre converts inbound");
        let post =
            crate::converter::json_to_dynamic(&post_value, "value").expect("post converts inbound");
        let matches = dynamic_matches_json(&post, &pre);
        let differ = !rhai_values_differ(&pre_dyn, &post);
        assert_eq!(matches, expected, "{name}: comparator");
        assert_eq!(differ, expected, "{name}: differ");
    }
}

/// Central oracle: the path-delta patch must equal today's whole-entry
/// write-back on both outcome and resulting value across random inputs.
///
/// Also prints the total outbound conversions spent by the prototype on
/// successful cases — the phase-2 cost the mission wants to remove.
#[test]
fn prototype_writeback_equals_map_deltas_on_random_inputs() {
    const SEED: u64 = 0x517C_C1B0_6666_0001;
    const CASES: usize = 256;
    let mut rng = XorShift(SEED);
    let (mut ok_cases, mut err_cases, mut conversions) = (0usize, 0usize, 0usize);
    for case in 0..CASES {
        let pre = random_property_map(&mut rng, 3);
        let pre_obj = pre.as_object().expect("generator emits an object").clone();
        let pre_map = inbound_map(&pre);
        let mut post_map = pre_map.clone();
        let mutations = random_mutations(&mut rng, &post_map);
        apply_mutations(&mut post_map, &mutations);

        let (a_ok, a_out) = match super::map_deltas(&pre_map, &post_map, "property entry") {
            Ok(deltas) => (true, apply_entry_deltas(&pre, &deltas)),
            Err(_) => (false, pre.clone()),
        };
        let mut stats = PrototypeStats::default();
        let mut path = Vec::new();
        let (b_ok, b_out) =
            match build_path_deltas(&post_map, &pre_obj, &mut path, &mut stats, "property entry") {
                Ok(deltas) => (true, apply_patch(&pre, &deltas)),
                Err(_) => (false, pre.clone()),
            };

        assert_eq!(a_ok, b_ok, "case {case}: outcome");
        if a_ok {
            assert_eq!(a_out, b_out, "case {case}: patched value");
            conversions += stats.outbound_conversions;
            ok_cases += 1;
        } else {
            err_cases += 1;
        }
    }
    println!("random-run Ok outbound conversions: {conversions}; ok={ok_cases} err={err_cases}");
    assert!(
        ok_cases > 0,
        "seed must produce at least one successful case"
    );

    // (a) A leaf set is one leaf Set, not a whole-container Set.
    let pre = json!({"buf": {"k0": 1, "k1": 2}});
    let pre_obj = pre.as_object().expect("object").clone();
    let pre_map = inbound_map(&pre);
    let mut post_map = pre_map.clone();
    post_map
        .get_mut("buf")
        .expect("buf exists")
        .write_lock::<rhai::Map>()
        .expect("buf is a map")
        .insert("k1".into(), Dynamic::from(42_i64));
    let mut stats = PrototypeStats::default();
    let mut path = Vec::new();
    let leaf = build_path_deltas(&post_map, &pre_obj, &mut path, &mut stats, "property entry")
        .expect("leaf mutation converts");
    assert_eq!(leaf.len(), 1, "exactly one leaf delta");
    match &leaf[0] {
        PathDelta::Set { path, value } => {
            assert_eq!(path.clone(), vec!["buf".to_string(), "k1".to_string()]);
            assert_eq!(value.clone(), json!(42));
        }
        _ => panic!("expected a leaf Set"),
    }
    assert_eq!(stats.outbound_conversions, 1, "one leaf conversion");
    let today = super::map_deltas(&pre_map, &post_map, "property entry").expect("today converts");
    assert_eq!(today.len(), 1);
    match &today[0] {
        (key, EntryDelta::Set(v)) => {
            assert_eq!(key.as_str(), "buf");
            assert_eq!(v.clone(), json!({"k0": 1, "k1": 42}));
        }
        _ => panic!("expected one whole-container Set"),
    }

    // (b) Removing from a four-key object preserves survivor order.
    let pre = json!({"a": 1, "b": 2, "c": 3, "d": 4});
    let pre_obj = pre.as_object().expect("object").clone();
    let mut post_map = inbound_map(&pre);
    post_map.remove("b");
    let mut stats = PrototypeStats::default();
    let mut path = Vec::new();
    let deltas = build_path_deltas(&post_map, &pre_obj, &mut path, &mut stats, "property entry")
        .expect("removal converts");
    assert_eq!(deltas.len(), 1, "one removal");
    let patched = apply_patch(&pre, &deltas);
    let keys: Vec<&str> = patched
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["a", "c", "d"], "shift_remove keeps survivor order");

    // (c) A refusal after a valid change commits nothing on either path,
    // and both counters prove both scalars were attempted.
    let pre = json!({"a_good": 1, "z_bad": 2});
    let pre_obj = pre.as_object().expect("object").clone();
    let pre_map = inbound_map(&pre);
    let mut post_map = pre_map.clone();
    post_map.insert("a_good".into(), Dynamic::from(9_i64));
    post_map.insert("z_bad".into(), Dynamic::from(f64::NAN));
    let before = crate::converter::outbound_node_visits();
    let today = super::map_deltas(&pre_map, &post_map, "property entry");
    let today_visits = crate::converter::outbound_node_visits() - before;
    assert!(today.is_err(), "today must refuse NaN");
    assert_eq!(today_visits, 2, "both scalar conversions were attempted");
    let a_dest = match today {
        Ok(deltas) => apply_entry_deltas(&pre, &deltas),
        Err(_) => pre.clone(),
    };

    let mut stats = PrototypeStats::default();
    let mut path = Vec::new();
    let proto = build_path_deltas(&post_map, &pre_obj, &mut path, &mut stats, "property entry");
    assert!(proto.is_err(), "prototype must refuse NaN");
    assert_eq!(
        stats.outbound_conversions, 2,
        "both scalar conversions were attempted"
    );
    let b_dest = match proto {
        Ok(deltas) => apply_patch(&pre, &deltas),
        Err(_) => pre.clone(),
    };
    assert_eq!(
        a_dest,
        json!({"a_good": 1, "z_bad": 2}),
        "today destination untouched"
    );
    assert_eq!(b_dest, a_dest, "prototype destination untouched");
}

/// Documented deliberate divergence: the comparator compares float bits
/// (`-0.0 != 0.0`) while [`rhai_values_differ`] uses `PartialEq` (equal);
/// phase 2 accepts it — the zero sign is not observable through JSON.
#[test]
fn signed_zero_diverges_from_the_differ() {
    for (pre, post) in [
        (Value::from(-0.0_f64), Dynamic::from(0.0_f64)),
        (Value::from(0.0_f64), Dynamic::from(-0.0_f64)),
    ] {
        let pre_dyn =
            crate::converter::json_to_dynamic(&pre, "value").expect("pre value converts inbound");
        assert!(!dynamic_matches_json(&post, &pre), "bits mismatch: {pre}");
        assert!(!rhai_values_differ(&pre_dyn, &post), "differ must be false");
    }
}
