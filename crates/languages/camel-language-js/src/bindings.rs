//! Registers the `camel` global object and `console` into a Boa `Context`.

use std::collections::HashMap;

use boa_engine::{
    Context, JsError, JsResult, JsValue, js_string,
    native_function::NativeFunction,
    object::{JsObject, builtins::JsArray},
    property::{PropertyDescriptor, PropertyKey},
};
use serde_json::Value;

use crate::{
    engine::JsExchange,
    error::JsLanguageError,
    readonly::{ReadOnlySentinel, deep_readonly_wrap, readonly_proxy, throwing_mutator},
    value::{ArrayDetector, js_to_value_with_detector, value_to_js},
};

/// A per-evaluation private marker thrown by the `camel.body` getter when the
/// inbound body is a stream.
///
/// It mirrors [`ReadOnlySentinel`]: an opaque null-prototype object the script
/// cannot forge, matched by identity so no rendered message participates.
pub(crate) struct StreamSentinel(pub JsObject);

impl StreamSentinel {
    /// Create a fresh sentinel object on the active realm.
    pub(crate) fn new() -> Self {
        Self(JsObject::with_null_proto())
    }

    /// True when `err` is exactly this sentinel (identity, not message).
    pub(crate) fn matches(&self, err: &JsError) -> bool {
        err.as_opaque()
            .is_some_and(|value| value.strict_equals(&JsValue::from(self.0.clone())))
    }
}

/// Result of installing the `camel` global.
pub(crate) struct CamelGlobal {
    pub camel: JsObject,
    /// Present only for a stream body: the sentinel the getter throws.
    pub stream_sentinel: Option<JsObject>,
    /// Present only for a stream body: the installed getter function, used to
    /// recognize an unread stream from the property descriptor.
    pub stream_getter: Option<JsValue>,
}

/// Map a Boa error from host-object construction into the typed language error.
fn host_error(e: boa_engine::JsError) -> JsLanguageError {
    JsLanguageError::Execution {
        message: e.to_string(),
    }
}

/// Render the first call argument as a string (missing becomes `"undefined"`).
fn key_arg(args: &[JsValue], ctx: &mut Context) -> JsResult<String> {
    Ok(args
        .first()
        .unwrap_or(&JsValue::undefined())
        .to_string(ctx)?
        .to_std_string_escaped())
}

/// Resolve the `__data` backing object of a map object, through a read-only
/// proxy when present. `label` names the map in the typed error.
fn map_data(map_obj: &JsObject, label: &str, ctx: &mut Context) -> JsResult<JsObject> {
    let data = map_obj.get(js_string!("__data"), ctx)?;
    Ok(data.as_object().ok_or_else(|| {
        boa_engine::JsNativeError::typ().with_message(format!("{label}.__data missing"))
    })?)
}

