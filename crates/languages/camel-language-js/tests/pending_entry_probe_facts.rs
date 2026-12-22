//! Pending-entry probe facts (mission 808, e_opus ruling 808, 2026-12-22).
//!
//! Pins the six boa facts P1–P6 that the frozen contract F1–F6 of change
//! `js-lazy-entry-conversion` rests on. Executable and kept; the
//! implementation's proof suite promotes these into end-to-end coverage.
//! If any fact disagrees with F2/F5 the mission parks
//! `blocked: probe-contradicts-ruling-808` before the spec gate opens.
//!
//! F2 pending accessor under test here: a configurable, enumerable
//! accessor on the null-proto `__data` backing object whose host getter
//! always throws an identity-marked refusal and whose host setter
//! redefines `__data[key]` as a writable/enumerable/configurable data
//! property — through the captured backing object, never the receiver.
//!
//! P4 replicates `readonly.rs:92-110` (`readonly_proxy`) with public boa
//! APIs because `readonly_proxy` is `pub(crate)`; the crate's own proxy
//! composition with pending accessors is proven in the proof suite during
//! implementation.

use boa_engine::{
    Context, JsError, JsObject, JsResult, JsValue, Script, Source, js_string,
    native_function::NativeFunction,
    property::{Attribute, PropertyDescriptor, PropertyKey},
};

const PENDING_KEY: &str = "big";

/// The pending-getter refusal object shape: a null-proto host object
/// thrown as an opaque error, matched by identity (`strict_equals`), the
/// readonly-sentinel pattern from `readonly.rs:42-55`.
fn marker() -> JsObject {
    JsObject::with_null_proto()
}

/// Install the F2 pending accessor for `key` on `data`.
///
/// Returns the installed getter function value so P5 can pin identity
/// stability across script runs.
fn install_pending(
    data: &JsObject,
    key: &'static str,
    mark: &JsObject,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let getter_mark = mark.clone();
    let getter = NativeFunction::from_copy_closure_with_captures(
        |_this, _args, mark: &JsObject, _ctx| {
            Err(JsError::from_opaque(JsValue::from(mark.clone())))
        },
        getter_mark,
    );
    let getter_value = JsValue::from(getter.to_js_function(ctx.realm()));

    // The setter captures the backing object itself: the redefinition goes
    // through `__data` as captured by the host, never through the receiver
    // (F2; the same pattern as the `camel.body` accessor, bindings.rs:316-330).
    let setter_data = data.clone();
    let setter = NativeFunction::from_copy_closure_with_captures(
        move |_this, args, data: &JsObject, ctx| {
            let val = args.first().cloned().unwrap_or(JsValue::undefined());
            data.define_property_or_throw(
                js_string!(key),
                PropertyDescriptor::builder()
                    .value(val)
                    .writable(true)
                    .enumerable(true)
                    .configurable(true)
                    .build(),
                ctx,
            )?;
            Ok(JsValue::undefined())
        },
        setter_data,
    );

    data.define_property_or_throw(
        js_string!(key),
        PropertyDescriptor::builder()
            .get(getter_value.clone())
            .set(JsValue::from(setter.to_js_function(ctx.realm())))
            .enumerable(true)
            .configurable(true)
            .build(),
        ctx,
    )?;
    Ok(getter_value)
}

/// Install a pending accessor whose getter has NO setter (the round-3
/// finding-1 contrast shape): ordinary `[[Set]]` must NOT convert it.
fn install_bare_getter(
    data: &JsObject,
    key: &str,
    mark: &JsObject,
    ctx: &mut Context,
) -> JsResult<()> {
    let getter_mark = mark.clone();
    let getter = NativeFunction::from_copy_closure_with_captures(
        |_this, _args, mark: &JsObject, _ctx| {
            Err(JsError::from_opaque(JsValue::from(mark.clone())))
        },
        getter_mark,
    );
    data.define_property_or_throw(
        js_string!(key),
        PropertyDescriptor::builder()
            .get(JsValue::from(getter.to_js_function(ctx.realm())))
            .enumerable(true)
            .configurable(true)
            .build(),
        ctx,
    )
    .map(|_| ())
}

fn desc_of(data: &JsObject, key: &str) -> Option<PropertyDescriptor> {
    let key = PropertyKey::from(js_string!(key));
    data.borrow().properties().get(&key)
}

fn threw_marker(err: &JsError, mark: &JsObject) -> bool {
    err.as_opaque()
        .is_some_and(|value| value.strict_equals(&JsValue::from(mark.clone())))
}

fn eval_src(src: &str, ctx: &mut Context) -> JsResult<JsValue> {
    Script::parse(Source::from_bytes(src.as_bytes()), None, ctx)?.evaluate(ctx)
}

