# Proposal: lettre-rustsec-bump

## Why

`cargo audit` (advisory DB 2026-12-10) exits non-zero on `main` with **five
vulnerabilities, all `lettre 0.11.25`**, solution `>=0.11.26`:

- `RUSTSEC-2026-0669` — CR/LF in SMTP command arguments → SMTP command injection
- `RUSTSEC-2026-0668` — CR/LF in custom header names → header injection
- `RUSTSEC-2026-0667` — predictable MIME boundaries on `wasm32-unknown-unknown` → MIME part injection
- `RUSTSEC-2026-0666` — quadratic line-ending conversion → denial of service
  (fix lands via lettre's own dependency `email-encoding` 0.4.4)
- `RUSTSEC-2026-0665` — path traversal in `FileTransport::read`

The workspace manifest already admits the fix
(`lettre = { version = "0.11", ... }`, `Cargo.toml:227`); only the lockfile
must move. Bd: **rc-k0hds** (p1 bug, discovered-from rc-nzz4t / mission 699).

Same-pass cleanup from the same ticket: the `clippy.toml` disallowed-methods
entry `rustls::crypto::ring::default_provider` is dead config after mission
698 removed every ring call site — clippy emits an unreachable-config warning.
Per spec-bless ruling: the entry is **kept** (ADR-0106 §"both default_provider
functions" and the `tls-provider-seam` spec require the rule to name ring) and
gains `allow-invalid = true`, which silences the warning while keeping the
tripwire if ring ever returns. No ADR or spec is edited.

## What Changes

- Lockfile: `cargo update -p lettre` → 0.11.26; its own dependency
  `email-encoding` moves 0.4.3 → 0.4.4 (required by lettre's own dependency
  range). Nothing else moves (verified by `cargo update -p lettre --dry-run`).
- Component-level injection pins in `crates/components/camel-mail`
  (tests/smtp_protocol.rs): reuse `crlf_injection_opens_no_connection` and add
  five named tests — bare-LF header value, CR/LF and bare-LF in an envelope
  argument (recipient path), CR/LF in an X-header **name**, and a wire-level
  control-char bump proof. Details and error mechanisms in design.md.
- `clippy.toml`: the ring disallowed-methods entry gains `allow-invalid =
  true`; the other two entries untouched.

Explicitly excluded: TLS provider posture, STARTTLS defaults, seam usage
(ADR-0106), any other dependency family, `.github/`, `flake.nix`, ADRs, specs.

## Acceptance criteria

- `Cargo.lock` resolves exactly `lettre 0.11.26` + `email-encoding 0.4.4`; no
  other package moves vs the dry-run delta.
- All seven workspace-selected lettre features exist in 0.11.26's feature
  table (checked in the downloaded registry source after the lock move);
  stop-and-report if any is renamed or dropped.
- `cargo audit` exits 0 with the five RUSTSEC-2026-066x IDs gone
  (pre-existing `rsa` exemption in `.cargo/audit.toml` untouched).
- The five fence-pin injection tests (one reused, four new) each fail the
  send with `connections == 0`; the wire-proof
  `control_char_in_header_value_is_not_raw_on_wire` sends once and its
  recorded DATA holds no raw `0x0B` byte and no clear `Bcc:` text.
- clippy with `-D warnings` is green before and after the `clippy.toml` edit;
  the unreachable-config warning is gone after.
- `cargo test -p camel-component-mail` and
  `cargo test -p camel-cli --test feature_profiles` (`default_closure_matches_golden`)
  pass without fixture regeneration (deptree comparison is version-agnostic).
- Specs untouched (`skip_specs: true`): the spec sweep covers both
  `mail-component` and `tls-provider-seam` (the crates/specs the change can
  reach); neither pins a lettre version or a behavior this bump changes.

## Risk budget

Acceptable: the two-package lock move, the new component tests, the one-entry
`allow-invalid` annotation. Out of bounds: feature renames without explicit
stop-and-report, unrelated lock churn, mail TLS behavior changes, ADR/spec
edits.
