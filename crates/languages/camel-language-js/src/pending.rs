//! Pending-state registry for lazy header/property value conversion.
//!
//! Large values cannot be materialized as a Boa number without precision
//! loss; they are installed as pending accessors on the backing `__data`
//! object. Reading a pending key throws a private [`RefusalMark`] (never
//! materializes); writing replaces the accessor with a data property. The
//! registry records each pending key's raw JSON and installed getter so the
//! post-run classification can tell untouched, written, removed, and foreign
//! descriptors apart by getter identity.

use boa_engine::Context;
use boa_engine::JsError;
use boa_engine::JsObject;
use boa_engine::JsResult;
use boa_engine::JsString;
use boa_engine::JsValue;
use boa_engine::js_string;
use boa_engine::native_function::NativeFunction;
use boa_engine::property::PropertyDescriptor;
use boa_engine::property::PropertyKey;
use serde_json::Value;

use crate::error::JsLanguageError;
use crate::error::PENDING_REFUSAL_MESSAGE;
use crate::readonly::ReadOnlySentinel;
use crate::readonly::throwing_mutator;

/// A per-evaluation private marker thrown by every pending accessor getter.
pub(crate) struct RefusalMark(JsObject);

impl RefusalMark {
    /// Create a fresh marker object on the active realm.
    pub(crate) fn new() -> Self {
        Self(JsObject::with_null_proto())
    }

    /// True when `err` is exactly this marker (identity, not message).
    pub(crate) fn matches(&self, err: &JsError) -> bool {
        err.as_opaque()
            .is_some_and(|value| value.strict_equals(&JsValue::from(self.0.clone())))
    }
}

/// One registered pending key.
pub(crate) struct PendingEntry {
    key: String,
    getter_fn: JsObject,
    raw: Value,
}

/// Disposition of a property key against the pending registry and the live
/// backing `__data` descriptor.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PendingDisposition {
    /// Still the pending accessor installed by [`PendingMap::install`].
    Untouched,
    /// Rewritten as a data property by the script.
    Written,
    /// Deleted by the script; the raw value is to be skipped.
    Removed,
    /// An accessor that is not the registered pending getter.
    Foreign,
}

/// Pending keys installed on the backing `__data` objects of one evaluation.
#[derive(Default)]
pub(crate) struct PendingMap {
    entries: Vec<PendingEntry>,
}

