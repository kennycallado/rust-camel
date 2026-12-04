# Tasks: cli-positioning

Single phase, one task (design.md `## Phases`: "One task block"). All paths
repo-relative to the worktree root. Build profile everywhere is the declared
camel-cli lane: `--no-default-features --features flavor-regular,exec`, with
`CARGO_TARGET_DIR=/home/shared/tmp/cli-positioning/target`.

## camel-cli + metadata

### Task 1.1: Remove "Apache Camel in Rust" claims from shipped surface; regenerate help excerpt; add positioning regression test

**Files:**
- `crates/camel-cli/tests/help_positioning_test.rs` (new)
- `crates/camel-cli/Cargo.toml` (modified, line 7 only)
- `crates/camel-cli/src/main.rs` (modified, line 38 only)
- `crates/camel-cli/README.md` (modified: line 3 tagline + the `camel new` excerpt block body)
- `crates/platforms/camel-platform-kubernetes/Cargo.toml` (modified, line 7 only)
- `README.md` (root, modified: one inserted paragraph line)

**Steps:**

1. Write `crates/camel-cli/tests/help_positioning_test.rs` with EXACTLY the
   test in the Tests block below (module doc comment included). Do not add
   other tests.
2. RED-BEFORE run (strings still unfixed):
   `CARGO_TARGET_DIR=/home/shared/tmp/cli-positioning/target cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test help_positioning_test`
   → must FAIL on the `rust-camel` / `Apache Camel` assertions. Save the
   full output to `/home/shared/tmp/cli-positioning/evidence/red-before.txt`.
   If it passes, STOP and report `red-before-violation` — the regression
   property is broken.
3. Edit `crates/camel-cli/Cargo.toml:7` →
   `description = "Command-line interface for the rust-camel runtime"` (no
   trailing period inside the TOML string).
4. Edit `crates/camel-cli/src/main.rs:38` →
   `about = "Command-line interface for the rust-camel runtime"` (no period;
   it is a clap attribute).
5. Edit `crates/camel-cli/README.md:3` →
   `Command-line interface for the rust-camel runtime.` (with period — prose
   tagline).
6. GREEN run: re-run the exact test command from step 2 → must PASS. Save
   output to `/home/shared/tmp/cli-positioning/evidence/green-after.txt`.
7. Regenerate the README `camel new` excerpt from the real binary — no
   hand-editing:
   a. `CARGO_TARGET_DIR=/home/shared/tmp/cli-positioning/target cargo build -p camel-cli --no-default-features --features flavor-regular,exec`
   b. Run `/home/shared/tmp/cli-positioning/target/debug/camel new --help`
      (the lane-profile binary, NOT a bare `camel`).
   c. In `crates/camel-cli/README.md`, find the `## \`camel new\`` section
      and its first fenced block. Replace the fenced block's BODY (everything
      between the opening ` ```bash ` fence line and the closing ` ``` ` line)
      with the verbatim stdout of that command. The fence markers stay. The
      duplicated tagline line disappears with the old body — verify the
      string `Command-line interface for` no longer occurs inside the fence.
      Do not touch the `### Examples` section or anything else.
8. Edit `crates/platforms/camel-platform-kubernetes/Cargo.toml:7` →
   `description = "Kubernetes platform integration for rust-camel"`.
9. Edit root `README.md`: insert ONE new paragraph line, as its own
   paragraph (blank line before and after), physically ONE line (no
   wrapping — `grep -cF` is line-based), between the status blockquote
   (`> **Status:** …` / `> Requires …`) and the `---` that closes the intro:
   `rust-camel is an independent project; Apache Camel is a trademark of the Apache Software Foundation, and this project is not affiliated with or endorsed by the ASF.`
   No heading. Nothing else in the root README changes.
10. Run `cargo fmt --check --all` and
    `CARGO_TARGET_DIR=/home/shared/tmp/cli-positioning/target cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings`; fix any findings in the touched files only.

**Tests:**

- `help_and_metadata_do_not_claim_apache_camel`: setup = none (binary
  provided by the test harness via `CARGO_BIN_EXE_camel`; 26 existing tests
  in this crate use the same mechanism) → action = run `camel --help` as a
  subprocess → assert, in this order, each `assert!` printing the offending
  text:
  1. `output.status.success()` (print stderr on failure)
  2. `String::from_utf8_lossy(&output.stdout)` contains `rust-camel`
  3. same stdout does not contain `Apache Camel in Rust`
  4. `env!("CARGO_PKG_DESCRIPTION")` contains `rust-camel`
  5. `env!("CARGO_PKG_DESCRIPTION")` does not contain `Apache Camel`
  Command:
  `CARGO_TARGET_DIR=/home/shared/tmp/cli-positioning/target cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test help_positioning_test`
  Expected: FAIL before steps 3–5 (red on unmodified main, by construction —
  see `probe-help-output.md`), PASS after.

  Exact test source:

  ```rust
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
  ```

**Acceptance:**

- Step 2 red run FAILS (evidence file exists), step 6 green run PASSES
  (evidence file exists) — same test command, same profile.
- `CARGO_TARGET_DIR=/home/shared/tmp/cli-positioning/target cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast` exits 0.
- `git grep -n 'Apache Camel' -- crates/camel-cli crates/platforms/camel-platform-kubernetes/Cargo.toml` prints nothing.
- `git grep -c 'rust-camel' -- crates/platforms/camel-platform-kubernetes/Cargo.toml` prints `1` (positive half of the k8s description criterion).
- Excerpt byte-identity (exit 0):
  `diff <(/home/shared/tmp/cli-positioning/target/debug/camel new --help) <(awk '/^## \`camel new\`/{f=1} f && /^```bash$/{g=1; next} g && /^```$/{exit} g' crates/camel-cli/README.md)`
- `grep -cF 'rust-camel is an independent project; Apache Camel is a trademark of the Apache Software Foundation, and this project is not affiliated with or endorsed by the ASF.' README.md` prints `1`; `grep -ci official README.md` prints `0`.
- `cargo fmt --check --all` exits 0; the clippy command from step 10 exits 0.
- Out-of-scope untouched: `git status --porcelain --untracked-files=all`
  (from the worktree root, before any staging) lists exactly six entries:
  five ` M` rows — `README.md`, `crates/camel-cli/Cargo.toml`,
  `crates/camel-cli/README.md`, `crates/camel-cli/src/main.rs`,
  `crates/platforms/camel-platform-kubernetes/Cargo.toml` — plus
  `?? crates/camel-cli/tests/help_positioning_test.rs` (kubernetes
  README/lib.rs, other crates, docs/audits, openspec/specs unmodified).

- [x] 1.1
