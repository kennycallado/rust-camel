# Design: lettre-rustsec-bump

## Context

Security-only dependency bump. `main` @ `9dfc77c12`, `Cargo.lock` pins
`lettre 0.11.25`; manifest requirement `0.11` already admits 0.11.26. bd
rc-k0hds. Worktree `/home/shared/rust-camel-worktrees/lettre-rustsec`, target
dir `/home/shared/tmp/lettre-rustsec/target` (20 G cap), `TMPDIR=/home/shared/tmp`.

## Probes / recon (2026-12-10, this worktree)

- `cargo update -p lettre --dry-run`: exactly two packages lock —
  `lettre 0.11.25 → 0.11.26`, `email-encoding 0.4.3 → 0.4.4` (required by
  lettre's own dependency range), 248 unchanged.
- Baseline `cargo audit`: vulnerabilities `RUSTSEC-2026-0665..0669`, all
  lettre 0.11.25; pre-existing unmaintained warnings (astral-tokio-tar,
  atomic-polyfill, bincode, chrono) unrelated and untouched.
- Spec sweep (both reachable specs): `openspec/specs/mail-component/spec.md`
  mentions lettre only as the TLS-resolution path (aws-lc-rs feature,
  ADR-0106 posture) and in header-validation scenarios;
  `openspec/specs/tls-provider-seam/spec.md` requires the disallowed-methods
  rule to name **both** provider namespaces (`spec.md:85-93`) — see decision 3.
  Neither spec pins a lettre version or a behavior this bump changes →
  `skip_specs: true` (validate passes with zero deltas).
- Upstream `v0.11.25...v0.11.26` (19 commits, 21 files; GitHub compare and
  the CHANGELOG "Upgrade notes" of 2026-12-09). Three deltas reach camel-mail:
  1. **Header values** (1f4431e): only TAB and printable ASCII are written raw
     now; other control bytes go out RFC 2047-encoded, for typed and raw
     headers alike. `validate_header_value` (src/headers.rs:51-67) admits
     0x01-0x08, 0x0B, 0x0C, 0x7F, so those are now encoded, not injected —
     closed-by-encoding, pinned by the wire test.
  2. **EHLO** (3ddb89d): extension keywords and AUTH mechanism names are
     matched case-insensitively (reaches `Tls::Required`,
     src/adapter/smtp.rs:158-159, and `.authentication(..)`,
     src/adapter/smtp.rs:172). It only accepts more servers; the fake server
     advertises uppercase (tests/support/fake_smtp.rs:199-201).
  3. **Addresses** (7f4e6db, 5d04b38, 5aecf2f, 9027107, 15fb55d): non-IP
     literals and invalid IDN are refused (reaches `parse_mailbox*`,
     src/adapter/smtp.rs:30-52) — fails closed. Address literals and IDN that
     `Address` accepts now parse in the mailbox header parser too (issue
     #1161); `allowedRecipients` still gates them, and a literal domain
     matches an exact entry only (`valid_domain`, src/fence.rs:19-26).
- Not reached: connection-URL strictness (`builder_dangerous` plus an
  explicit `Tls`, src/adapter/smtp.rs:138-165), the single-line command
  refusal (envelope addresses only), `FileTransport` (no `file-transport`
  feature), the `wasm32-unknown-unknown` panic gate (no wasm target), the
  `ring` deprecation (not a selected feature).
- Existing injection coverage in `crates/components/camel-mail`:
  - `validate_header_value` rejects CR, LF, NUL, >998 bytes; unit-tested per
    rule (`validate_header_value_rules`).
  - `crlf_injection_opens_no_connection` (tests/smtp_protocol.rs:204) covers
    CR/LF in a header **value** at component level (0 connections).
  - Recipient header CR/LF path: `fence::resolve_recipients` →
    `parse_mailbox_list` error → `MailError::RecipientFence("{name} is not a
    valid address list: …")` (src/fence.rs:117-118).
  - Header **name** CR/LF path: `valid_header_name` (src/message.rs:46-48,
    bytes restricted to 33..=126) → `HeaderValidation { reason: "invalid
    header name" }` (src/message.rs:227-232); branch untested today.

## Decisions

1. **Lock move only**: `cargo update -p lettre` (never a bare `cargo update`).
   Record resolved version + the two-package delta in the park report.
   Feature proof: after the lock move, check all seven selected features
   (`smtp-transport`, `pool`, `builder`, `hostname`, `tokio1-rustls`,
   `aws-lc-rs`, `webpki-roots`) in
   `~/.cargo/registry/src/…/lettre-0.11.26/Cargo.toml`; resolution success
   plus this read is the evidence. Stop-and-report on any rename/drop.
2. **Injection tests — exact plan** (all in `tests/smtp_protocol.rs`, fake
   SMTP server, assertion style: error names the header/branch, `connections
   == 0`). The first five are **camel-mail fence pins** (they also pass on
   0.11.25 because camel-mail rejects before lettre runs); the last is the
   **bump proof**:
   - reuse `crlf_injection_opens_no_connection` (CR/LF in header value);
   - `lf_injection_in_header_value_opens_no_connection`: `CamelMailSubject`
     = `hi\nBcc: evil@x.test` → rejected, 0 connections (fence pin);
   - `crlf_injection_in_envelope_recipient_opens_no_connection`:
     `CamelMailTo` = `a@corp.test\r\nRCPT TO:<evil@x.test>` with
     `allowedRecipients=@corp.test` → `RecipientFence` (address-list parse
     rejection), 0 connections (fence pin);
   - `lf_injection_in_envelope_recipient_opens_no_connection`: same input
     with bare `\n` (fence pin);
   - `crlf_in_x_header_name_opens_no_connection`: header name
     `X-Trace\r\nBcc: evil@x.test` → `HeaderValidation` "invalid header
     name", 0 connections (fence pin, closes the 0668 counterpart branch);
   - `control_char_in_header_value_is_not_raw_on_wire`: `CamelMailSubject`
     = `a\u{0B}Bcc: evil@x.test` — on 0.11.26 the send succeeds with the
     control byte RFC 2047-encoded; assert one connection, one DATA, and
     recorded DATA free of a raw `0x0B` byte and of clear `Bcc:` text (bump
     proof: distinguishes 0.11.26 from 0.11.25 behavior). If the send fails
     or a raw control byte is recorded, stop and report: tightening
     `validate_header_value` changes the class-A validation set that
     `mail-component` pins (spec.md:287-293) and is not in this change's
     risk budget.
3. **clippy.toml — keep the ring entry, add `allow-invalid = true`** (spec
   bless ruling). ADR-0106 (`docs/adr/0106-tls-provider-policy.md:149-153`)
   and the `tls-provider-seam` spec require the rule to name both provider
   namespaces; deleting the entry would weaken the tripwire and require an
   ADR amendment + spec delta, both out of bounds for this change. The entry
   becomes `{ path = "rustls::crypto::ring::default_provider", reason =
   "…", allow-invalid = true }`; the other two entries untouched. Evidence:
   `cargo clippy -p camel-component-mail --all-targets -- -D warnings`
   before (warning present, build green) and after (no warning, build green).
4. **Closure oracle** (bd rc-bxwea): after the lock move run
   `cargo test -p camel-cli --test feature_profiles`
   (`default_closure_matches_golden`); regenerate
   `crates/camel-cli/tests/fixtures/default-deptree.txt` only if it moves;
   say which lines changed. Expected: passes without regeneration
   (version-agnostic comparison).

## Risks / non-risks

- `email-encoding 0.4.4` is inside lettre's own declared dependency range —
  no third party moves (dry-run proves the two-package delta).
- If 0.11.26 had renamed a selected feature, resolution itself would fail —
  the registry-source check is the explicit evidence.
- No camel-mail source change: tests only (decision 2 stops and reports
  instead of tightening `validate_header_value`).

## Phases

Single phase — one coherent slice (lock + tests + config + oracle), no
`## Phase N` headings.
