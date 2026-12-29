# Design: file-path-race-adr

## Approach

This is a decision record, not a code change. Write one ADR, add one
cross-reference in ADR-0078, and add one pointer line in the camel-file
CONTEXT.

### ADR number and format

The highest ADR on main is `docs/adr/0108-user-defined-telemetry.md`. The new
file is `docs/adr/0109-file-path-race-accepted-residual.md`. `scripts/mdbook-adrs.py`
builds `adr/index.md` from the numbered files, so no index file needs an edit.
Sequential file numbering is the index. The format follows ADR-0108: header
bullets (Date, Status, Source, Amends, Cross-refs) then `## Context`,
`## Decision`, `## Consequences`.

`Status` is `Proposed` and flips to `Accepted` on owner or master merge to
main, as in ADR-0108. The mission does not merge.

### Governance citation

Mission order wording names "ADR-0076 governance". `docs/adr/0076-*.md` is URL
redaction, not governance. The docs-governance rule lives in `AGENTS.md`
`## DOCS GOVERNANCE` and is recorded by ADR-0078: accepted risks are
decisions, and decisions go to ADRs. ADR-0109 cites ADR-0078 and the
`AGENTS.md` governance rule, not ADR-0076.

### ADR-0109 content

- Header bullets: `Date`, `Status` (`Proposed`), `Source` (bd `rc-ih9so`,
  alert #11, ruling item 9, OpenSpec change `file-path-race-adr`), `Extends:
  ADR-0078 (does not supersede)`, `Amends: none`, `Cross-refs` (ADR-0078,
  ADR-0032), and a `Governance mapping` bullet that explains why the record
  cites `AGENTS.md ## DOCS GOVERNANCE` and ADR-0078 instead of ADR-0076
  (ADR-0076 is URL redaction; the mission wording misnames it).
- Context: alert #11 and ruling item 9; the settled escapes `rc-0ks57`
  (producer nearest-existing-ancestor confinement) and `rc-74n5d` (consumer
  `O_NOFOLLOW` active open and strict move-target validation).
- Decision 1: the residual concurrent-symlink race exists in these windows:
  - producer writes: the validation to open/rename windows. This includes the
    `Override` and `TryRename` temp-create plus atomic rename path, and the
    `Fail`, `Append`, and done-file direct opens;
  - consumer active-file open: scan to open (an intermediate directory
    swapped in between scan and open), and the same window before the
    `delete`, read-lock rename, or `move` source rename in `poll_logic.rs`;
  - consumer move target: `prepare_move_target` calls `validate_move_target`
    before and after `create_dir_all`; the post-validation to rename window
    reaches `finalize_locked_file`.
  Post-create re-verification rejects any symlink that is present when the
  check runs. It cannot catch a symlinked intermediate directory swapped in
  after that check and before the open, temp-create, or rename. Directories
  created during the race may also remain. On Unix, `O_NOFOLLOW` protects the
  last path component only; non-Unix platforms fall back to a plain open.
- Decision 2: threat model. ADR-0109 classifies a local writer inside the
  configured base as trusted operator configuration, consistent with the
  ADR-0032 principle. ADR-0032 itself classifies exchange data, not
  filesystem authors. The untrusted input is route and message data
  (`CamelFileName`, `doneFileName` substitution), which the validators bound
  lexically and structurally.
- Decision 3: accept the residual risk. Rationale: the confinement closes all
  deterministic escapes; the residual requires a writer inside the base and a
  precise race. Residual exposure: re-verification rejects a symlink present
  at check time, but a symlinked intermediate directory swapped in after the
  check can still send a producer file write, an active-file open, or a
  consumer rename outside the base. On Unix, the last path component stays
  protected by `O_NOFOLLOW` for the `Fail`, `Append`, and done-file opens, the
  atomic-write temp open, and the consumer active-file open. Directories
  created during the race may remain. This covers more than directories: file
  content or a consumed file can end up outside the base.
- Decision 4: clean-up path. Descriptor-relative confinement (`openat2`
  `RESOLVE_BENEATH` or `cap-std`) for producer and consumer is P4 backlog
  `rc-5izks`. Deployments that cannot keep untrusted parties from creating
  symlinks or directories inside a configured base need `rc-5izks`. This ADR
  adds no mitigation and reopens no decision.
- Consequences: operator requirement. No untrusted party may create symlinks
  or directories inside a configured base. This applies to shared inboxes and
  SFTP drops. No code work follows; reopening requires a superseding ADR.

### Cross-references

- ADR-0078: add one header bullet `- Extended by: [ADR-0109](0109-file-path-race-accepted-residual.md)`.
  Do not add a numbered item, because the "five items" text must stay true.
- `crates/components/camel-file/CONTEXT.md`: add one continuation line after
  line 36 (`  (canonicalized normally).`) of the producer `fileExist` bullet:
  `  See ADR-0109 for the accepted-residual record.` Add no other change.

### Gates and skip_specs

`.openspec.yaml` sets `skip_specs: true` and a concrete reason. Run
`openspec validate file-path-race-adr --type change --strict --json` and
`openspec validate file-path-race-adr --type change --json`.

Commit at the merge gate: `docs(adr): record file-path race residual` with
trailer `Bd: rc-ih9so`.

No Rust source changes, but `gates-local.sh` runs its full registry (fmt,
workspace clippy, every xtask lint, schema-check, doc-build) and selects the
`camel-component-file` lane because `CONTEXT.md` sits inside that crate. Run
`cd docs && mdbook test`, plus `cargo xtask lint-doc-links`,
`cargo xtask lint-context-citations`, `cargo xtask lint-ignore`, and
`bash scripts/gates-local.sh`. Record the real exit code of every gate the
sweep runs, and record the `camel-component-file` lane as run. Limit N/A to
the registry default skips (`lint-commits`, `doc-guide-test` covered by the
separate mdbook test, `cargo-audit`, `audit`, `lint-bridge-releases`), docker
lanes (none for camel-file), and standalone cargo build/test outside the
sweep. Check disk free against the 15 GiB floor before workspace clippy, and
note that the two `durable=true` lib tests skip on ntfs3 when
`TMPDIR=/home/shared/tmp`.

## Affected crates

- `camel-component-file`: `CONTEXT.md` pointer only.

## Architecture boundaries

No Runtime, DSL, Component, Service, Language, or Function contract change.
This ADR records an accepted residual under ADR-0078 and ADR-0032.

## Alternatives considered

- Option (b), descriptor-relative confinement now: rejected by the owner
  ruling; stays P4 `rc-5izks`.
- A spec delta: rejected; there is no requirement change. `skip_specs: true`
  records the absence.
