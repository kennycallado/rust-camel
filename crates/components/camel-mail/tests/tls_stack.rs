//! Scenario "single-provider TLS stack", checked hermetically on the manifests
//! and the crate source: the TLS-relevant dependency declarations of this
//! crate and their workspace entries select aws-lc-rs and never ring
//! (ADR-0106). No network, no cargo subprocess.

use std::path::Path;

use toml::Table;
use toml::Value;

const TLS_DEPS: [&str; 3] = ["lettre", "tokio-rustls", "webpki-roots"];

fn manifest(path: &Path) -> Table {
    let text =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    toml::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

fn table<'a>(t: &'a Table, key: &str) -> &'a Table {
    t.get(key)
        .and_then(Value::as_table)
        .unwrap_or_else(|| panic!("missing table [{key}]"))
}

fn features(entry: &Value) -> Vec<String> {
    entry
        .get("features")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn default_features(entry: &Value) -> bool {
    entry
        .get("default-features")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The workspace is single-provider aws-lc-rs: a `ring` feature in any TLS
/// declaration splits the stack and is rejected (ADR-0106).
fn assert_no_ring(dep: &str, entry: &Value) {
    let f = features(entry);
    assert!(
        !f.iter().any(|f| f.contains("ring")),
        "{dep} selects the offending ring feature: {f:?} (ADR-0106 forbids ring)"
    );
}

fn assert_has_feature(dep: &str, entry: &Value, wanted: &str) {
    let f = features(entry);
    assert!(
        f.iter().any(|f| f == wanted),
        "{dep} must select the {wanted} feature under the ADR-0106 single-provider posture; got {f:?}"
    );
}

#[test]
fn single_provider_tls_stack() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let own = manifest(&crate_dir.join("Cargo.toml"));
    let ws = manifest(&crate_dir.join("../../../Cargo.toml"));
    let own_deps = table(&own, "dependencies");
    let ws_deps = table(table(&ws, "workspace"), "dependencies");

    assert!(
        !own_deps.contains_key("rustls"),
        "rustls is reached through tokio-rustls only"
    );
    for (dep, entry) in own_deps {
        assert_no_ring(dep, entry);
    }
    for dep in TLS_DEPS {
        let own_entry = own_deps
            .get(dep)
            .unwrap_or_else(|| panic!("{dep} is a dependency"));
        assert_eq!(
            own_entry.get("workspace").and_then(Value::as_bool),
            Some(true),
            "{dep} must come from the workspace entry"
        );
        let ws_entry = ws_deps
            .get(dep)
            .unwrap_or_else(|| panic!("workspace entry for {dep}"));
        assert_no_ring(dep, ws_entry);
    }

    // lettre resolves its crypto through the aws-lc-rs feature (ADR-0106).
    let lettre = &ws_deps["lettre"];
    assert!(
        !default_features(lettre),
        "lettre must set default-features = false (ADR-0106)"
    );
    assert_has_feature("lettre", lettre, "aws-lc-rs");

    // tokio-rustls selects the aws_lc_rs provider explicitly.
    let tokio_rustls = &ws_deps["tokio-rustls"];
    assert!(
        !default_features(tokio_rustls),
        "tokio-rustls must set default-features = false (ADR-0106)"
    );
    assert_has_feature("tokio-rustls", tokio_rustls, "aws_lc_rs");

    // The workspace rustls entry enables no `ring` feature.
    let rustls = &ws_deps["rustls"];
    assert_no_ring("rustls", rustls);
    assert!(
        !features(rustls).iter().any(|f| f == "ring"),
        "the workspace rustls entry must not enable the offending ring feature (ADR-0106)"
    );

    // lapin must select rustls--aws_lc_rs, never rustls--ring.
    let lapin = &ws_deps["lapin"];
    assert_no_ring("lapin", lapin);
    assert_has_feature("lapin", lapin, "rustls--aws_lc_rs");

    let webpki = &ws_deps["webpki-roots"];
    assert!(
        webpki.is_str() || features(webpki).is_empty(),
        "webpki-roots needs no features"
    );
}

#[test]
fn imap_provider_resolves_through_the_seam() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tls_rs = crate_dir.join("src/tls.rs");
    let text = std::fs::read_to_string(&tls_rs)
        .unwrap_or_else(|e| panic!("read {}: {e}", tls_rs.display()));

    assert!(
        text.contains("tls_provider::crypto_provider()"),
        "camel-mail/src/tls.rs must resolve its provider through \
         camel_component_api::tls_provider (ADR-0106)"
    );
    // Split so the source proof for the forbidden constructor path stays clean.
    let forbidden_provider_path = concat!("rustls::crypto::", "ring");
    assert!(
        !text.contains(forbidden_provider_path),
        "camel-mail/src/tls.rs must not name the offending ring provider path \
         (ADR-0106)"
    );
}
