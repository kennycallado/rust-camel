//! Explicit-provider HTTPS smoke for the tls-pq-pair pair: ureq 3.6.0 +
//! rustls 0.23.48 with the seam's provider passed through ureq's TlsConfig
//! builder. Run explicitly (network): cargo test -p xtask --test
//! ureq_https_smoke -- --ignored
use std::time::Duration;

#[test]
#[ignore = "requires network: ureq HTTPS smoke (run explicitly)"]
fn ureq_https_smoke_crates_io_serde_200() {
    // The test process installs nothing (tls-provider-seam Install rule);
    // the observation_agent builder chain (lint_publish_registration.rs
    // 378-383) is reproduced here with the seam's provider passed
    // explicitly — tests build configs through the seam (ADR-0106 §3).
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(
                    camel_component_api::tls_provider::crypto_provider(),
                )
                .build(),
        )
        .build()
        .new_agent();
    let response = agent
        .get("https://crates.io/api/v1/crates/serde")
        .call()
        .expect("HTTPS request through the seam provider must succeed");
    let status = response.status().as_u16();
    println!("ureq_https_smoke: GET crates.io/api/v1/crates/serde -> {status}");
    assert_eq!(status, 200, "expected HTTP 200 from crates.io");
}