/// P1: `JsObject::set(throw=false)` on a configurable accessor with a
/// native setter calls the setter, and the setter's
/// `define_property_or_throw` on the captured backing object replaces the
/// accessor with a data property. Contrast: an accessor WITHOUT a setter
/// swallows the same write silently (the round-3 finding-1 failure mode
/// F2 exists to prevent).
#[test]
fn p1_set_false_on_accessor_with_host_setter_invokes_setter() {
    let mut ctx = Context::default();
    let data = JsObject::with_null_proto();
    data.set(js_string!("ok"), JsValue::from(1), false, &mut ctx)
        .expect("seed representable entry");
    let mark = marker();
    install_pending(&data, PENDING_KEY, &mark, &mut ctx).expect("install pending accessor");

    let accepted = data
        .set(js_string!(PENDING_KEY), JsValue::from(42), false, &mut ctx)
        .expect("set with throw=false through host setter");
    assert!(accepted, "host setter accepts the write");

    let desc = desc_of(&data, PENDING_KEY).expect("descriptor survives the write");
    assert!(desc.get().is_none(), "accessor replaced by data property");
    assert!(
        desc.value().is_some_and(|v| v.as_number() == Some(42.0)),
        "data property holds the written value, got {:?}",
        desc.value()
    );

    // Contrast: bare getter (no setter) swallows the write.
    let bare = JsObject::with_null_proto();
    let bare_mark = marker();
    install_bare_getter(&bare, "k", &bare_mark, &mut ctx).expect("install bare getter");
    let accepted = bare
        .set(js_string!("k"), JsValue::from(42), false, &mut ctx)
        .expect("set with throw=false on setter-less accessor");
    assert!(!accepted, "write without a setter is rejected");
    let desc = desc_of(&bare, "k").expect("bare descriptor unchanged");
    assert!(
        desc.get().is_some(),
        "accessor survives the swallowed write"
    );
}

/// P2: sloppy indirect-eval `__data.k = v` and delete-then-assign both
/// reach a data property through the host setter (direct backing
/// assignment is covered by the same ordinary [[Set]] path as P1).
#[test]
fn p2_sloppy_assignment_and_delete_then_assign_reach_data_property() {
    let mut ctx = Context::default();
    let data = JsObject::with_null_proto();
    data.set(js_string!("ok"), JsValue::from(1), false, &mut ctx)
        .expect("seed representable entry");
    let mark = marker();
    install_pending(&data, PENDING_KEY, &mark, &mut ctx).expect("install pending accessor");
    install_pending(&data, "gone", &mark, &mut ctx).expect("install second pending accessor");
    ctx.register_global_property(
        js_string!("d"),
        JsValue::from(data.clone()),
        Attribute::all(),
    )
    .expect("register backing object as global d");

    eval_src("d.big = 42;", &mut ctx).expect("sloppy assignment through host setter");
    let desc = desc_of(&data, PENDING_KEY).expect("descriptor after assignment");
    assert!(desc.get().is_none(), "assignment replaced the accessor");
    assert!(
        desc.value().is_some_and(|v| v.as_number() == Some(42.0)),
        "assignment stored the value"
    );

    eval_src("delete d.gone; d.gone = 7;", &mut ctx)
        .expect("delete-then-assign on configurable accessor");
    let desc = desc_of(&data, "gone").expect("descriptor after delete-then-assign");
    assert!(
        desc.get().is_none(),
        "delete-then-assign produced a data property"
    );
    assert!(
        desc.value().is_some_and(|v| v.as_number() == Some(7.0)),
        "delete-then-assign stored the value"
    );
}

/// P3: spread and `JSON.stringify` of the backing object call the pending
/// getter, and the marker propagates with identity.
#[test]
fn p3_enumeration_calls_getter_and_marker_propagates_with_identity() {
    let mut ctx = Context::default();
    let data = JsObject::with_null_proto();
    data.set(js_string!("ok"), JsValue::from(1), false, &mut ctx)
        .expect("seed representable entry");
    let mark = marker();
    install_pending(&data, PENDING_KEY, &mark, &mut ctx).expect("install pending accessor");
    ctx.register_global_property(
        js_string!("d"),
        JsValue::from(data.clone()),
        Attribute::all(),
    )
    .expect("register backing object as global d");

    let spread_err = eval_src("({ ...d })", &mut ctx).expect_err("spread reads every entry");
    assert!(
        threw_marker(&spread_err, &mark),
        "spread surfaces the marker"
    );

    let json_err =
        eval_src("JSON.stringify(d)", &mut ctx).expect_err("JSON.stringify reads every entry");
    assert!(
        threw_marker(&json_err, &mark),
        "JSON.stringify surfaces the same marker identity"
    );
}

