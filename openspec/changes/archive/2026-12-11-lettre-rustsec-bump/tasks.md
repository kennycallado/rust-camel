# Tasks: lettre-rustsec-bump

Single phase (design.md ## Phases). Order matters and is explicit for
dispatch: **1.1 → 1.2 → 1.3 → 1.4** (1.1 moves the lock the wire-proof in
1.2 depends on; 1.3 must hold `Cargo.lock` and
`crates/components/camel-mail/tests/**` constant across both clippy
captures; 1.4 tests the integrated result of all three).

## Cargo.lock + mail component

### Task 1.1: Move the lock to lettre 0.11.26 and prove the delta

**Files:**
- `Cargo.lock` (modified)

**Steps:**
1. In the worktree, with `export CARGO_TARGET_DIR=/home/shared/tmp/lettre-rustsec/target TMPDIR=/home/shared/tmp`, run `cargo update -p lettre --dry-run 2>&1` and confirm the COMBINED stdout+stderr (the `Updating …` lines go to stderr) lists exactly: `Updating email-encoding v0.4.3 -> v0.4.4`, `Updating lettre v0.11.25 -> v0.11.26`; the command must exit 0. If anything else appears, STOP and report `lock-delta-drift: <list>`.
2. Run `cargo update -p lettre` (no `--dry-run`, never a bare `cargo update`), then `git diff Cargo.lock` and confirm the diff touches ONLY the `lettre` and `email-encoding` package blocks (version lines and their checksums) — this rules out unrelated lock churn that the two version greps cannot see. If any other package block changed, STOP and report `lock-diff-drift: <list>`. Then run `cargo fetch` so the 0.11.26 source is downloaded and unpacked into `registry/src/` (update alone does not unpack it).
3. Confirm `grep -A1 '^name = "lettre"' Cargo.lock` shows `version = "0.11.26"` and `grep -A1 '^name = "email-encoding"' Cargo.lock` shows `version = "0.4.4"`.
4. Feature proof: read `~/.cargo/registry/src/*/lettre-0.11.26/Cargo.toml` (present after `cargo fetch`) and confirm all seven workspace-selected features exist — `smtp-transport`, `pool`, `builder`, `hostname`, `tokio1-rustls`, `aws-lc-rs`, `webpki-roots`. Note: `hostname` is an implicit feature (optional dependency `hostname = { version = "0.4", optional = true }` absent from the `[features]` table — that is its definition in 0.11.25 too); do NOT report it as dropped. If any other selected feature is genuinely renamed or dropped, STOP and report `feature-renamed: <feature>` without inventing a replacement.
5. Run `cargo audit`; record the exit code (must be 0) and confirm all five IDs RUSTSEC-2026-0665, -0666, -0667, -0668, -0669 are absent from stdout. The pre-existing `rsa` exemption in `.cargo/audit.toml` and the unmaintained warnings (astral-tokio-tar, atomic-polyfill, bincode, chrono) stay untouched.

**Tests:** (executable verification — no new Rust tests in this task)
- `lock-delta`: `cargo update -p lettre --dry-run` → exactly the two updates above, 248 unchanged.
- `feature-table`: registry source `lettre-0.11.26/Cargo.toml` declares or implicitly provides all seven selected features.
- `audit-clears`: `cargo audit` → exit 0, zero RUSTSEC-2026-066x lines.

**Acceptance:**
- `Cargo.lock` resolves exactly lettre 0.11.26 + email-encoding 0.4.4, no third package moved vs the dry-run delta.
- `cargo audit` exits 0 with the five IDs gone.
- Feature check result recorded in the task report (all seven present).

- [x] 1.1

### Task 1.2: Component-level injection pins + wire-proof in camel-mail

**Files:**
- `crates/components/camel-mail/tests/smtp_protocol.rs` (modified)

**Steps:**
1. Read the existing helpers in `tests/smtp_protocol.rs` (`ex`, `run`, `start`, `uri`, `send`, `producer_for`) and the reused test `crlf_injection_opens_no_connection` (line ~204). Follow its assertion style: error text names the header, then `assert_eq!(server.recording().connections, 0)`.
2. Add `lf_injection_in_header_value_opens_no_connection`: exchange with `CamelMailSubject` = `hi\nBcc: evil@x.test` → `run("", e)` → expect_err, error text contains `CamelMailSubject`, `connections == 0`.
3. Add `crlf_injection_in_envelope_recipient_opens_no_connection`: exchange with `CamelMailTo` = `a@corp.test\r\nRCPT TO:<evil@x.test>`, endpoint `run("&allowedRecipients=@corp.test", e)` → expect_err, error text contains `not a valid address list` (the `MailError::RecipientFence` variant from `src/fence.rs:117-118`; its Display renders `recipient fence rejected the exchange: …`, so do NOT assert the literal variant name), `connections == 0`.
4. Add `lf_injection_in_envelope_recipient_opens_no_connection`: same as step 3 with bare `\n` instead of `\r\n`, same assertions.
5. Add `crlf_in_x_header_name_opens_no_connection`: exchange with header NAME `X-Trace\r\nBcc: evil@x.test` (any string value) → expect_err, error text contains `invalid header name` (`MailError::HeaderValidation` from `src/message.rs:227-232`; `camel-api` `set_header` accepts CR/LF in names so the input can be built), `connections == 0`.
6. Add `control_char_in_header_value_is_not_raw_on_wire`: exchange with `CamelMailSubject` = `a\u{0B}Bcc: evil@x.test` → `run("", e)` → expect sent OK; assert exactly one connection and one DATA in `server.recording()`, `data` contains no `0x0B` byte and no clear `Bcc:` text (lettre 0.11.26 RFC 2047-encodes it). The fake server records DATA with only `trim_end_matches(['\r','\n'])` (`tests/support/fake_smtp.rs:265-274`), so a raw byte would be visible. If the send FAILS or a raw control byte is recorded, STOP and report `wire-proof-failed: <what happened>` — do NOT tighten `validate_header_value` (out of risk budget, changes the spec-pinned class-A validation set).
7. Run `cargo fmt --check` and `cargo clippy -p camel-component-mail --all-targets -- -D warnings`; fix findings.

**Tests:**
- `lf_injection_in_header_value_opens_no_connection`: subject with bare LF → rejected, 0 connections.
- `crlf_injection_in_envelope_recipient_opens_no_connection`: recipient with CR/LF → `not a valid address list` rejection, 0 connections.
- `lf_injection_in_envelope_recipient_opens_no_connection`: recipient with bare LF → `not a valid address list` rejection, 0 connections.
- `crlf_in_x_header_name_opens_no_connection`: X-header name with CR/LF → `invalid header name`, 0 connections.
- `control_char_in_header_value_is_not_raw_on_wire`: 0x0B in subject → sent once, DATA encoded (no raw 0x0B, no clear Bcc:).
- Reused: `crlf_injection_opens_no_connection` still passes unchanged.

**Acceptance:**
- `cargo test -p camel-component-mail` exits 0 (whole lane, not just --lib).
- The six tests above are all present and passing; no other test modified.
- No source file under `src/` changed in this task.

- [x] 1.2

### Task 1.3: Dead-config warning: allow-invalid on the ring clippy entry

**Files:**
- `clippy.toml` (modified)

**Steps:**
1. BEFORE any edit: run `cargo clippy -p camel-component-mail --all-targets -- -D warnings` (env vars from Task 1.1 step 1) and capture stdout/stderr verbatim — it must exit 0 with the unreachable-config warning naming `rustls::crypto::ring::default_provider`. Record the exact warning line (expected shape: "does not refer to a reachable function/symbol"); this is the "before" evidence. If `-D warnings` FAILS here for an unrelated pre-existing reason, STOP and report `clippy-before-red: <output>`.
2. In the root `clippy.toml` `disallowed-methods` array, change ONLY the ring entry to `{ path = "rustls::crypto::ring::default_provider", reason = "the seam is the only sanctioned provider constructor/installer (ADR-0106 section 3)", allow-invalid = true }`. Keep `rustls::crypto::CryptoProvider::install_default` and `rustls::crypto::aws_lc_rs::default_provider` entries byte-identical; keep the `large-error-threshold` line untouched.
3. AFTER: re-run the same clippy command — must exit 0 with NO unreachable-config warning for the ring path (the other disallowed entries may still lint normally). Record the "after" output.
4. Tripwire sanity: confirm both kept entries still appear in the file and that `git diff clippy.toml` touches only the ring entry's object.

**Tests:**
- `clippy-before`: command exits 0, stderr/stdout contains the unreachable-config warning naming `rustls::crypto::ring::default_provider`.
- `clippy-after`: same command exits 0, warning gone, no new warnings.

**Acceptance:**
- `cargo clippy -p camel-component-mail --all-targets -- -D warnings` exits 0 before AND after; warning present before, absent after.
- `git diff clippy.toml` shows only the ring entry gaining `allow-invalid = true`.

- [x] 1.3

### Task 1.4: Closure oracle: feature_profiles + deptree fixture

**Files:**
- `crates/camel-cli/tests/fixtures/default-deptree.txt` (modified — ONLY if it moves)

**Steps:**
1. Run `cargo test -p camel-cli --test feature_profiles` (env vars from Task 1.1 step 1). The oracle test is `default_closure_matches_golden` (`crates/camel-cli/tests/feature_profiles.rs:277`).
2. If it passes without regeneration: record "fixture did not move" (expected — the golden comparison is version-agnostic and upstream manifests add no dependency edge). Do NOT touch the fixture.
3. Only if it fails on the fixture: the golden comparison canonicalizes ` vX.Y.Z` to ` v*` (`crates/camel-cli/tests/feature_profiles.rs:286-299`), so a version-only bump CANNOT trip it — a mismatch means something else moved. Do NOT regenerate from the pre-bump base commit. Record the fixture diff, identify what moved, and STOP with `oracle-drift: <explanation>` unless the drift is confirmed in-scope for this change; only then regenerate the golden against the UPDATED lock per the header-documented command in `crates/camel-cli/tests/feature_profiles.rs:10-19` (`CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev --prefix none --locked | sed -E 's| \(/[^)]*\)||g; s| \(\*\)||g; s| \[\*\]||g' | LC_ALL=C sort -u > crates/camel-cli/tests/fixtures/default-deptree.txt` — do NOT use `cargo insta accept`, camel-cli has no insta), re-run the test, record which lines changed, and also run the camel-cli component lane row: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast` (camel-cli becomes a touched crate when its fixture moves).
4. Run `cargo fmt --check` on the workspace and `cargo clippy -p camel-component-mail --all-targets -- -D warnings` once more as a final touched-crate gate.

**Tests:**
- `default_closure_matches_golden`: `cargo test -p camel-cli --test feature_profiles` → exit 0, fixture unchanged (or regenerated with only lettre/email-encoding lines changed and recorded).

**Acceptance:**
- `cargo test -p camel-cli --test feature_profiles` exits 0.
- Fixture state recorded: "did not move" or the exact changed lines.
- `cargo fmt --check --all` exits 0.

- [x] 1.4
