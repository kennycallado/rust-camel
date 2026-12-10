//! Live TLS handshake proof for the xtask provider seam (ADR-0106 §3).
//!
//! Ignored by default: it requires network. This test is the production-path
//! TLS evidence for the `tls-pq-pair` pair: it runs the real `xtask` binary,
//! whose `main` installs through the seam, and
//! `lint-bridge-versions --check-releases` sends real HTTPS with no TLS
//! config. The test never installs a provider itself — the child binary under
//! test does.

use std::process::Command;

/// Provider-resolution panic fragments. A child that cannot resolve a
/// process crypto provider dies on one of these before any bytes leave the
/// socket:
/// - ureq 3 `tls/rustls.rs` (`No CryptoProvider ...`)
/// - rustls `crypto/mod.rs:249-254`
const PROVIDER_PANICS: [&str; 2] = [
    "No CryptoProvider",
    "Could not automatically determine the process-level CryptoProvider",
];

/// Documented non-TLS outcomes that still prove an HTTP exchange completed.
/// `lint-bridge-versions` prints release findings and passes to stdout, so
/// these are matched there (and on stderr for the failure summary).
///
/// Transport errors are deliberately absent: a dropped handshake is not
/// evidence that the HTTP layer was reached.
const HTTP_EXCHANGE_MARKERS: [&str; 5] = [
    "release OK:",
    "rate limited or unauthorised",
    "unexpected HTTP status",
    "not found - publish the release",
    "is missing asset",
];

#[test]
#[ignore = "requires network: live TLS handshake proof"]
fn bridge_release_probe_resolves_a_provider_and_reaches_http() {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["lint-bridge-versions", "--check-releases"])
        .output()
        .expect("run lint-bridge-versions --check-releases");

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);

    for fragment in PROVIDER_PANICS {
        assert!(
            !stderr.contains(fragment),
            "child died on the provider-resolution panic `{fragment}`; stderr: {stderr}"
        );
    }

    let reached_http = output.status.success()
        || HTTP_EXCHANGE_MARKERS
            .iter()
            .any(|marker| stdout.contains(marker) || stderr.contains(marker));
    assert!(
        reached_http,
        "child neither succeeded nor reported a documented non-TLS HTTP outcome; \
         exit: {:?}; stdout: {stdout}; stderr: {stderr}",
        output.status.code()
    );
}