impl PendingMap {
    /// Install the F2 pending accessor on `data[key]`, register it, and return
    /// the getter function value.
    ///
    /// The getter always throws `mark`; the setter redefines `data[key]` as a
    /// data property on the captured backing object (or keeps the read-only
    /// refusal when `readonly` is `Some`).
    pub(crate) fn install(
        &mut self,
        data: &JsObject,
        key: &str,
        raw: Value,
        mark: &RefusalMark,
        readonly: Option<&ReadOnlySentinel>,
        ctx: &mut Context,
    ) -> JsResult<JsValue> {
        let marker = mark.0.clone();
        let getter_fn = NativeFunction::from_copy_closure_with_captures(
            |_this, _args, marker: &JsObject, _ctx| {
                Err(JsError::from_opaque(JsValue::from(marker.clone())))
            },
            marker,
        );
        let getter_obj: JsObject = getter_fn.to_js_function(ctx.realm()).into();
        let getter_js = JsValue::from(getter_obj.clone());

        let setter_js = match readonly {
            Some(sentinel) => throwing_mutator(sentinel, ctx),
            None => {
                let key_js = js_string!(key);
                let setter_fn = NativeFunction::from_copy_closure_with_captures(
                    |_this, args, captures: &(JsObject, JsString), ctx| {
                        let (data_obj, key) = captures;
                        let val = args.first().cloned().unwrap_or(JsValue::undefined());
                        data_obj.define_property_or_throw(
                            key.clone(),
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
                    (data.clone(), key_js),
                );
                JsValue::from(setter_fn.to_js_function(ctx.realm()))
            }
        };

        data.define_property_or_throw(
            js_string!(key),
            PropertyDescriptor::builder()
                .get(getter_js.clone())
                .set(setter_js)
                .enumerable(true)
                .configurable(true)
                .build(),
            ctx,
        )?;

        self.entries.push(PendingEntry {
            key: key.to_string(),
            getter_fn: getter_obj,
            raw,
        });
        Ok(getter_js)
    }

    /// Classify `data[key]` against this registry and the live descriptor.
    pub(crate) fn classify(&self, data: &JsObject, key: &PropertyKey) -> PendingDisposition {
        let Some((key_str, resolved_key)) = resolve_key(key) else {
            return PendingDisposition::Foreign;
        };
        let descriptor = data.borrow().properties().get(&resolved_key);
        match descriptor {
            None => PendingDisposition::Removed,
            Some(desc) if desc.is_accessor_descriptor() => {
                let ours = self
                    .entries
                    .iter()
                    .find(|entry| entry.key == key_str)
                    .and_then(|entry| {
                        desc.get().map(|getter| {
                            (
                                entry,
                                getter.strict_equals(&JsValue::from(entry.getter_fn.clone())),
                            )
                        })
                    })
                    .is_some_and(|(_, matches)| matches);
                if ours {
                    PendingDisposition::Untouched
                } else {
                    PendingDisposition::Foreign
                }
            }
            Some(desc) if desc.is_data_descriptor() => PendingDisposition::Written,
            Some(_) => PendingDisposition::Foreign,
        }
    }

    /// Owned clone of the raw JSON for `key`, if registered.
    pub(crate) fn raw_for(&self, key: &PropertyKey) -> Option<Value> {
        let (key_str, _) = resolve_key(key)?;
        self.entries
            .iter()
            .find(|entry| entry.key == key_str)
            .map(|entry| entry.raw.clone())
    }

    /// True when no pending entry has been registered.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Per-install-attempt pending state: the private refusal marker and one
/// registry per map.
///
/// One value is created per install attempt; the winning attempt's state is
/// carried out of the worker recycle loop so getter identities always belong
/// to the live bindings.
pub(crate) struct AttemptPending {
    pub(crate) mark: RefusalMark,
    pub(crate) headers: PendingMap,
    pub(crate) properties: PendingMap,
}

impl Default for AttemptPending {
    fn default() -> Self {
        Self {
            mark: RefusalMark::new(),
            headers: PendingMap::default(),
            properties: PendingMap::default(),
        }
    }
}

/// Map a `PropertyKey` to its registry string and the normalized key used to
/// inspect the backing object's own properties.
///
/// Boa emits `PropertyKey::Index` for `"0"`-style keys; the registry is
/// string-keyed, so an index is rendered in decimal form.
fn resolve_key(key: &PropertyKey) -> Option<(String, PropertyKey)> {
    match key {
        PropertyKey::Index(index) => {
            let key_str = index.get().to_string();
            let resolved = PropertyKey::from(js_string!(key_str.as_str()));
            Some((key_str, resolved))
        }
        PropertyKey::String(string) => {
            let key_str = string.to_std_string_escaped();
            let resolved = PropertyKey::from(string.clone());
            Some((key_str, resolved))
        }
        PropertyKey::Symbol(_) => None,
    }
}

/// Classify an uncaught JS error as a pending-value refusal by marker identity.
pub(crate) fn classify_refusal(err: &JsError, mark: &RefusalMark) -> Option<JsLanguageError> {
    if mark.matches(err) {
        Some(JsLanguageError::TypeConversion {
            message: PENDING_REFUSAL_MESSAGE.to_string(),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use boa_engine::Source;

    use super::*;
    use serde_json::json;

    #[test]
    fn pending_accessor_getter_always_throws_marker() {
        let mut ctx = Context::default();
        let data = JsObject::with_null_proto();
        let mark = RefusalMark::new();
        let mut pending = PendingMap::default();
        pending
            .install(
                &data,
                "big",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();

        let first = data.get(js_string!("big"), &mut ctx).unwrap_err();
        assert!(
            mark.matches(&first),
            "first read must throw the refusal mark"
        );
        let second = data.get(js_string!("big"), &mut ctx).unwrap_err();
        assert!(
            mark.matches(&second),
            "repeat read must throw the refusal mark"
        );
        assert!(
            first
                .as_opaque()
                .is_some_and(|a| { second.as_opaque().is_some_and(|b| a.strict_equals(b)) }),
            "repeated reads throw the same marker identity"
        );
    }

    #[test]
    fn pending_setter_replaces_accessor_with_data_property() {
        let mut ctx = Context::default();
        let data = JsObject::with_null_proto();
        let mark = RefusalMark::new();
        let mut pending = PendingMap::default();
        pending
            .install(
                &data,
                "big",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();

        let wrote = data
            .set(js_string!("big"), JsValue::from(1), false, &mut ctx)
            .unwrap();
        assert!(wrote, "setter must accept the write");

        let descriptor = data
            .borrow()
            .properties()
            .get(&PropertyKey::from(js_string!("big")))
            .expect("written key keeps an own descriptor");
        assert!(
            descriptor.is_data_descriptor(),
            "setter must redefine the accessor as a data property"
        );
        assert!(
            descriptor.get().is_none(),
            "redefined descriptor has no getter"
        );
        assert_eq!(
            descriptor.value().and_then(|v| v.as_i32()),
            Some(1),
            "redefined data property holds the written value"
        );
    }

    #[test]
    fn pending_readonly_setter_throws_readonly_sentinel() {
        let mut ctx = Context::default();
        let data = JsObject::with_null_proto();
        let mark = RefusalMark::new();
        let sentinel = ReadOnlySentinel::new();
        let mut pending = PendingMap::default();
        pending
            .install(
                &data,
                "big",
                json!(9_007_199_254_740_993i64),
                &mark,
                Some(&sentinel),
                &mut ctx,
            )
            .unwrap();

        let err = data
            .set(js_string!("big"), JsValue::from(1), false, &mut ctx)
            .expect_err("read-only pending write must throw");
        assert!(
            sentinel.matches(&err),
            "read-only pending writes throw the read-only sentinel"
        );
        assert!(
            !mark.matches(&err),
            "read-only pending writes must not throw the refusal mark"
        );
    }

    #[test]
    fn classify_dispositions() {
        let mut ctx = Context::default();
        let data = JsObject::with_null_proto();
        let mark = RefusalMark::new();
        let mut pending = PendingMap::default();
        pending
            .install(
                &data,
                "untouched",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();
        pending
            .install(
                &data,
                "written",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();
        pending
            .install(
                &data,
                "removed",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();

        assert!(
            data.set(js_string!("written"), JsValue::from(1), false, &mut ctx)
                .unwrap()
        );
        assert!(
            data.delete_property_or_throw(js_string!("removed"), &mut ctx)
                .unwrap()
        );

        let script_getter = ctx
            .eval(Source::from_bytes("(function () { return 7; })"))
            .unwrap();
        data.define_property_or_throw(
            js_string!("foreign"),
            PropertyDescriptor::builder()
                .get(script_getter)
                .enumerable(true)
                .configurable(true)
                .build(),
            &mut ctx,
        )
        .unwrap();

        assert_eq!(
            pending.classify(&data, &PropertyKey::from(js_string!("untouched"))),
            PendingDisposition::Untouched,
            "an unmodified pending accessor stays untouched"
        );
        assert_eq!(
            pending.classify(&data, &PropertyKey::from(js_string!("written"))),
            PendingDisposition::Written,
            "a data property marks the key written"
        );
        assert_eq!(
            pending.classify(&data, &PropertyKey::from(js_string!("removed"))),
            PendingDisposition::Removed,
            "a deleted key is removed"
        );
        assert_eq!(
            pending.classify(&data, &PropertyKey::from(js_string!("foreign"))),
            PendingDisposition::Foreign,
            "a non-registered accessor is foreign"
        );
    }

    #[test]
    fn classify_resolves_index_keys() {
        let mut ctx = Context::default();
        let data = JsObject::with_null_proto();
        let mark = RefusalMark::new();
        let mut pending = PendingMap::default();
        pending
            .install(
                &data,
                "0",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();

        assert_eq!(
            pending.classify(&data, &PropertyKey::from(0u32)),
            PendingDisposition::Untouched,
            "an index key resolves to the same pending registry entry"
        );
        assert!(
            data.set(js_string!("0"), JsValue::from(1), false, &mut ctx)
                .unwrap()
        );
        assert_eq!(
            pending.classify(&data, &PropertyKey::from(0u32)),
            PendingDisposition::Written,
            "a data write through the index marks the key written"
        );
    }

    #[test]
    fn foreign_disposition_after_define_property_over_registered_key() {
        let mut ctx = Context::default();
        let data = JsObject::with_null_proto();
        let mark = RefusalMark::new();
        let mut pending = PendingMap::default();
        pending
            .install(
                &data,
                "untouched",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();

        data.define_property_or_throw(
            js_string!("untouched"),
            PropertyDescriptor::builder()
                .value(JsValue::from(5))
                .writable(true)
                .enumerable(true)
                .configurable(true)
                .build(),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(
            pending.classify(&data, &PropertyKey::from(js_string!("untouched"))),
            PendingDisposition::Written,
            "a data property defined over a registered key is Written"
        );

        let data = JsObject::with_null_proto();
        let mut pending = PendingMap::default();
        pending
            .install(
                &data,
                "untouched",
                json!(9_007_199_254_740_993i64),
                &mark,
                None,
                &mut ctx,
            )
            .unwrap();
        let script_getter = ctx
            .eval(Source::from_bytes("(function () { return 7; })"))
            .unwrap();
        data.define_property_or_throw(
            js_string!("untouched"),
            PropertyDescriptor::builder()
                .get(script_getter)
                .enumerable(true)
                .configurable(true)
                .build(),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(
            pending.classify(&data, &PropertyKey::from(js_string!("untouched"))),
            PendingDisposition::Foreign,
            "a script getter defined over a registered key is Foreign"
        );
    }

    #[test]
    fn refusal_message_is_operand_free() {
        let without_range = PENDING_REFUSAL_MESSAGE.replace("2^53-1", "");
        assert!(
            !without_range.chars().any(|c| c.is_ascii_digit()),
            "refusal message must not embed an operand: {PENDING_REFUSAL_MESSAGE}"
        );
    }
}
