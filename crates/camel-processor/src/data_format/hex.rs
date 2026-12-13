//! Hex data format: lowercase RFC-style hex encoding, either case accepted on
//! input.

use bytes::Bytes;
use camel_api::body::Body;
use camel_api::data_format::DataFormat;
use camel_api::error::CamelError;
use serde::Deserialize;

/// Default cap on the materialized input size of `marshal` (DoS guard, R3-L1).
const DEFAULT_MAX_INPUT_SIZE: u64 = 67_108_864; // 64 MiB
/// Default cap on the decoded output size of `unmarshal` (DoS guard).
const DEFAULT_MAX_DECODED_SIZE: u64 = 1_073_741_824; // 1 GiB

/// Configuration for [`HexDataFormat`].
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HexConfig {
    /// Maximum materialized input size accepted by `marshal`, in bytes.
    pub max_input_size: u64,
    /// Maximum decoded output size accepted by `unmarshal`, in bytes.
    pub max_decoded_size: u64,
}

impl Default for HexConfig {
    fn default() -> Self {
        Self {
            max_input_size: DEFAULT_MAX_INPUT_SIZE,
            max_decoded_size: DEFAULT_MAX_DECODED_SIZE,
        }
    }
}

/// Hex data format: lowercase output, either case accepted on input.
#[derive(Debug, Clone, Default)]
pub struct HexDataFormat {
    config: HexConfig,
}

impl HexDataFormat {
    /// Creates a format with explicit configuration.
    pub fn new(config: HexConfig) -> Self {
        Self { config }
    }
}

impl DataFormat for HexDataFormat {
    fn name(&self) -> &str {
        "hex"
    }

    fn marshal(&self, body: Body) -> Result<Body, CamelError> {
        if matches!(body, Body::Empty) {
            return Ok(Body::Text(String::new()));
        }
        if matches!(body, Body::Stream(_)) {
            return Err(CamelError::TypeConversionFailed(
                "HexDataFormat::marshal cannot marshal Body::Stream — add 'stream_cache' or 'convert_body_to' before this step"
                    .to_string(),
            ));
        }

        let content =
            super::materialize_marshal_input("HexDataFormat", &body, self.config.max_input_size)?;
        Ok(Body::Text(hex::encode(&content)))
    }

    fn unmarshal(&self, body: Body) -> Result<Body, CamelError> {
        if matches!(body, Body::Empty) {
            return Ok(Body::Bytes(Bytes::new()));
        }
        if matches!(body, Body::Stream(_)) {
            return Err(CamelError::TypeConversionFailed(
                "HexDataFormat::unmarshal cannot unmarshal Body::Stream — use UnmarshalService which auto-materializes"
                    .to_string(),
            ));
        }

        let raw = super::raw_unmarshal_body("HexDataFormat", "HEX data", &body)?;

        // Structural checks run before `hex::decode` allocates its output, so
        // a hostile input is rejected on its header alone.
        if raw.len() % 2 != 0 {
            return Err(CamelError::TypeConversionFailed(format!(
                "HexDataFormat::unmarshal: odd hex length {} (expected an even number of hex digits)",
                raw.len()
            )));
        }
        let decoded_len = raw.len() / 2;
        if decoded_len as u64 > self.config.max_decoded_size {
            return Err(CamelError::TypeConversionFailed(format!(
                "HexDataFormat::unmarshal: decoded size {decoded_len} exceeds max_decoded_size {}",
                self.config.max_decoded_size
            )));
        }

        let decoded = hex::decode(&raw).map_err(map_decode_error)?;

        // Defense in depth: the pre-decode bound should make this
        // unreachable, but never return more bytes than the cap allows.
        if decoded.len() as u64 > self.config.max_decoded_size {
            return Err(CamelError::TypeConversionFailed(format!(
                "HexDataFormat::unmarshal: decoded size {} exceeds max_decoded_size {}",
                decoded.len(),
                self.config.max_decoded_size
            )));
        }

        Ok(Body::Bytes(Bytes::from(decoded)))
    }
}

