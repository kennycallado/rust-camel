//! Positioning regression (bd rc-72m5g, ADR-0046): the shipped CLI
//! surface must not claim to be "Apache Camel in Rust". Apache Camel is a
//! design-inspiration corpus, not an affiliation; rust-camel is an
//! independent runtime. Guards the clap `about` rendered by `camel --help`
//! and the published package description.

use std::process::Command;

#[test]
fn help_and_metadata_do_not_claim_apache_camel() {
    let output = Command::new(env!("CARGO_BIN_EXE_camel"))
        .arg("--help")
        .output()
        .expect("camel --help must spawn");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "camel --help must exit 0; stderr:\n{stderr}"
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("rust-camel"),
        "camel --help must name the runtime; stdout:\n{stdout}"
    );
    assert!(
        !stdout.contains("Apache Camel in Rust"),
        "camel --help must not claim to be Apache Camel; stdout:\n{stdout}"
    );

    let description = env!("CARGO_PKG_DESCRIPTION");
    assert!(
        description.contains("rust-camel"),
        "package description must name the runtime: {description}"
    );
    assert!(
        !description.contains("Apache Camel"),
        "package description is a one-line identity string; any Apache Camel mention reads as affiliation: {description}"
    );
}
