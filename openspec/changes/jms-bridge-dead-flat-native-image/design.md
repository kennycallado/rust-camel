# Design: jms-bridge-dead-flat-native-image

## Approach

README-only correction. Every config file stays. The README rewrite documents
the two-image consumer split that the current intro (lines 3-6) gets wrong.
Single phase, one file changed.

## Probe evidence (mission-performed, 2026-12-22)

### The two native-image consumers

1. **Application image** — Quarkus packaging (`./gradlew build -Dquarkus.native.enabled=true`,
   invoked by `cargo xtask build-jms-bridge`; `EXPECTED_BINARY build/native/jms-bridge`).
   Quarkus generates its own flat `META-INF/native-image/reflect-config.json`
   at packaging and shadows the source resource at that path. Namespaced
   paths survive the collision.
2. **Evictor-verifier image** — raw `native-image` build (`evictorVerifyNativeImage`,
   `bridges/jms/build.gradle.kts:324+`, run as `./gradlew --offline evictorVerifyNative`
   by `.github/workflows/bridge-jvm-tests.yml` job `jms-bridge-native-tests`,
   windows-latest, on push and PR to main touching `bridges/**`
   (`bridge-jvm-tests.yml:7-13`). Its classpath is closed:
   `evictorVerifierLibs` + `sourceSets.test.output` +
   `sourceSets.main.output.resourcesDir` (`build.gradle.kts:127-136`) — the
   resources dir puts this whole directory on the image-build classpath with
   NO Quarkus packaging, so nothing shadows it. Canon scenario:
   `openspec/specs/jms/spec.md:1548-1560` (native evictor proof, CI-red on
   breach).

### Directory inventory with consumer verdicts

| File | Application image | Evictor-verifier image | Verdict |
|---|---|---|---|
| `reflect-config.json` (flat, 47 KB, 341 entries) | **DEAD** — shadowed by Quarkus-generated flat file | **LIVE** — read directly; carries the only `org.apache.commons.pool2.impl.DefaultEvictionPolicy` registration (0-based entry 302, file line 1082: `<init>` method), load-bearing per `build.gradle.kts:131-134` and commit `9797c8faa`; without it the verifier dies: "Unable to create EvictionPolicy instance of type DefaultEvictionPolicy" | **KEEP** — split documented in README |
| `org.rustcamel/jms-bridge/reflect-config.json` (1 entry) | **LIVE** — the effective `ActiveMQConnectionFactory` registration; guarded by `NativeReflectionConfigTest` | also read; no verifier dependency on it is known | KEEP |
| `jni-config.json` (25 entries: netty epoll/unix, `PortUnreachableException`, `sun.*`) | presumed live; not locally proven | read by native-image | KEEP |
| `resource-config.json` (36 includes: netty epoll `.so`, grpc/microprofile/quarkus service-loader patterns) | unproven locally (mission 376 proved the *xml* bridge's flat resource-config ineffective; not transferred to jms) | **LIVE** — "resource patterns" named as verifier input in `build.gradle.kts:132` | KEEP |
| `native-image.properties` (2.2 KB init args, per-line rationale) | presumed live; not locally proven | **LIVE** — "initialize-at-build-time args" named in `build.gradle.kts:132` | KEEP |
| `proxy-config.json` (`[]`), `serialization-config.json` (empty), `predefined-classes-config.json` (empty) | inert | inert | KEEP |

### Evidence quality for the shadowing claim

- E1 (`2026-10-13-jms-bridge-080` design) and E2 (`NativeReflectionConfigTest`
  javadoc) both rest on ONE diagnosis doc, `356-rc-odr5c-diagnosis.md`, which
  is not tracked in this repo. Strong but single-sourced for the application
  image.
- E3 (`loadOptionalReflectConfig` + `flatFactoryEntries.isEmpty()`) proves
  test compatibility with deletion — it guards NOTHING for the verifier
  image, which never runs that test. It is compatibility evidence, not
  deadness evidence.
- E4 (xml-bridge precedent rc-2xxvz) is a sibling-bridge precedent; the xml
  bridge has no raw `native-image` consumer, so it does not transfer here.
- Net: for the application image the flat file is dead (single-sourced
  diagnosis + naming consistent with 080's deliberate move); for the verifier
  it is live (gradle comment + CI job + canon scenario). KEEP is the only
  verdict consistent with "touch nothing whose deadness isn't proven".

### Reference audit (README-only safety)

- `scripts/xtask/src/**`: zero references to `reflect-config`.
- `bridges/jms/build.gradle.kts:131-135`: names `reflect-config.json` (with
  the commons-pool2 eviction policy), resource patterns, and
  initialize-at-build-time args as verifier inputs. Commit `9797c8faa`
  ("build the evictor verifier from a closed classpath") introduced it.
- `.github/workflows/bridge-jvm-tests.yml:48-50,79-82`: job
  `jms-bridge-native-tests` builds the application image and runs
  `evictorVerifyNative` on push/PR.
- Repo-wide `*.md`: `bridges/jms/README.md:159` ("Legacy flat entries are
  shadowed") stays true as written — no edit needed.
- README:17 points to `docs/superpowers/specs/2026-04-03-jms-bridge-dx-design.md`
  — the target file is absent from the repo. Decision: drop the pointer;
  the inline "Short version" steps already carry the process.

## README rewrite contract (the implementation's exact scope)

Target file: `bridges/jms/src/main/resources/META-INF/native-image/README.md`.
Required content, replacing the whole file:

- Intro: these files are read by every `native-image` build that puts this
  directory on the classpath; two consumers with different rules (application
  image vs evictor-verifier image), named.
- Application image section: Quarkus generates the flat `reflect-config.json`
  at packaging and shadows the source file at that path; do not add entries
  there expecting delivery. The effective ActiveMQ-factory registration is
  the namespaced `org.rustcamel/jms-bridge/reflect-config.json` (one entry;
  guarded by `NativeReflectionConfigTest`); other application-image
  reflection registration lives in
  `src/main/java/org/rustcamel/jms/NativeReflectionConfig.java`
  (`@RegisterForReflection`) — add entries there, not to the flat file.
- Evictor-verifier section: raw `native-image`, no Quarkus packaging, nothing
  shadowed; the whole directory is on that image's classpath
  (`build.gradle.kts:127-136`). Three inputs are named there:
  `reflect-config.json` (the `DefaultEvictionPolicy` registration),
  `resource-config.json` (resource patterns), `native-image.properties`
  (initialize-at-build-time args). Do not delete or prune any file in this
  directory without a green CI `jms-bridge-native-tests` run.
- "When to regenerate": keep the three dependency bumps as-is.
- "How to regenerate": keep steps 1-7, drop the dangling doc pointer line,
  qualify step 6 ("Commit the updated config files") with: check the
  regenerated output against BOTH consumers before committing — keep
  verifier-needed entries (at minimum `DefaultEvictionPolicy`), do not add
  application-only entries to the flat reflect-config (they are shadowed),
  the namespaced ActiveMQ entry must survive. Step 7 states that
  `cargo xtask build-jms-bridge` verifies the application image only; the
  evictor-verifier image is verified only by CI job `jms-bridge-native-tests`
  (`./gradlew evictorVerifyNative`); a regeneration is complete only when
  that job is green.

## Affected crates

None. One Markdown file under `bridges/jms/**` resources. No Rust, no Java.

## Architecture boundaries

No boundary crossed: documentation of resource-file semantics inside the jms
bridge. Both runtime consumers and their behavior are untouched; the canon
scenario (`specs/jms/spec.md:1548-1560`) is unchanged.

## Specs decision

`skip_specs: true` — a README correction changes no behavior of any
component, endpoint, or scenario; there is no requirement delta to express.
(Canon already specifies the verifier behavior the README now documents; this
change does not alter that behavior.)

## Phases

Single phase: rewrite README, validate, park.
