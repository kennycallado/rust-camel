# Tasks: xml-bridge-dead-native-image-config

<!-- Single-phase change: no `## Phase N` headings. Blessed spec:
     .bless.json sha256:fc65ce50e0eb1dc49614c2aeef4a2c782f38e5498c65f802e799a5690ef6af06 -->

## bridges/xml resources

### Task 1.1: Delete the two dead META-INF/native-image config files

**Files:**
- `bridges/xml/src/main/resources/META-INF/native-image/resource-config.json` (deleted)
- `bridges/xml/src/main/resources/META-INF/native-image/reflect-config.json` (deleted)

**Steps:**
1. From the worktree root, remove both tracked files with
   `git rm bridges/xml/src/main/resources/META-INF/native-image/resource-config.json bridges/xml/src/main/resources/META-INF/native-image/reflect-config.json`
   (the empty `META-INF/native-image/` directory disappears with the files —
   git does not track directories; confirm with `ls`).
2. Do NOT touch anything else: no Java source, no `build.gradle.kts`, no
   `build-native.sh`, no `native-build-args.env`, no `application.yml`, no
   other bridge's files, no `docs/**`. The `application.yml:52-55` comment and
   the `NativeImageReflectionRegistrations.java:13-15` javadoc stay as-is —
   they are the two registration-site pointers the blessed design keeps.
3. Commit the deletion alone: `git commit -m "chore(xml-bridge): delete dead META-INF/native-image config"`.

**Tests:** (executable verification — command + exact expected output)
- `native_image_dir_absent`: setup — deletion committed; action — check the
  directory; command `test ! -e bridges/xml/src/main/resources/META-INF/native-image && echo ABSENT`;
  expected — stdout `ABSENT`, exit 0.
- `diff_scope_exact`: setup — the deletion commit exists; action — diff the
  deletion commit against its parent;
  command `git show --name-status --format= HEAD`; expected — exactly two
  lines: `D	bridges/xml/src/main/resources/META-INF/native-image/reflect-config.json`
  and `D	bridges/xml/src/main/resources/META-INF/native-image/resource-config.json`
  and nothing else (openspec artifacts are committed separately by the apply
  driver, never by the worker — see Task 1.2 step 4).

**Acceptance:**
- Both file paths no longer exist on disk and `git status --short` is clean
  after the commit.
- `git show --name-status --format= HEAD` lists exactly the two `D` entries
  above — zero other paths.
- `test ! -e bridges/xml/src/main/resources/META-INF/native-image` exits 0.

- [x] 1.1

### Task 1.2: Post-deletion verification sweep (scope + validate + references)

**Files:**
- none (verification only; no file is created or modified — findings go in the
  task report, not the repo)

**Steps:**
1. Scope assertion vs mission constraints: run
   `git diff --name-status 455eeb2fe...HEAD -- bridges/`
   and confirm the only bridge-side change is the pair of `D` entries from
   Task 1.1 (`bridges/xml/src/main/resources/META-INF/native-image/{reflect,resource}-config.json`).
2. No-dangling-source assertion: run
   `grep -rn "META-INF/native-image" bridges/xml/build.gradle.kts bridges/xml/build-native.sh bridges/xml/native-build-args.env bridges/xml/gradle.properties bridges/xml/settings.gradle.kts`
   — expected: no matches, grep exit 1; and run
   `grep -rnE "reflect-config|resource-config|META-INF/native-image" bridges/xml/src/main/java bridges/xml/src/main/resources/application.yml`
   — expected: exactly two matches, both blessed pointer sites and neither a
   live config reference:
   `bridges/xml/src/main/java/org/rustcamel/xmlbridge/NativeImageReflectionRegistrations.java:14`
   (javadoc: "Quarkus ignores the application's own reflect-config.json") and
   `bridges/xml/src/main/resources/application.yml:53` (resource-pointer
   comment). Any third match fails the check.
3. Validate the change: run
   `openspec validate xml-bridge-dead-native-image-config --type change --json`
   — expected JSON contains `"failed": 0` and the only note is the
   `skip_specs` INFO.
4. Artifact ownership (worker constraint): openspec artifacts (`tasks.md`,
   `.bless.json`, later `.review.json`) are committed by the apply driver at
   stage boundaries — the plan-bless commit lands BEFORE Task 1.1 is
   dispatched, so the tree is clean and every containment check below sees
   tracked files. Workers must NOT create, commit, or modify anything under
   `openspec/`.

**Tests:** (executable verification — command + exact expected outcome)
- `bridge_diff_scope`: setup — Tasks 1.1 committed; action — diff bridges/
  against the mission base; command
  `git diff --name-status 455eeb2fe...HEAD -- bridges/`; expected — exactly
  the two `D` lines of Task 1.1, nothing else (no `M`, no `A` under bridges/).
- `no_dangling_references`: setup — Tasks 1.1 committed; action — run the
  Step 2 source grep
  (`grep -rnE "reflect-config|resource-config|META-INF/native-image" bridges/xml/src/main/java bridges/xml/src/main/resources/application.yml`);
  expected — exactly the two pointer-site lines
  (`NativeImageReflectionRegistrations.java:14`, `application.yml:53`), exit 0.
- `build_files_clean`: setup — same; action — grep the five build files for
  `META-INF/native-image`; command as in Step 2; expected — grep exit 1 (no
  matches).
- `validate_change`: setup — same; action — run the validate command from
  Step 3 inside the worktree; expected — `"failed": 0`, `"passed": 1` for
  type `change`.

**Acceptance:**
- All verification commands above return the exact expected outcomes.
- No file outside `bridges/xml/src/main/resources/META-INF/native-image/` and
  `openspec/changes/xml-bridge-dead-native-image-config/` is modified anywhere
  in the branch (check with
  `git diff --name-only 455eeb2fe...HEAD | grep -v "^openspec/changes/xml-bridge-dead-native-image-config/" | grep -v "META-INF/native-image"` —
  expected output: empty).

- [x] 1.2