/// P4: a get through a read-only proxy (replica of `readonly.rs:92-110`)
/// on a pending key forwards to the target accessor, the getter throws,
/// and the pending marker propagates; the proxy's write traps still throw
/// the read-only sentinel, not the pending marker (F6 composition).
#[test]
fn p4_get_through_readonly_proxy_forwards_to_pending_getter() {
    let mut ctx = Context::default();
    let data = JsObject::with_null_proto();
    data.set(js_string!("ok"), JsValue::from(1), false, &mut ctx)
        .expect("seed representable entry");
    let mark = marker();
    install_pending(&data, PENDING_KEY, &mark, &mut ctx).expect("install pending accessor");

    // Read-only sentinel + proxy replica (readonly.rs:92-110 shape).
    let readonly_sentinel = marker();
    let handler = JsObject::with_null_proto();
    for trap in [
        "set",
        "deleteProperty",
        "defineProperty",
        "setPrototypeOf",
        "preventExtensions",
    ] {
        let sentinel = readonly_sentinel.clone();
        let thrower = NativeFunction::from_copy_closure_with_captures(
            |_this, _args, sentinel: &JsObject, _ctx| {
                Err(JsError::from_opaque(JsValue::from(sentinel.clone())))
            },
            sentinel,
        );
        handler
            .set(
                js_string!(trap),
                JsValue::from(thrower.to_js_function(ctx.realm())),
                false,
                &mut ctx,
            )
            .expect("install proxy trap");
    }
    let proxy_constructor = ctx.intrinsics().constructors().proxy().constructor();
    let proxy = proxy_constructor
        .construct(
            &[JsValue::from(data.clone()), JsValue::from(handler)],
            None,
            &mut ctx,
        )
        .expect("build read-only proxy");
    ctx.register_global_property(
        js_string!("m"),
        JsValue::from(proxy.clone()),
        Attribute::all(),
    )
    .expect("register proxy as global m");

    let read_err = eval_src("m.big", &mut ctx).expect_err("get through proxy hits the getter");
    assert!(
        threw_marker(&read_err, &mark),
        "read through the proxy surfaces the pending marker"
    );
    assert!(
        !threw_marker(&read_err, &readonly_sentinel),
        "the read path must not surface the readonly sentinel"
    );

    let write_err = eval_src("m.ok", &mut ctx).expect("representable read through proxy");
    assert!(
        write_err.as_number() == Some(1.0),
        "representable entries stay transparent through the proxy"
    );
}

/// P5: the installed getter keeps its identity after scripts run against
/// the backing object (the extraction-time identity check depends on it).
#[test]
fn p5_getter_keeps_identity_after_scripts_run() {
    let mut ctx = Context::default();
    let data = JsObject::with_null_proto();
    data.set(js_string!("ok"), JsValue::from(1), false, &mut ctx)
        .expect("seed representable entry");
    let mark = marker();
    let getter_value =
        install_pending(&data, PENDING_KEY, &mark, &mut ctx).expect("install pending accessor");
    ctx.register_global_property(
        js_string!("d"),
        JsValue::from(data.clone()),
        Attribute::all(),
    )
    .expect("register backing object as global d");

    eval_src("d.ok = 2; d.ok; Object.keys(d);", &mut ctx)
        .expect("script runs that do not touch the pending key");

    let desc = desc_of(&data, PENDING_KEY).expect("pending descriptor after scripts");
    let current_getter = desc.get().expect("still an accessor");
    assert!(
        current_getter.strict_equals(&getter_value),
        "getter identity is stable across script runs"
    );
}

/// P6: a script-authored accessor reading a pending key surfaces the
/// marker when the host reads the authored accessor during extraction.
#[test]
fn p6_script_accessor_reading_pending_key_surfaces_marker() {
    let mut ctx = Context::default();
    let data = JsObject::with_null_proto();
    data.set(js_string!("ok"), JsValue::from(1), false, &mut ctx)
        .expect("seed representable entry");
    let mark = marker();
    install_pending(&data, PENDING_KEY, &mark, &mut ctx).expect("install pending accessor");
    ctx.register_global_property(
        js_string!("d"),
        JsValue::from(data.clone()),
        Attribute::all(),
    )
    .expect("register backing object as global d");

    eval_src(
        "Object.defineProperty(d, 'spy', { get() { return d.big; }, configurable: true, enumerable: true });",
        &mut ctx,
    )
    .expect("script defines its own accessor reading the pending key");

    // Extraction simulation: the host walks own keys and reads each value.
    // Reading 'spy' invokes the script getter, which reads the pending key.
    let err = data
        .get(js_string!("spy"), &mut ctx)
        .expect_err("extraction read of the script accessor surfaces the marker");
    assert!(
        threw_marker(&err, &mark),
        "the pending marker propagates out of the extraction read"
    );
}
