# ADR-0109: File-path race accepted residual

- Date: 2026-12-29
- Status: Proposed (2026-12-29). Flips to Accepted on owner or master merge to main.
- Source: bd rc-ih9so, GitHub AI Scan alert #11 (low, CWE-367), e_opus ruling 2026-12-28 item 9, OpenSpec change file-path-race-adr.
- Extends: ADR-0078 (does not supersede)
- Amends: none
- Cross-refs: [ADR-0078](0078-security-accepted-residual-limitations.md), [ADR-0032](0032-exchange-data-trust-boundary.md)
- Governance mapping: this record cites `AGENTS.md ## DOCS GOVERNANCE` and ADR-0078 (accepted risks are decisions) instead of ADR-0076. ADR-0076 covers URL redaction, and the mission wording misnames it.

## Context

GitHub AI Scan alert #11 reports a low-severity file-path race (CWE-367). The e_opus ruling of 2026-12-28 item 9 decides the response. This record follows bd rc-ih9so and the OpenSpec change `file-path-race-adr`.

Two fixes already landed (`rc-0ks57`, `rc-74n5d`) and closed the deterministic escapes. `rc-0ks57` rejects any symlinked component below the base and checks containment against the canonicalized nearest existing ancestor for producer writes. `rc-74n5d` adds an `O_NOFOLLOW` active-file open and strict move-target validation on the consumer side.

Residual concurrent-symlink windows remain. This ADR records them as accepted residual risk under [ADR-0078](0078-security-accepted-residual-limitations.md).

## Decision

### 1. Residual concurrent-symlink race windows

A concurrent writer can swap a symlink between the validation check and the file operation. These windows remain open:

- Producer writes: the gap between validation and the `autoCreate` mkdir, open, or rename. This includes the `Override` and `TryRename` path (temp-create plus atomic rename). It also includes the `Fail`, `Append`, and done-file direct opens.
- Consumer active-file open: the gap between scan and open, where an intermediate directory can change. The same gap precedes the delete, read-lock rename, or move source rename in `poll_logic.rs`.
- Consumer move target: `prepare_move_target` calls `validate_move_target` before and after `create_dir_all`. The gap from post-validation to rename reaches `finalize_locked_file`.

Post-create re-verification rejects a symlink that is present at check time. It cannot catch a symlink swapped in after the check and before the open, temp-create, or rename. A swapped symlink can send a file write, an active-file open, or a rename outside the base. Directories can also be created outside the base during the race, and created directories may remain. On Unix, `O_NOFOLLOW` protects only the last path component. It applies to the `Fail`, `Append`, and done-file opens, the atomic-write temp open, and the consumer active-file open. Non-Unix platforms fall back to a plain open.

### 2. Threat model

ADR-0109 classifies a local writer inside the configured base as trusted operator configuration. This matches the [ADR-0032](0032-exchange-data-trust-boundary.md) principle. ADR-0032 itself classifies exchange data, not filesystem authors. The untrusted input is route and message data (`CamelFileName`, `doneFileName` substitution). The validators bound that input lexically and structurally.

### 3. Accepted residual rationale and exposure

The confinement closes every deterministic escape. The residual needs a writer inside the base and a precise race. Section 1 lists the remaining windows. The accepted exposure is that file content or a consumed file can end up outside the base. A consumer can also read a file outside the base into an exchange, or delete a file outside the base.

### 4. Clean-up path

Descriptor-relative confinement for producer and consumer is tracked as P4 `rc-5izks`. The options are `openat2` with `RESOLVE_BENEATH`, or `cap-std`. Deployments that cannot keep untrusted parties from creating symlinks or directories inside a configured base need `rc-5izks`. This ADR adds no mitigation and reopens no decision.

## Consequences

- Operators must keep untrusted parties from creating symlinks or directories inside a configured base. This covers shared inboxes and SFTP drops.
- No mitigation work follows from this ADR.
- Reopening this decision requires a superseding ADR.
