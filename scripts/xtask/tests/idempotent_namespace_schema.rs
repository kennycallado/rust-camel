//! Guard: the generated schema surfaces carry the `namespace` field on
//! `IdempotentConsumerBody`.
//!
//! The DSL adds an optional `namespace` to the idempotent consumer and the
//! route compiler validates it. The wire-facing surfaces are generated from the
//! Rust types: `schemas/dsl/route-schema.json`, the camel-lint mirror
//! `crates/camel-lint/schema/route-schema.json`, and the TypeScript binding
//! `schemas/ts/IdempotentConsumerBody.ts`. Nothing compiles the generated JSON
//! or TS, so a stale copy can silently drop the field and make `camel lint`
//! reject `namespace:`. This test pins the field on all three copies and pins
//! the two JSON Schema copies to each other.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

/// Read a workspace-relative file, panicking with the resolved path on failure.
fn read_from_workspace(ws_root: &Path, relative: &str) -> String {
    let path: PathBuf = ws_root.join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| panic!("xtask manifest dir has no workspace root parent"))
}

#[test]
fn schema_and_ts_carry_the_namespace_field() {
    let ws_root = workspace_root();

    let ts = read_from_workspace(ws_root, "schemas/ts/IdempotentConsumerBody.ts");
    assert!(
        ts.contains("namespace: string | null"),
        "schemas/ts/IdempotentConsumerBody.ts is missing the `namespace: string | null` field; \
         regenerate with `cargo xtask schema`"
    );

    for relative in [
        "schemas/dsl/route-schema.json",
        "crates/camel-lint/schema/route-schema.json",
    ] {
        let raw = read_from_workspace(ws_root, relative);
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).unwrap_or_else(|e| panic!("parse {relative} as JSON: {e}"));
        let namespace = parsed
            .pointer("/$defs/IdempotentConsumerBody/properties/namespace")
            .unwrap_or_else(|| {
                panic!("{relative}: $defs.IdempotentConsumerBody.properties.namespace is absent")
            });
        assert!(
            namespace.is_object(),
            "{relative}: namespace schema must be an object, got {namespace}"
        );
    }
}

#[test]
fn schema_and_ts_carry_the_reservation_ttl_field() {
    let ws_root = workspace_root();

    let ts = read_from_workspace(ws_root, "schemas/ts/IdempotentConsumerBody.ts");
    assert!(
        ts.contains("reservation_ttl: string | null"),
        "schemas/ts/IdempotentConsumerBody.ts is missing the `reservation_ttl: string | null` \
         field; regenerate with `cargo xtask schema`"
    );

    for relative in [
        "schemas/dsl/route-schema.json",
        "crates/camel-lint/schema/route-schema.json",
    ] {
        let raw = read_from_workspace(ws_root, relative);
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).unwrap_or_else(|e| panic!("parse {relative} as JSON: {e}"));
        let reservation_ttl = parsed
            .pointer("/$defs/IdempotentConsumerBody/properties/reservation_ttl")
            .unwrap_or_else(|| {
                panic!(
                    "{relative}: $defs.IdempotentConsumerBody.properties.reservation_ttl is absent"
                )
            });
        assert!(
            reservation_ttl.is_object(),
            "{relative}: reservation_ttl schema must be an object, got {reservation_ttl}"
        );
    }
}

#[test]
fn generated_copies_stay_in_sync() {
    let ws_root = workspace_root();

    let dsl = read_from_workspace(ws_root, "schemas/dsl/route-schema.json");
    let lint = read_from_workspace(ws_root, "crates/camel-lint/schema/route-schema.json");

    assert_eq!(
        dsl, lint,
        "schemas/dsl/route-schema.json and crates/camel-lint/schema/route-schema.json diverged; \
         regenerate both with `cargo xtask schema`"
    );
}
