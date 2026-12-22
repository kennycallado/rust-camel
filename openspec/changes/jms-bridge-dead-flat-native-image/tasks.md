# Tasks: jms-bridge-dead-flat-native-image

## bridges/jms native-image README

### Task 1.1: Rewrite native-image README with the two-image contract

**Files:**
- `bridges/jms/src/main/resources/META-INF/native-image/README.md` (modified)

**Steps:**
0. Confirm `git status --porcelain` prints nothing before the edit.
1. Read the current `bridges/jms/src/main/resources/META-INF/native-image/README.md` (26 lines; intro lines 3-6 carry the false "used during `cargo xtask build-jms-bridge`" claim; line 17 points to an absent doc).
2. Replace the ENTIRE file contents with the exact text given below (between the ` ```markdown ` and ` ``` ` fence lines). Do not add, drop, or reword lines; the text is the blessed design contract verbatim.
3. Run the verification commands listed under Tests; all must hold.

Exact target README text:

```markdown
# GraalVM Native Image Configs

Every config file here is read by any GraalVM `native-image` build that puts this
directory on the classpath. Two images consume them, with different rules.

## Application image (Quarkus packaging)

Built by `cargo xtask build-jms-bridge` (gradle + `quarkus.native.enabled`).
Quarkus generates its own flat `META-INF/native-image/reflect-config.json` at
packaging and shadows this directory's flat `reflect-config.json`. Entries
added to the flat file here are NOT delivered to this image.

The effective ActiveMQ-factory registration is the namespaced
`org.rustcamel/jms-bridge/reflect-config.json` (one entry; guarded by
`NativeReflectionConfigTest`). Other application-image reflection
registration lives in
`src/main/java/org/rustcamel/jms/NativeReflectionConfig.java`
(`@RegisterForReflection`) — add entries there, not to the flat file.

## Evictor-verifier image (raw native-image, `evictorVerifyNative`)

Built by CI job `jms-bridge-native-tests` (`./gradlew evictorVerifyNative`);
there is no Quarkus packaging on this classpath, so nothing here is shadowed:
the whole directory is live. `build.gradle.kts` (`evictorVerifierClasspath`)
names three inputs: `reflect-config.json` (the
`org.apache.commons.pool2.impl.DefaultEvictionPolicy` registration — without
it the verifier dies at startup), `resource-config.json` (resource patterns),
and `native-image.properties` (initialize-at-build-time args). Do not delete
or prune any file in this directory without a green CI
`jms-bridge-native-tests` run.

## When to regenerate

Regenerate these configs whenever any of these dependencies have version bumps:
- `org.apache.activemq:activemq-client`
- `org.apache.activemq:artemis-jms-client-all`
- `org.messaginghub:pooled-jms`

## How to regenerate

1. `cd bridges/jms && ./gradlew build --no-daemon`
2. Start ActiveMQ on port 61616 and Artemis on port 61617 via Docker
3. `java -agentlib:native-image-agent=config-output-dir=src/main/resources/META-INF/native-image -jar build/quarkus-app/quarkus-run.jar`
4. Exercise all JMS integration tests (including error paths)
5. Kill the bridge process and stop Docker containers
6. Check the regenerated output against BOTH consumers before committing:
   keep verifier-needed entries (at minimum `DefaultEvictionPolicy`); do not
   add application-only entries to the flat `reflect-config.json` (they are
   shadowed); the namespaced ActiveMQ entry must survive.
7. Run `cargo xtask build-jms-bridge` to verify the application image. The
   evictor-verifier image is verified only by CI job `jms-bridge-native-tests`
   (`./gradlew evictorVerifyNative`); a regeneration is complete only when
   that job is green.
```

**Tests:** (no executable test surface exists for a README change — mission
order states CI owns native/gradle runtime proof, no JDK locally; these are
the machine-checkable verification commands. All commands run from the
worktree root. Expected before step 2: `only-readme-changed`,
`no-dangling-pointer` and `contract-lines-present` FAIL; `validate-change`
PASSES and does not discriminate.)
- `only-readme-changed`: setup — clean worktree before the edit → act — `git status --porcelain bridges/jms/src/main/resources/META-INF/native-image/` → assert — output is exactly one line ending in `bridges/jms/src/main/resources/META-INF/native-image/README.md` (status ` M` unstaged, or `M ` if staged); no other path.
- `no-dangling-pointer`: setup — README rewritten → act — `grep -n '2026-04-03-jms-bridge-dx-design.md' bridges/jms/src/main/resources/META-INF/native-image/README.md` → assert — exit code 1, no output.
- `verbatim-block-diff`: setup — README rewritten → act — `awk '/^```markdown$/{f=1;next} f&&/^```$/{exit} f' openspec/changes/jms-bridge-dead-flat-native-image/tasks.md | diff - bridges/jms/src/main/resources/META-INF/native-image/README.md` → assert — exit 0, no output → expected before the rewrite — exit 1 with a non-empty diff.
- `contract-lines-present`: setup — README rewritten → act — `grep -c 'jms-bridge-native-tests' bridges/jms/src/main/resources/META-INF/native-image/README.md` → assert — count ≥ 3; `grep -n 'DefaultEvictionPolicy' bridges/jms/src/main/resources/META-INF/native-image/README.md` → exit 0; `grep -n 'NOT delivered' bridges/jms/src/main/resources/META-INF/native-image/README.md` → exit 0.
- `validate-change`: setup — change dir present → act — `openspec validate jms-bridge-dead-flat-native-image --type change --json` → assert — `valid: true` with only INFO-level issues.

**Acceptance:**
- `git status --porcelain bridges/jms/src/main/resources/META-INF/native-image/` shows only `README.md` modified — every other file in the directory byte-identical.
- Unscoped `git status --porcelain` (whole worktree) shows only the README plus `openspec/changes/jms-bridge-dead-flat-native-image/**` paths — no stray untracked file anywhere else (covers `crates/**`, `docs/**`, `.github/**`).
- `git diff HEAD --name-only` prints exactly one line: `bridges/jms/src/main/resources/META-INF/native-image/README.md` — no `*.rs`, no `Cargo.toml`, no Java source, no `docs/**`.
- `verbatim-block-diff` exits 0 with no output.
- The dangling-pointer grep prints nothing.
- `openspec validate jms-bridge-dead-flat-native-image --type change --json` passes (`valid: true`).
- End state: README modified and uncommitted; the conductor commits at park.

- [x] 1.1