/// Maps a decode failure to a codec-named error. Neither the inner
/// [`hex::FromHexError`] Display nor the offending character is forwarded:
/// the Display can print input characters.
fn map_decode_error(err: hex::FromHexError) -> CamelError {
    match err {
        // Unreachable after the odd-length pre-check, kept for completeness.
        hex::FromHexError::OddLength => {
            CamelError::TypeConversionFailed("HexDataFormat::unmarshal: odd hex length".to_string())
        }
        hex::FromHexError::InvalidHexCharacter { index, .. } => {
            CamelError::TypeConversionFailed(format!(
                "HexDataFormat::unmarshal: illegal hex character at index {index} (lowercase output; either case accepted on input)"
            ))
        }
        hex::FromHexError::InvalidStringLength => CamelError::TypeConversionFailed(
            "HexDataFormat::unmarshal: invalid hex string length".to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use serde_json::json;

    use super::super::test_util::stream_body_pair;

    #[test]
    fn builtin_hex_resolves() {
        let df = super::super::builtin_data_format_with_config("hex", &serde_json::Value::Null)
            .unwrap()
            .unwrap_or_else(|| panic!("'hex' should resolve to a built-in format"));
        assert_eq!(df.name(), "hex");
    }

    #[test]
    fn hex_round_trip_bytes_lowercase_marshal() {
        let df = HexDataFormat::default();
        let marshalled = df
            .marshal(Body::Bytes(Bytes::from_static(&[0xDE, 0xAD, 0xBE, 0xEF])))
            .unwrap();
        match &marshalled {
            Body::Text(s) => assert_eq!(s, "deadbeef"),
            other => panic!("marshal must yield Body::Text, got: {other:?}"),
        }

        let restored = df.unmarshal(marshalled).unwrap();
        match restored {
            Body::Bytes(b) => assert_eq!(b.as_ref(), &[0xDE, 0xAD, 0xBE, 0xEF]),
            other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
        }
    }

    #[test]
    fn hex_round_trip_text_with_non_utf8_target() {
        let df = HexDataFormat::default();
        let marshalled = df.marshal(Body::Text("héllo".into())).unwrap();
        let text = match &marshalled {
            Body::Text(s) => s.clone(),
            other => panic!("marshal must yield Body::Text, got: {other:?}"),
        };
        assert_eq!(text, "68c3a96c6c6f", "marshal must emit lowercase hex");
        assert!(
            text.chars().all(|c| !c.is_ascii_uppercase()),
            "marshal output must be lowercase: {text}"
        );

        let restored = df.unmarshal(marshalled).unwrap();
        match restored {
            Body::Bytes(b) => assert_eq!(b.as_ref(), "héllo".as_bytes()),
            other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
        }
    }

    #[test]
    fn hex_unmarshal_accepts_uppercase() {
        let df = HexDataFormat::default();
        let restored = df.unmarshal(Body::Text("DEADBEEF".into())).unwrap();
        match restored {
            Body::Bytes(b) => assert_eq!(b.as_ref(), &[0xDE, 0xAD, 0xBE, 0xEF]),
            other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
        }
    }

    #[test]
    fn hex_unmarshal_rejects_odd_length() {
        let df = HexDataFormat::default();
        match df.unmarshal(Body::Text("abc".into())) {
            Err(CamelError::TypeConversionFailed(msg)) => {
                assert!(
                    msg.contains("odd hex length"),
                    "error must name the parity problem: {msg}"
                );
                assert!(msg.contains('3'), "error must state the length: {msg}");
                assert!(
                    !msg.contains("abc"),
                    "error must not echo the payload: {msg}"
                );
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn hex_unmarshal_rejects_non_hex_chars() {
        let df = HexDataFormat::default();
        match df.unmarshal(Body::Text("zz".into())) {
            Err(CamelError::TypeConversionFailed(msg)) => {
                assert!(
                    msg.contains("illegal hex character at index 0"),
                    "error must name the offending index: {msg}"
                );
                assert!(
                    !msg.contains("zz"),
                    "error must not echo the payload: {msg}"
                );
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn hex_decoded_cap_enforced_before_decode_allocation() {
        let df = HexDataFormat::new(HexConfig {
            max_decoded_size: 4,
            ..Default::default()
        });
        let restored = df.unmarshal(Body::Text("deadbeef".into())).unwrap();
        match restored {
            Body::Bytes(b) => assert_eq!(b.as_ref(), &[0xDE, 0xAD, 0xBE, 0xEF]),
            other => panic!("unmarshal must yield Body::Bytes, got: {other:?}"),
        }

        let df = HexDataFormat::new(HexConfig {
            max_decoded_size: 3,
            ..Default::default()
        });
        match df.unmarshal(Body::Text("deadbeef".into())) {
            Err(CamelError::TypeConversionFailed(msg)) => assert!(
                msg.contains("max_decoded_size"),
                "error must name the cap: {msg}"
            ),
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn hex_marshal_input_cap_enforced() {
        let df = HexDataFormat::new(HexConfig {
            max_input_size: 2,
            ..Default::default()
        });
        match df.marshal(Body::Text("abcd".into())) {
            Err(CamelError::TypeConversionFailed(msg)) => assert!(
                msg.contains("max_input_size"),
                "error must name the input cap: {msg}"
            ),
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }

    #[test]
    fn hex_unknown_config_key_rejected_by_factory() {
        let config = json!({"bogus": true});
        match super::super::builtin_data_format_with_config("hex", &config) {
            Err(CamelError::RouteError(msg)) => assert!(
                msg.contains("invalid config for data format 'hex'"),
                "factory must name the format: {msg}"
            ),
            Err(other) => panic!("expected RouteError, got: {other:?}"),
            Ok(_) => panic!("unknown config key must fail closed"),
        }
    }

    #[test]
    fn hex_empty_bodies() {
        let df = HexDataFormat::default();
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
    fn hex_stream_fails_closed_naming_codec() {
        let df = HexDataFormat::default();

        let (body, slot) = stream_body_pair();
        match df.marshal(body) {
            Err(CamelError::TypeConversionFailed(msg)) => assert!(
                msg.contains("HexDataFormat"),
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
                msg.contains("HexDataFormat"),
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
    fn hex_json_unmarshal_rejected() {
        let df = HexDataFormat::default();
        match df.unmarshal(Body::Json(json!({}))) {
            Err(CamelError::TypeConversionFailed(msg)) => {
                assert!(
                    msg.contains("only supports Body::Bytes and Body::Text"),
                    "error must state the supported body kinds: {msg}"
                );
                assert!(
                    msg.contains("HexDataFormat"),
                    "error must name the codec: {msg}"
                );
            }
            other => panic!("expected TypeConversionFailed, got: {other:?}"),
        }
    }
}
