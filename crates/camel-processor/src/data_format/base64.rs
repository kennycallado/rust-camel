//! Canonical Base64 data format (RFC 4648 §4: standard alphabet, padding
//! required).

use bytes::Bytes;
use camel_api::body::Body;
use camel_api::data_format::DataFormat;
use camel_api::error::CamelError;
use serde::Deserialize;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Default cap on the materialized input size of `marshal` (DoS guard, R3-L1).
const DEFAULT_MAX_INPUT_SIZE: u64 = 67_108_864; // 64 MiB
/// Default cap on the decoded output size of `unmarshal` (DoS guard).
const DEFAULT_MAX_DECODED_SIZE: u64 = 1_073_741_824; // 1 GiB

/// Configuration for [`Base64DataFormat`].
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Base64Config {
    /// Maximum materialized input size accepted by `marshal`, in bytes.
    pub max_input_size: u64,
    /// Maximum decoded output size accepted by `unmarshal`, in bytes.
    pub max_decoded_size: u64,
}

impl Default for Base64Config {
    fn default() -> Self {
        Self {
            max_input_size: DEFAULT_MAX_INPUT_SIZE,
            max_decoded_size: DEFAULT_MAX_DECODED_SIZE,
        }
    }
}

/// Base64 data format: standard alphabet, padding required.
#[derive(Debug, Clone, Default)]
pub struct Base64DataFormat {
    config: Base64Config,
}

impl Base64DataFormat {
    /// Creates a format with explicit configuration.
    pub fn new(config: Base64Config) -> Self {
        Self { config }
    }
}

impl DataFormat for Base64DataFormat {
    fn name(&self) -> &str {
        "base64"
    }

    fn marshal(&self, body: Body) -> Result<Body, CamelError> {
        if matches!(body, Body::Empty) {
            return Ok(Body::Text(String::new()));
        }
        if matches!(body, Body::Stream(_)) {
            return Err(CamelError::TypeConversionFailed(
                "Base64DataFormat::marshal cannot marshal Body::Stream — add 'stream_cache' or 'convert_body_to' before this step"
                    .to_string(),
            ));
        }

        let content = super::materialize_marshal_input(
            "Base64DataFormat",
            &body,
            self.config.max_input_size,
        )?;
        Ok(Body::Text(STANDARD.encode(&content)))
    }

    fn unmarshal(&self, body: Body) -> Result<Body, CamelError> {
        if matches!(body, Body::Empty) {
            return Ok(Body::Bytes(Bytes::new()));
        }
        if matches!(body, Body::Stream(_)) {
            return Err(CamelError::TypeConversionFailed(
                "Base64DataFormat::unmarshal cannot unmarshal Body::Stream — use UnmarshalService which auto-materializes"
                    .to_string(),
            ));
        }

        let raw = super::raw_unmarshal_body("Base64DataFormat", "BASE64 data", &body)?;

        // Structural checks run before any decode allocation so a hostile
        // input is rejected on its header alone.
        if raw.len() % 4 != 0 {
            return Err(CamelError::TypeConversionFailed(format!(
                "Base64DataFormat::unmarshal: invalid base64 length {} (must be a multiple of 4)",
                raw.len()
            )));
        }
        let trailing_pads = raw.iter().rev().take_while(|b| **b == b'=').count();
        if trailing_pads > 2 {
            return Err(CamelError::TypeConversionFailed(
                "Base64DataFormat::unmarshal: invalid base64 padding".to_string(),
            ));
        }
        let decoded_len = raw.len() / 4 * 3 - trailing_pads;
        if decoded_len as u64 > self.config.max_decoded_size {
            return Err(CamelError::TypeConversionFailed(format!(
                "Base64DataFormat::unmarshal: decoded size {decoded_len} exceeds max_decoded_size {}",
                self.config.max_decoded_size
            )));
        }

        // Decode into an exactly-sized buffer: `decode_vec` resizes to the
        // unpadded estimate even when the caller preallocates exact capacity,
        // which would make the pre-decode bound above fiction.
        let mut buf = vec![0u8; decoded_len];
        let written = STANDARD
            .decode_slice(&raw, &mut buf)
            .map_err(map_decode_slice_error)?;
        buf.truncate(written);

        // Defense in depth: the exact-sized buffer should make this
        // unreachable, but never return more bytes than the cap allows.
        if buf.len() as u64 > self.config.max_decoded_size {
            return Err(CamelError::TypeConversionFailed(format!(
                "Base64DataFormat::unmarshal: decoded size {} exceeds max_decoded_size {}",
                buf.len(),
                self.config.max_decoded_size
            )));
        }

        Ok(Body::Bytes(Bytes::from(buf)))
    }
}

