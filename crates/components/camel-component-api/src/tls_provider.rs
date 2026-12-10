//! The shared TLS crypto-provider seam (ADR-0106 §3).
//!
//! One module owns process-provider resolution and installation so every
//! rustls endpoint in the workspace builds its `ClientConfig` and
//! `ServerConfig` through `builder_with_provider` with the same provider.
//! Libraries only resolve ([`crypto_provider`]); only binary entry points
//! install ([`install_process_default`]).

use std::sync::Arc;

use rustls::crypto::CryptoProvider;

/// Resolve the process crypto provider without mutating process state.
///
/// The installed process default when one exists, otherwise the rustls
/// aws-lc-rs default provider. Pure resolver: it never installs and never
/// replaces a provider chosen by an embedding process. Promoted from
/// `camel-http`'s `fallback_crypto_provider` (ADR-0106 §3).
#[expect(
    clippy::disallowed_methods,
    reason = "the seam is the sanctioned provider constructor/installer (ADR-0106 section 3)"
)]
pub fn crypto_provider() -> Arc<CryptoProvider> {
    CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
}

/// Install the resolved provider as this process's crypto provider.
///
/// Binary entry points only. `Ok(())` only when the seam wins the process's
/// first installation; a later call — or one issued after an embedding
/// process installed its own provider — returns `Err` carrying the installed
/// winner. No attempt replaces the installed winner and no attempt panics
/// (ADR-0106 §3).
///
/// rustls 0.23 `OnceLock::set` yields the *rejected candidate* on failure, so
/// the error path reads the winner back from the process default.
#[expect(
    clippy::disallowed_methods,
    reason = "the seam is the sanctioned provider constructor/installer (ADR-0106 section 3)"
)]
pub fn install_process_default() -> Result<(), Arc<CryptoProvider>> {
    let candidate = crypto_provider();
    // rustls consumes the provider value; install a clone of the resolved
    // one. On failure `get_default()` is the only source of the winner.
    match (*candidate).clone().install_default() {
        Ok(()) => Ok(()),
        Err(_rejected_candidate) => {
            Err(CryptoProvider::get_default().cloned().unwrap_or(candidate))
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "the seam is the sanctioned provider constructor/installer (ADR-0106 section 3)"
)]
mod tests {
    use super::*;
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::crypto::{verify_tls12_signature, verify_tls13_signature};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{ClientConnection, ServerConnection};

    /// Env flag that turns the semantics test functions into their isolated
    /// child-process driver. The parent process never sets it.
    const CHILD_ENV: &str = "CAMEL_SEAM_SEMANTICS_CHILD";

    const CERT_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIBmDCCAT+gAwIBAgIUGIxy9e+ulkrc7lUi80QCtfHtr9AwCgYIKoZIzj0EAwIw
FjEUMBIGA1UEAwwLcHJvYmUubG9jYWwwHhcNMjYxMjEwMDc1ODQ2WhcNMzYxMjA3
MDc1ODQ2WjAWMRQwEgYDVQQDDAtwcm9iZS5sb2NhbDBZMBMGByqGSM49AgEGCCqG
SM49AwEHA0IABBwGbm3Wsn2DGoCcyeKacV0sy+nrJBqypKbEowKLjn5vxcj5PD21
NYOkrc7S6FPDwAsKFm9CdYBu5196L3qw9gOjazBpMB0GA1UdDgQWBBTTF6xN4tg7
Ox19gGpK5BpQfsSbDjAfBgNVHSMEGDAWgBTTF6xN4tg7Ox19gGpK5BpQfsSbDjAP
BgNVHRMBAf8EBTADAQH/MBYGA1UdEQQPMA2CC3Byb2JlLmxvY2FsMAoGCCqGSM49
BAMCA0cAMEQCIANfyysRtO/LkVLsJr4R0OFu2tLTO9ZIAdwQvkZ5IiD9AiBB2B2D
b6pr3ysFIBsvQ9cgGtcL6CeS0gXesqAXfK/FDA==
-----END CERTIFICATE-----
";
    const KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQghq+EWPvdHAlNeqvr
zkRkkcGOAymk02LFL+KenfvMuKWhRANCAAQcBm5t1rJ9gxqAnMnimnFdLMvp6yQa
sqSmxKMCi45+b8XI+Tw9tTWDpK3O0uhTw8ALChZvQnWAbudfei96sPYD
-----END PRIVATE KEY-----
";

    #[derive(Debug)]
    struct AcceptAll(CryptoProvider);

    impl ServerCertVerifier for AcceptAll {
        fn verify_server_cert(
            &self,
            _end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            verify_tls12_signature(
                message,
                cert,
                dss,
                &self.0.signature_verification_algorithms,
            )
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            verify_tls13_signature(
                message,
                cert,
                dss,
                &self.0.signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }

    fn pem_to_der(pem: &str) -> Vec<CertificateDer<'static>> {
        rustls_pemfile::certs(&mut pem.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .expect("seam test PEM parses")
    }

    fn pump(client: &mut ClientConnection, server: &mut ServerConnection) {
        for _ in 0..64 {
            let mut moved = 0usize;
            moved += move_records_c2s(client, server);
            moved += move_records_s2c(server, client);
            if !client.is_handshaking() && !server.is_handshaking() && moved == 0 {
                break;
            }
        }
    }

    fn move_records_c2s(c: &mut ClientConnection, s: &mut ServerConnection) -> usize {
        let mut buf = Vec::with_capacity(64 * 1024);
        loop {
            let n = c.write_tls(&mut buf).expect("seam test write_tls");
            if n == 0 {
                break;
            }
        }
        let total = buf.len();
        let mut slice = buf.as_slice();
        while !slice.is_empty() {
            let n = s.read_tls(&mut slice).expect("seam test read_tls");
            if n == 0 {
                break;
            }
            let _ = s.process_new_packets().expect("seam test process");
        }
        total
    }

    fn move_records_s2c(s: &mut ServerConnection, c: &mut ClientConnection) -> usize {
        let mut buf = Vec::with_capacity(64 * 1024);
        loop {
            let n = s.write_tls(&mut buf).expect("seam test write_tls");
            if n == 0 {
                break;
            }
        }
        let total = buf.len();
        let mut slice = buf.as_slice();
        while !slice.is_empty() {
            let n = c.read_tls(&mut slice).expect("seam test read_tls");
            if n == 0 {
                break;
            }
            let _ = c.process_new_packets().expect("seam test process");
        }
        total
    }

    /// Client+server pair built through the seam; the client accepts any
    /// certificate so the handshake proves key exchange, not WebPKI.
    fn pair_with_server_provider(
        client_provider: Arc<CryptoProvider>,
        server_provider: Arc<CryptoProvider>,
    ) -> (ClientConnection, ServerConnection) {
        let client_config =
            rustls::ClientConfig::builder_with_provider(Arc::clone(&client_provider))
                .with_safe_default_protocol_versions()
                .expect("seam test protocol versions")
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAll((*client_provider).clone())))
                .with_no_client_auth();
        let certs = pem_to_der(CERT_PEM);
        let key = rustls_pemfile::private_key(&mut KEY_PEM.as_bytes())
            .expect("seam test key parse")
            .expect("seam test key present");
        let server_config = rustls::ServerConfig::builder_with_provider(server_provider)
            .with_safe_default_protocol_versions()
            .expect("seam test protocol versions")
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .expect("seam test cert/key pair");

        let client = ClientConnection::new(
            Arc::new(client_config),
            ServerName::try_from("probe.local").expect("seam test server name"),
        )
        .expect("seam test client connection");
        let server =
            ServerConnection::new(Arc::new(server_config)).expect("seam test server connection");
        (client, server)
    }

    fn negotiated_group(
        conn_group: Option<&'static dyn rustls::crypto::SupportedKxGroup>,
    ) -> String {
        conn_group
            .map(|g| format!("{:?}", g.name()))
            .unwrap_or_else(|| "<none>".into())
    }

    fn child_mode() -> Option<String> {
        std::env::var(CHILD_ENV).ok()
    }

    /// Full libtest path of a test in this module: libtest drops the crate
    /// root that `module_path!()` carries, so strip it.
    fn test_path(name: &str) -> String {
        let module = module_path!();
        let module = module
            .split_once("::")
            .map_or(module, |(_crate, rest)| rest);
        format!("{module}::{name}")
    }

    /// Run `name` in a fresh `current_exe` child process with the semantics
    /// mode flag set. The child must run exactly one test.
    fn run_child(mode: &str, name: &str) {
        let exe = std::env::current_exe().expect("seam test binary path");
        let output = std::process::Command::new(exe)
            .args(["--exact", &test_path(name)])
            .env(CHILD_ENV, mode)
            .output()
            .expect("seam semantics child spawns");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "semantics child '{mode}' failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(
            stdout.contains("1 passed"),
            "semantics child '{mode}' ran no test (filter mismatch?)\nstdout:\n{stdout}"
        );
    }

    #[test]
    fn pq_handshake_negotiates_x25519mlkem768() {
        assert!(
            rustls::crypto::CryptoProvider::get_default().is_none(),
            "the test process must not have a provider installed before this handshake"
        );
        let p = crypto_provider();
        let (mut client, mut server) = pair_with_server_provider(Arc::clone(&p), p);
        pump(&mut client, &mut server);
        assert!(
            !client.is_handshaking(),
            "client handshake did not complete"
        );
        assert!(
            !server.is_handshaking(),
            "server handshake did not complete"
        );
        assert_eq!(
            negotiated_group(client.negotiated_key_exchange_group()),
            "X25519MLKEM768",
            "client must negotiate the hybrid post-quantum group"
        );
        assert_eq!(
            negotiated_group(server.negotiated_key_exchange_group()),
            "X25519MLKEM768",
            "server must negotiate the hybrid post-quantum group"
        );
        // The hardcoded name above documents the expected group; this ties
        // both peers to the seam provider's own preference list, so a
        // reordering of the provider defaults shows up as a failure here.
        let preferred = crypto_provider()
            .kx_groups
            .first()
            .map(|g| format!("{:?}", g.name()))
            .expect("seam provider preference list is non-empty");
        assert_eq!(
            negotiated_group(client.negotiated_key_exchange_group()),
            preferred,
            "client must negotiate the seam provider's first preferred group"
        );
        assert_eq!(
            negotiated_group(server.negotiated_key_exchange_group()),
            preferred,
            "server must negotiate the seam provider's first preferred group"
        );
    }

    #[test]
    fn classical_only_server_negotiates_x25519() {
        let mut classical = (*crypto_provider()).clone();
        classical.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
        let classical = Arc::new(classical);

        let (mut client, mut server) =
            pair_with_server_provider(crypto_provider(), Arc::clone(&classical));
        pump(&mut client, &mut server);
        assert!(
            !client.is_handshaking(),
            "client handshake did not complete"
        );
        assert!(
            !server.is_handshaking(),
            "server handshake did not complete"
        );
        assert_eq!(
            negotiated_group(client.negotiated_key_exchange_group()),
            "X25519",
            "client must fall back to the classical group"
        );
        assert_eq!(
            negotiated_group(server.negotiated_key_exchange_group()),
            "X25519",
            "server must fall back to the classical group"
        );
    }

    #[test]
    fn semantics_install_once_ok_then_err() {
        if let Some(mode) = child_mode() {
            assert_eq!(mode, "install-once");
            assert!(
                CryptoProvider::get_default().is_none(),
                "fresh child starts without a process provider"
            );
            assert!(
                install_process_default().is_ok(),
                "the seam must win the first install"
            );
            let winner = CryptoProvider::get_default().expect("install won");
            let rejected = install_process_default().expect_err("second install must fail");
            assert!(
                Arc::ptr_eq(&rejected, winner),
                "the error must carry the installed winner"
            );
            return;
        }
        run_child("install-once", "semantics_install_once_ok_then_err");
    }

    #[test]
    fn semantics_resolver_returns_installed_default() {
        if let Some(mode) = child_mode() {
            assert_eq!(mode, "resolver-after-install");
            install_process_default().expect("the seam wins the first install");
            let resolved = crypto_provider();
            let installed = CryptoProvider::get_default().expect("install won");
            assert!(
                Arc::ptr_eq(&resolved, installed),
                "the resolver must return the installed process default"
            );
            return;
        }
        run_child(
            "resolver-after-install",
            "semantics_resolver_returns_installed_default",
        );
    }

    #[test]
    fn semantics_resolver_without_install_leaves_default_unset() {
        if let Some(mode) = child_mode() {
            assert_eq!(mode, "resolver-before-install");
            let resolved = crypto_provider();
            assert!(
                resolved
                    .kx_groups
                    .iter()
                    .any(|g| format!("{:?}", g.name()) == "X25519MLKEM768"),
                "the resolver falls back to the aws-lc-rs default provider"
            );
            assert!(
                CryptoProvider::get_default().is_none(),
                "resolution must not install the provider it returns"
            );
            return;
        }
        run_child(
            "resolver-before-install",
            "semantics_resolver_without_install_leaves_default_unset",
        );
    }

    #[test]
    fn semantics_preinstalled_foreign_winner_is_not_replaced() {
        if let Some(mode) = child_mode() {
            assert_eq!(mode, "preinstall-winner");
            // A distinguishable provider installed before the seam is touched.
            let foreign = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            (*foreign)
                .clone()
                .install_default()
                .expect("the child installs the preinstalled provider");
            let reference = CryptoProvider::get_default().expect("preinstalled provider");

            let resolved = crypto_provider();
            assert!(
                Arc::ptr_eq(&resolved, reference),
                "the resolver must return the preinstalled winner"
            );
            let rejected =
                install_process_default().expect_err("the seam must not win the second install");
            assert!(
                Arc::ptr_eq(&rejected, reference),
                "the error must carry the preinstalled winner"
            );
            let still_installed = CryptoProvider::get_default().expect("process default still set");
            assert!(
                Arc::ptr_eq(still_installed, reference),
                "the preinstalled winner must never be replaced"
            );
            return;
        }
        run_child(
            "preinstall-winner",
            "semantics_preinstalled_foreign_winner_is_not_replaced",
        );
    }
}