macro_rules! make_console_fn {
    ($level:ident, $ctx:expr) => {{
        let f = NativeFunction::from_copy_closure(move |_this, args, ctx| {
            let msg = args
                .iter()
                .map(|a| {
                    a.to_string(ctx)
                        .map(|s| s.to_std_string_escaped())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" ");
            tracing::$level!(target: "camel_language_js::console", "{}", msg);
            Ok(JsValue::undefined())
        });
        f.to_js_function($ctx.realm())
    }};
}

/// Replaces the default `console` with a tracing-backed version and
/// returns the installed console object.
///
/// NOTE: `Context::default()` already registers a built-in `console`,
/// so we overwrite via `global_object().set()` instead of `register_global_property`.
///
/// The global set uses `throw = true`: a rejected set (for example a
/// spoofed non-writable `console` binding) surfaces as an error instead of
/// a silently ignored `Ok(false)` — callers treat it as realm poison and
/// recycle.
pub fn register_console(ctx: &mut Context) -> boa_engine::JsResult<JsObject> {
    let console = JsObject::with_null_proto();

    let log_js = make_console_fn!(info, ctx);
    let _ = console.set(js_string!("log"), JsValue::from(log_js), false, ctx);

    // Also wire warn/error/debug to tracing levels.
    let warn_js = make_console_fn!(warn, ctx);
    let _ = console.set(js_string!("warn"), JsValue::from(warn_js), false, ctx);

    let error_js = make_console_fn!(error, ctx);
    let _ = console.set(js_string!("error"), JsValue::from(error_js), false, ctx);

    let debug_js = make_console_fn!(debug, ctx);
    let _ = console.set(js_string!("debug"), JsValue::from(debug_js), false, ctx);

    ctx.global_object().set(
        js_string!("console"),
        JsValue::from(console.clone()),
        true,
        ctx,
    )?;
    Ok(console)
}

/// Build the `camel` global object with `headers`, `properties`, and `body`.
///
/// When `read_only` is `Some`, every snapshot object is wrapped in a throwing
/// `Proxy`, the mutator functions (`set_property`, `set_header`) throw the
/// sentinel, and the returned object is itself wrapped — see
/// [`crate::readonly`]. The writable path (`read_only == None`) is unchanged.
pub fn build_camel_global(
    exchange: &JsExchange,
    read_only: Option<&ReadOnlySentinel>,
    ctx: &mut Context,
) -> Result<CamelGlobal, JsLanguageError> {
    let camel = JsObject::with_null_proto();

    let headers = build_map_object(&exchange.headers, read_only, ctx)?;
    let headers_reader = headers.clone();
    camel
        .set(js_string!("headers"), JsValue::from(headers), false, ctx)
        .map_err(host_error)?;

    let properties = build_map_object(&exchange.properties, read_only, ctx)?;
    camel
        .set(
            js_string!("properties"),
            JsValue::from(properties.clone()),
            false,
            ctx,
        )
        .map_err(host_error)?;

    // `property(name)` is a read-only accessor: it reads the (already
    // read-only-wrapped) backing data and returns the wrapped value. In
    // read-only mode the map it captures is a proxy, so `__data` resolves to
    // the proxied backing object.
    let properties_get = properties.clone();
    let property_fn = NativeFunction::from_copy_closure_with_captures(
        move |_this, args, props, ctx| {
            let key = key_arg(args, ctx)?;
            let data_obj = map_data(props, "properties", ctx)?;
            data_obj.get(js_string!(key.as_str()), ctx)
        },
        properties_get,
    );
    let property_js = property_fn.to_js_function(ctx.realm());
    camel
        .set(
            js_string!("property"),
            JsValue::from(property_js),
            false,
            ctx,
        )
        .map_err(host_error)?;

    // `header(name)` mirrors `property(name)` against `camel.headers`. In
    // read-only mode the captured map is a proxy, so `__data` resolves through
    // the proxy to the read-only-wrapped backing object.
    let headers_get = headers_reader.clone();
    let header_fn = NativeFunction::from_copy_closure_with_captures(
        move |_this, args, headers, ctx| {
            let key = key_arg(args, ctx)?;
            let data_obj = map_data(headers, "headers", ctx)?;
            data_obj.get(js_string!(key.as_str()), ctx)
        },
        headers_get,
    );
    let header_js = header_fn.to_js_function(ctx.realm());
    camel
        .set(js_string!("header"), JsValue::from(header_js), false, ctx)
        .map_err(host_error)?;

    // `has_header(name)` / `has_property(name)` are presence readers, not
    // mutators, so they are installed in both modes. They distinguish an
    // absent key from a key whose value is `null`/`undefined`.
    let headers_has = headers_reader.clone();
    let has_header_fn = NativeFunction::from_copy_closure_with_captures(
        move |_this, args, headers, ctx| {
            let key = key_arg(args, ctx)?;
            let data_obj = map_data(headers, "headers", ctx)?;
            let has = data_obj.has_own_property(js_string!(key.as_str()), ctx)?;
            Ok(JsValue::from(has))
        },
        headers_has,
    );
    let has_header_js = has_header_fn.to_js_function(ctx.realm());
    camel
        .set(
            js_string!("has_header"),
            JsValue::from(has_header_js),
            false,
            ctx,
        )
        .map_err(host_error)?;

    let properties_has = properties.clone();
    let has_property_fn = NativeFunction::from_copy_closure_with_captures(
        move |_this, args, props, ctx| {
            let key = key_arg(args, ctx)?;
            let data_obj = map_data(props, "properties", ctx)?;
            let has = data_obj.has_own_property(js_string!(key.as_str()), ctx)?;
            Ok(JsValue::from(has))
        },
        properties_has,
    );
    let has_property_js = has_property_fn.to_js_function(ctx.realm());
    camel
        .set(
            js_string!("has_property"),
            JsValue::from(has_property_js),
            false,
            ctx,
        )
        .map_err(host_error)?;

    // `set_property(name, value)`: a throwing mutator in read-only mode, the
    // real writer otherwise.
    let set_property_js = match read_only {
        Some(sentinel) => throwing_mutator(sentinel, ctx),
        None => {
            let properties_set = properties.clone();
            let set_property_fn = NativeFunction::from_copy_closure_with_captures(
                move |_this, args, props, ctx| {
                    let key = key_arg(args, ctx)?;
                    let val = args.get(1).cloned().unwrap_or(JsValue::undefined());
                    let data_obj = map_data(props, "properties", ctx)?;
                    data_obj.set(js_string!(key.as_str()), val, false, ctx)?;
                    Ok(JsValue::undefined())
                },
                properties_set,
            );
            JsValue::from(set_property_fn.to_js_function(ctx.realm()))
        }
    };
    camel
        .set(js_string!("set_property"), set_property_js, false, ctx)
        .map_err(host_error)?;

    // `set_header(name, value)`: a throwing mutator in read-only mode, the
    // real writer against the live headers map otherwise.
    let set_header_js = match read_only {
        Some(sentinel) => throwing_mutator(sentinel, ctx),
        None => {
            let headers_set = headers_reader.clone();
            let set_header_fn = NativeFunction::from_copy_closure_with_captures(
                move |_this, args, headers, ctx| {
                    let key = key_arg(args, ctx)?;
                    let val = args.get(1).cloned().unwrap_or(JsValue::undefined());
                    let data_obj = map_data(headers, "headers", ctx)?;
                    data_obj.set(js_string!(key.as_str()), val, false, ctx)?;
                    Ok(JsValue::undefined())
                },
                headers_set,
            );
            JsValue::from(set_header_fn.to_js_function(ctx.realm()))
        }
    };
    camel
        .set(js_string!("set_header"), set_header_js, false, ctx)
        .map_err(host_error)?;

    // A stream body is exposed as an accessor, never a data property. Reading
    // it throws the private sentinel; assigning replaces the accessor with a
    // data property on the `camel` object itself. A header-only script never
    // touches the accessor, so the inbound `Body::Stream` survives.
    let (stream_sentinel, stream_getter) = if exchange.body_is_stream {
        let sentinel = StreamSentinel::new();
        let sentinel_obj = sentinel.0.clone();
        let getter_fn = NativeFunction::from_copy_closure_with_captures(
            |_this, _args, sentinel: &JsObject, _ctx| {
                Err(JsError::from_opaque(JsValue::from(sentinel.clone())))
            },
            sentinel_obj.clone(),
        );
        let getter_js = JsValue::from(getter_fn.to_js_function(ctx.realm()));
        let setter_js = match read_only {
            Some(readonly) => throwing_mutator(readonly, ctx),
            None => {
                let setter_fn = NativeFunction::from_copy_closure(|this, args, ctx| {
                    let val = args.first().cloned().unwrap_or(JsValue::undefined());
                    let obj = this.as_object().ok_or_else(|| {
                        boa_engine::JsNativeError::typ().with_message("camel.body setter receiver")
                    })?;
                    obj.define_property_or_throw(
                        js_string!("body"),
                        PropertyDescriptor::builder()
                            .value(val)
                            .writable(true)
                            .enumerable(true)
                            .configurable(true)
                            .build(),
                        ctx,
                    )?;
                    Ok(JsValue::undefined())
                });
                JsValue::from(setter_fn.to_js_function(ctx.realm()))
            }
        };
        camel
            .define_property_or_throw(
                js_string!("body"),
                PropertyDescriptor::builder()
                    .get(getter_js.clone())
                    .set(setter_js)
                    .enumerable(true)
                    .configurable(true)
                    .build(),
                ctx,
            )
            .map_err(host_error)?;
        (Some(sentinel_obj), Some(getter_js))
    } else {
        let body_val = value_to_js(&exchange.body, ctx)?;
        let body_val = match read_only {
            Some(sentinel) => deep_readonly_wrap(body_val, sentinel, ctx).map_err(host_error)?,
            None => body_val,
        };
        camel
            .set(js_string!("body"), body_val, false, ctx)
            .map_err(host_error)?;
        (None, None)
    };

    let camel = match read_only {
        Some(sentinel) => readonly_proxy(camel, sentinel, ctx).map_err(host_error)?,
        None => camel,
    };
    Ok(CamelGlobal {
        camel,
        stream_sentinel,
        stream_getter,
    })
}

/// Build a map-like JS object with get/set/has/remove/keys methods backed by a `__data` object.
///
/// In read-only mode the backing values and the `__data` object are wrapped in
/// throwing proxies and `set`/`remove` are throwing host functions (so an
/// alias captured before the call still refuses).
fn build_map_object(
    map: &HashMap<String, Value>,
    read_only: Option<&ReadOnlySentinel>,
    ctx: &mut Context,
) -> Result<JsObject, JsLanguageError> {
    // Build the backing __data object.
    let data = JsObject::with_null_proto();
    for (k, v) in map {
        let js_val = value_to_js(v, ctx)?;
        let js_val = match read_only {
            Some(sentinel) => deep_readonly_wrap(js_val, sentinel, ctx).map_err(host_error)?,
            None => js_val,
        };
        data.set(js_string!(k.as_str()), js_val, false, ctx)
            .map_err(host_error)?;
    }

    let map_obj = JsObject::with_null_proto();
    let data_value = match read_only {
        Some(sentinel) => {
            JsValue::from(readonly_proxy(data.clone(), sentinel, ctx).map_err(host_error)?)
        }
        None => JsValue::from(data.clone()),
    };
    map_obj
        .set(js_string!("__data"), data_value, false, ctx)
        .map_err(host_error)?;

    // get(key) -> value. The captured backing object already stores
    // read-only-wrapped values in read-only mode.
    let data_get = data.clone();
    let get_fn = NativeFunction::from_copy_closure_with_captures(
        move |_this, args, data_obj, ctx| {
            let key = args
                .first()
                .unwrap_or(&JsValue::undefined())
                .to_string(ctx)?
                .to_std_string_escaped();
            data_obj.get(js_string!(key.as_str()), ctx)
        },
        data_get,
    );
    let get_js = get_fn.to_js_function(ctx.realm());
    map_obj
        .set(js_string!("get"), JsValue::from(get_js), false, ctx)
        .map_err(host_error)?;

    // set(key, value): throwing mutator in read-only mode, real writer otherwise.
    let set_js = match read_only {
        Some(sentinel) => throwing_mutator(sentinel, ctx),
        None => {
            let data_set = data.clone();
            let set_fn = NativeFunction::from_copy_closure_with_captures(
                move |_this, args, data_obj, ctx| {
                    let key = args
                        .first()
                        .unwrap_or(&JsValue::undefined())
                        .to_string(ctx)?
                        .to_std_string_escaped();
                    let val = args.get(1).cloned().unwrap_or(JsValue::undefined());
                    data_obj.set(js_string!(key.as_str()), val, false, ctx)?;
                    Ok(JsValue::undefined())
                },
                data_set,
            );
            JsValue::from(set_fn.to_js_function(ctx.realm()))
        }
    };
    map_obj
        .set(js_string!("set"), set_js, false, ctx)
        .map_err(host_error)?;

    // has(key) -> bool.
    let data_has = data.clone();
    let has_fn = NativeFunction::from_copy_closure_with_captures(
        move |_this, args, data_obj, ctx| {
            let key = args
                .first()
                .unwrap_or(&JsValue::undefined())
                .to_string(ctx)?
                .to_std_string_escaped();
            let has = data_obj.has_own_property(js_string!(key.as_str()), ctx)?;
            Ok(JsValue::from(has))
        },
        data_has,
    );
    let has_js = has_fn.to_js_function(ctx.realm());
    map_obj
        .set(js_string!("has"), JsValue::from(has_js), false, ctx)
        .map_err(host_error)?;

    // remove(key): throwing mutator in read-only mode, real remover otherwise.
    let remove_js = match read_only {
        Some(sentinel) => throwing_mutator(sentinel, ctx),
        None => {
            let data_remove = data.clone();
            let remove_fn = NativeFunction::from_copy_closure_with_captures(
                move |_this, args, data_obj, ctx| {
                    let key = args
                        .first()
                        .unwrap_or(&JsValue::undefined())
                        .to_string(ctx)?
                        .to_std_string_escaped();
                    data_obj.delete_property_or_throw(js_string!(key.as_str()), ctx)?;
                    Ok(JsValue::undefined())
                },
                data_remove,
            );
            JsValue::from(remove_fn.to_js_function(ctx.realm()))
        }
    };
    map_obj
        .set(js_string!("remove"), remove_js, false, ctx)
        .map_err(host_error)?;

    // keys() -> string[].
    let data_keys = data.clone();
    let keys_fn = NativeFunction::from_copy_closure_with_captures(
        move |_this, _args, data_obj, ctx| {
            let keys = data_obj.own_property_keys(ctx)?;
            let js_keys: Vec<JsValue> = keys
                .iter()
                .filter_map(|k| match k {
                    PropertyKey::String(s) => Some(JsValue::from(s.clone())),
                    _ => None,
                })
                .collect();
            let arr = JsArray::from_iter(js_keys, ctx);
            Ok(JsValue::from(arr))
        },
        data_keys,
    );
    let keys_js = keys_fn.to_js_function(ctx.realm());
    map_obj
        .set(js_string!("keys"), JsValue::from(keys_js), false, ctx)
        .map_err(host_error)?;

    match read_only {
        Some(sentinel) => readonly_proxy(map_obj, sentinel, ctx).map_err(host_error),
        None => Ok(map_obj),
    }
}

/// Exchange state extracted from the `camel` global after a run.
pub(crate) struct ExtractedState {
    pub headers: HashMap<String, Value>,
    pub body: Value,
    pub properties: HashMap<String, Value>,
    /// `true` when the inbound body was a stream left unread and unreplaced.
    pub body_unread_stream: bool,
    /// `true` when the script replaced or deleted a stream body.
    pub body_stream_replaced: bool,
}

/// Extract the (possibly mutated) exchange state from the `camel` global.
///
/// `detector` is the privately-retained pristine `Array.isArray` used to
/// identify read-only proxy arrays during conversion.
///
/// A non-stream body is read through the `camel.body` property. A stream body
/// is never materialized: it is unread when the installed throwing accessor is
/// still in place (read-only evaluation can never replace it), refused when a
/// different accessor was installed, and replaced when the accessor was
/// overwritten with a data property or deleted.
pub(crate) fn extract_camel_state(
    ctx: &mut Context,
    detector: Option<&ArrayDetector>,
    body_is_stream: bool,
    read_only: bool,
    stream_getter: Option<&JsValue>,
) -> Result<ExtractedState, JsLanguageError> {
    let camel = camel_object(ctx)?;
    let (headers, properties) = extract_maps_from(&camel, ctx, detector)?;

    if !body_is_stream {
        let body_js =
            camel
                .get(js_string!("body"), ctx)
                .map_err(|e| JsLanguageError::ExchangeAccess {
                    message: e.to_string(),
                })?;
        let body = js_to_value_with_detector(&body_js, ctx, detector)?;
        return Ok(ExtractedState {
            headers,
            body,
            properties,
            body_unread_stream: false,
            body_stream_replaced: false,
        });
    }

    if read_only {
        // Read-only evaluation cannot replace the body, so it is always
        // unread here.
        return Ok(ExtractedState {
            headers,
            body: Value::Null,
            properties,
            body_unread_stream: true,
            body_stream_replaced: false,
        });
    }

    let descriptor = camel
        .borrow()
        .properties()
        .get(&PropertyKey::from(js_string!("body")));
    match descriptor {
        Some(desc) if desc.is_accessor_descriptor() => {
            let unread = stream_getter
                .is_some_and(|getter| desc.get().is_some_and(|d| d.strict_equals(getter)));
            if unread {
                Ok(ExtractedState {
                    headers,
                    body: Value::Null,
                    properties,
                    body_unread_stream: true,
                    body_stream_replaced: false,
                })
            } else {
                Err(JsLanguageError::Execution {
                    message:
                        "camel.body was replaced with an accessor; assign a plain value instead"
                            .to_string(),
                })
            }
        }
        Some(desc) => {
            let body = match desc.value() {
                Some(value) => js_to_value_with_detector(value, ctx, detector)?,
                None => Value::Null,
            };
            Ok(ExtractedState {
                headers,
                body,
                properties,
                body_unread_stream: false,
                body_stream_replaced: true,
            })
        }
        None => Ok(ExtractedState {
            headers,
            body: Value::Null,
            properties,
            body_unread_stream: false,
            body_stream_replaced: true,
        }),
    }
}

/// Resolve the installed global `camel` object.
pub(crate) fn camel_object(ctx: &mut Context) -> Result<JsObject, JsLanguageError> {
    let camel_val = ctx
        .global_object()
        .get(js_string!("camel"), ctx)
        .map_err(|e| JsLanguageError::ExchangeAccess {
            message: e.to_string(),
        })?;
    camel_val
        .as_object()
        .ok_or_else(|| JsLanguageError::ExchangeAccess {
            message: "camel global is not an object".to_string(),
        })
}

type ExtractedMaps = (HashMap<String, Value>, HashMap<String, Value>);

/// Extract the maps from an already-resolved `camel` object.
fn extract_maps_from(
    camel: &JsObject,
    ctx: &mut Context,
    detector: Option<&ArrayDetector>,
) -> Result<ExtractedMaps, JsLanguageError> {
    let headers = extract_map(
        &camel
            .get(js_string!("headers"), ctx)
            .map_err(|e| JsLanguageError::ExchangeAccess {
                message: e.to_string(),
            })?,
        ctx,
        detector,
    )?;

    let properties = extract_map(
        &camel
            .get(js_string!("properties"), ctx)
            .map_err(|e| JsLanguageError::ExchangeAccess {
                message: e.to_string(),
            })?,
        ctx,
        detector,
    )?;
    Ok((headers, properties))
}

/// Extract the installed `camel.body` alone, converted with the SAME
/// [`js_to_value_with_detector`] conversion the post-run body uses.
///
/// This is the body-only pre-run snapshot for changed-only write-back: unlike
/// [`extract_camel_state`] it does not touch `headers`/`properties` and does
/// not reuse the state-wide extraction. It is called immediately before the
/// script runs (mutating evaluation only).
pub fn extract_body_snapshot(
    ctx: &mut Context,
    detector: Option<&ArrayDetector>,
) -> Result<Value, JsLanguageError> {
    let camel_val = ctx
        .global_object()
        .get(js_string!("camel"), ctx)
        .map_err(|e| JsLanguageError::ExchangeAccess {
            message: e.to_string(),
        })?;

    let camel = match camel_val.as_object() {
        Some(obj) => obj,
        None => {
            return Err(JsLanguageError::ExchangeAccess {
                message: "camel global is not an object".to_string(),
            });
        }
    };

    let body_js =
        camel
            .get(js_string!("body"), ctx)
            .map_err(|e| JsLanguageError::ExchangeAccess {
                message: e.to_string(),
            })?;

    js_to_value_with_detector(&body_js, ctx, detector)
}

/// Extract `HashMap<String, Value>` from a map object (reads its `__data` property).
pub(crate) fn extract_map(
    map_val: &JsValue,
    ctx: &mut Context,
    detector: Option<&ArrayDetector>,
) -> Result<HashMap<String, Value>, JsLanguageError> {
    let map_obj = match map_val.as_object() {
        Some(obj) => obj,
        None => return Ok(HashMap::new()),
    };

    let data_val =
        map_obj
            .get(js_string!("__data"), ctx)
            .map_err(|e| JsLanguageError::ExchangeAccess {
                message: e.to_string(),
            })?;

    let data_obj = match data_val.as_object() {
        Some(obj) => obj,
        None => return Ok(HashMap::new()),
    };

    let keys = data_obj
        .own_property_keys(ctx)
        .map_err(|e| JsLanguageError::ExchangeAccess {
            message: e.to_string(),
        })?;

    let mut result = HashMap::new();
    for key in &keys {
        if let PropertyKey::String(s) = key {
            let k = s.to_std_string_escaped();
            let v = data_obj.get(js_string!(k.as_str()), ctx).map_err(|e| {
                JsLanguageError::ExchangeAccess {
                    message: e.to_string(),
                }
            })?;
            // Preserve the typed conversion refusal so the boundary classifies
            // it as `conversion`, not `runtime`. Only a genuinely unrelated
            // error degrades to an exchange-access failure.
            let val = match js_to_value_with_detector(&v, ctx, detector) {
                Ok(val) => val,
                Err(err @ JsLanguageError::TypeConversion { .. }) => return Err(err),
                Err(e) => {
                    return Err(JsLanguageError::ExchangeAccess {
                        message: format!("value extraction failed for key '{k}': {e}"),
                    });
                }
            };
            result.insert(k, val);
        }
    }

    Ok(result)
}