/// Maps a slice decode failure to a codec-named error. Neither the inner
/// [`base64::DecodeError`] Display nor the offending bytes are forwarded: both
/// engines can print input characters.
fn map_decode_slice_error(err: base64::DecodeSliceError) -> CamelError {
    match err {
        base64::DecodeSliceError::OutputSliceTooSmall => CamelError::TypeConversionFailed(
            "Base64DataFormat::unmarshal: decoded size mismatch (pre-decode bound out of sync)"
                .to_string(),
        ),
        base64::DecodeSliceError::DecodeError(inner) => map_decode_error(inner),
    }
}

fn map_decode_error(err: base64::DecodeError) -> CamelError {
    match err {
        base64::DecodeError::InvalidByte(offset, _) => CamelError::TypeConversionFailed(format!(
            "Base64DataFormat::unmarshal: illegal byte at offset {offset} (standard alphabet with padding required)"
        )),
        base64::DecodeError::InvalidLength(len) => CamelError::TypeConversionFailed(format!(
            "Base64DataFormat::unmarshal: invalid base64 length {len}"
        )),
        base64::DecodeError::InvalidLastSymbol { offset, .. } => CamelError::TypeConversionFailed(
            format!("Base64DataFormat::unmarshal: invalid final quantum at offset {offset}"),
        ),
        base64::DecodeError::InvalidPadding => CamelError::TypeConversionFailed(
            "Base64DataFormat::unmarshal: invalid base64 padding".to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    use super::super::test_util::stream_body_pair;

    #[test]
    fn builtin_base64_resolves() {
        let df = super::super::builtin_data_format_with_config("base64", &serde_json::Value::Null)
            .unwrap()
            .unwrap_or_else(|| panic!("'base64' should resolve to a built-in format"));
        assert_eq!(df.name(), "base64");
    }

    #[test]
    fn base64_round_trip_text_with_padding() {
        let df = Base64DataFormat::default();
        let marshalled = df.marshal(Body::Text("café".into())).unwrap();
        let text = match &marshalled {
            Body::Text(s) => s.clone(),
            other => panic!("marshal must yield Body::Text, got: {other:?}"),
        };
        assert_eq!(
            text,
            base64::engine::general_purpose::STANDARD.encode("café".as_bytes()),
            "marshal must emit canonical standard-alphabet base64"
        );
        assert!(
            text.ends_with('='),
            "5 UTF-8 bytes must need padding: {text}"
        );

        let restored = df.unmarshal(marshalled).unwrap();
        match restored {
            Body::Bytes(b) => assert_eq!(b.as_ref(), b"caf\xc3\xa9"),
            other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
        }
    }

    #[test]
    fn base64_round_trip_non_utf8_bytes() {
        let df = Base64DataFormat::default();
        let original = Bytes::from_static(&[0x00, 0x01, 0x02, 0xFF]);
        let marshalled = df.marshal(Body::Bytes(original.clone())).unwrap();
        let restored = df.unmarshal(marshalled).unwrap();
        match restored {
            Body::Bytes(b) => assert_eq!(b, original),
            other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
        }
    }

    #[test]
    fn base64_unmarshal_rejects_url_safe_alphabet() {
        let df = Base64DataFormat::default();
        let err = df.unmarshal(Body::Text("a-b_".into())).unwrap_err();
        match err {
            CamelError::TypeConversionFailed(msg) => {
                assert!(
                    msg.starts_with("Base64DataFormat::unmarshal"),
                    "error must name the codec: {msg}"
                );
                assert!(msg.contains("offset"), "error must name the offset: {msg}");
                assert!(
                    !msg.contains("a-b_"),
                    "error must not echo the payload: {msg}"
                );
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn base64_unmarshal_rejects_bad_padding() {
        // 8 chars, 2 trailing pads: the length pre-check passes and the last
        // data symbol `q` carries nonzero discarded bits, so the decoder
        // reaches `InvalidLastSymbol`.
        let df = Base64DataFormat::default();
        let err = df.unmarshal(Body::Text("Y2Fmwq==".into())).unwrap_err();
        match err {
            CamelError::TypeConversionFailed(msg) => {
                assert!(
                    msg.starts_with("Base64DataFormat::unmarshal"),
                    "error must name the codec: {msg}"
                );
                assert!(
                    msg.contains("invalid final quantum"),
                    "error must name the invalid final quantum: {msg}"
                );
                assert!(
                    !msg.contains("Y2Fmwq=="),
                    "error must not echo the payload: {msg}"
                );
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn base64_unmarshal_rejects_non_multiple_of_four_length() {
        let df = Base64DataFormat::default();
        let err = df.unmarshal(Body::Text("Y2F".into())).unwrap_err();
        match err {
            CamelError::TypeConversionFailed(msg) => {
                assert!(
                    msg.contains("invalid base64 length"),
                    "error must name the length problem: {msg}"
                );
                assert!(
                    msg.contains("multiple of 4"),
                    "error must state the length rule: {msg}"
                );
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn base64_decoded_cap_enforced_before_decode_allocation() {
        let payload = [0u8; 5];
        let encoded = base64::engine::general_purpose::STANDARD.encode(payload);

        let df = Base64DataFormat::new(Base64Config {
            max_decoded_size: 5,
            ..Default::default()
        });
        let restored = df.unmarshal(Body::Text(encoded.clone())).unwrap();
        match restored {
            Body::Bytes(b) => assert_eq!(b.as_ref(), &payload),
            other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
        }

        let df = Base64DataFormat::new(Base64Config {
            max_decoded_size: 4,
            ..Default::default()
        });
        let err = df.unmarshal(Body::Text(encoded)).unwrap_err();
        match err {
            CamelError::TypeConversionFailed(msg) => {
                assert!(
                    msg.contains("max_decoded_size"),
                    "error must name the cap: {msg}"
                );
                assert!(msg.contains('4'), "error must state the cap value: {msg}");
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn base64_marshal_input_cap_enforced() {
        let df = Base64DataFormat::new(Base64Config {
            max_input_size: 4,
            ..Default::default()
        });
        let err = df.marshal(Body::Text("x".repeat(8))).unwrap_err();
        match err {
            CamelError::TypeConversionFailed(msg) => assert!(
                msg.contains("max_input_size"),
                "error must name the input cap: {msg}"
            ),
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn base64_unknown_config_key_rejected_by_factory() {
        let config = serde_json::json!({"bogus": 1});
        match super::super::builtin_data_format_with_config("base64", &config) {
            Err(CamelError::RouteError(msg)) => assert!(
                msg.contains("invalid config for data format 'base64'"),
                "factory must name the format: {msg}"
            ),
            Err(other) => panic!("expected RouteError, got: {other:?}"),
            Ok(_) => panic!("unknown config key must fail closed"),
        }
    }

    #[test]
    fn base64_empty_bodies() {
        let df = Base64DataFormat::default();
        match df.marshal(Body::Empty).unwrap() {
            Body::Text(s) => assert_eq!(s, ""),
            other => panic!("marshal of Body::Empty must yield Body::Text, got: {other:?}"),
        }

        for body in [Body::Text(String::new()), Body::Bytes(Bytes::new())] {
            match df.unmarshal(body).unwrap() {
                Body::Bytes(b) => assert!(b.is_empty(), "empty input must decode to no bytes"),
                other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
            }
        }
    }

    #[test]
    fn base64_stream_fails_closed_naming_codec() {
        let df = Base64DataFormat::default();

        let (body, slot) = stream_body_pair();
        match df.marshal(body) {
            Err(CamelError::TypeConversionFailed(msg)) => assert!(
                msg.contains("Base64DataFormat"),
                "marshal error must name the codec: {msg}"
            ),
            other => panic!("marshal of Body::Stream must fail, got: {other:?}"),
        }
        assert!(
            slot.blocking_lock().is_some(),
            "marshal must not consume the stream"
        );

        let (body, slot) = stream_body_pair();
        match df.unmarshal(body) {
            Err(CamelError::TypeConversionFailed(msg)) => assert!(
                msg.contains("Base64DataFormat"),
                "unmarshal error must name the codec: {msg}"
            ),
            other => panic!("unmarshal of Body::Stream must fail, got: {other:?}"),
        }
        assert!(
            slot.blocking_lock().is_some(),
            "unmarshal must not consume the stream"
        );
    }

    #[test]
    fn base64_json_unmarshal_rejected() {
        let df = Base64DataFormat::default();
        let err = df.unmarshal(Body::Json(serde_json::json!({}))).unwrap_err();
        match err {
            CamelError::TypeConversionFailed(msg) => {
                assert!(
                    msg.contains("only supports Body::Bytes and Body::Text"),
                    "error must state the supported body kinds: {msg}"
                );
                assert!(
                    msg.contains("Base64DataFormat"),
                    "error must name the codec: {msg}"
                );
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }
}
