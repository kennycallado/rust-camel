# Proposal: jms-bridge-dead-flat-native-image

## Why

`bridges/jms/src/main/resources/META-INF/native-image/README.md:3-6` states
the JSON files in that directory "are used during `cargo xtask build-jms-bridge`
to produce a correct native binary". That statement is wrong for one file and
incomplete for the rest, because the bridge has TWO native-image consumers
with different rules:

1. **Application image** (Quarkus packaging). Quarkus generates its own flat
   `META-INF/native-image/reflect-config.json` at packaging and shadows this
   directory's flat `reflect-config.json` (341 stale tracing-agent entries,
   including `android.app.Application`, `org.robolectric.Robolectric`,
   `libcore.io.Memory`, 12 `[L...;` object arrays). Only the namespaced
   `org.rustcamel/jms-bridge/reflect-config.json` delivers there.
2. **Evictor-verifier image** (raw `native-image` run, `evictorVerifyNative`,
   CI job `jms-bridge-native-tests` on push and PR to main touching
   `bridges/**`). No Quarkus packaging,
   so nothing shadows the directory: the flat `reflect-config.json` is LIVE
   there — it carries the only `org.apache.commons.pool2.impl.DefaultEvictionPolicy`
   registration the verifier needs at startup (`build.gradle.kts:131-134`;
   commit `9797c8faa`; failure mode: "Unable to create EvictionPolicy instance
   of type DefaultEvictionPolicy").

bd rc-u3e3c asked: delete the flat legacy file and correct the README, or
keep it with an explicit dead-config note. The first spec bless REJECTED the
deletion: the file is dead for one image and live for the other, so it stays.
This change keeps every config file and corrects the README to state the
per-image effectiveness.

## What Changes

- Rewrite `bridges/jms/src/main/resources/META-INF/native-image/README.md`:
  state per image which files are read; that the flat `reflect-config.json` is
  shadowed for the application image but load-bearing for the
  evictor-verifier image (`DefaultEvictionPolicy`) together with
  `resource-config.json` and `native-image.properties`, also named verifier
  inputs at `build.gradle.kts:131-132`; that the effective
  ActiveMQ-factory registration is the namespaced
  `org.rustcamel/jms-bridge/reflect-config.json` (one entry; guarded by
  `NativeReflectionConfigTest`) and other application-image reflection
  registration lives in `src/main/java/org/rustcamel/jms/NativeReflectionConfig.java`
  (`@RegisterForReflection`) — add entries there, not to the flat file;
  qualify the regeneration steps (a tracing-agent run re-creates flat
  entries — do not prune verifier-needed entries; do not add app-image
  entries to the flat reflect-config; `cargo xtask build-jms-bridge` verifies
  the application image only, the verifier image is verified only by CI);
  remove the dangling doc pointer (README:17 points to an absent file; the
  inline steps already carry the process).
- Nothing else. Every config file in the directory stays (per-file verdicts
  with a consumer column: `design.md`). No config file, Java source, build
  file, Rust code, or `docs/**` is touched.
- The change name keeps the bd identifier; the outcome is the keep-with-note
  branch of the bd decision, evidence-based.

## Acceptance criteria

- Every file in `bridges/jms/src/main/resources/META-INF/native-image/`
  except `README.md` is byte-identical to before (verified by `git status`).
- `README.md` states: the two consumer images and their rules; the flat
  reflect-config shadowing for the application image; the namespaced
  `org.rustcamel/jms-bridge/reflect-config.json` as the effective
  ActiveMQ-factory registration and `NativeReflectionConfig.java`
  (`@RegisterForReflection`) as the place for other application-image
  entries; `reflect-config.json` (`DefaultEvictionPolicy`),
  `resource-config.json` and `native-image.properties` as load-bearing
  inputs of `evictorVerifyNative` (`build.gradle.kts:131-132`);
  regeneration steps that warn about the flat re-creation and the verifier
  dependency; `cargo xtask build-jms-bridge` builds the application image
  only; no dangling doc pointer.
- No claim that the flat reflect-config reaches the application image; no
  claim that it is safe to delete.
- `grep -n '2026-04-03-jms-bridge-dx-design.md'
  bridges/jms/src/main/resources/META-INF/native-image/README.md` prints
  nothing (no gate covers this README; `lint-doc-links` scans `docs/src`
  only).
- Diff touches only
  `bridges/jms/src/main/resources/META-INF/native-image/README.md` (+ this
  change dir). No `*.rs`, no `Cargo.toml`, no Java source, no `docs/**`.
- `openspec validate jms-bridge-dead-flat-native-image --type change --json`
  passes with `skip_specs: true`.

## Risk budget

- Zero runtime risk: no file consumed by either image changes.
- Out of bounds: deleting or pruning any native-image config; relocating the
  `DefaultEvictionPolicy` registration (needs a CI native verifier run —
  filed as follow-up, discovered-from rc-u3e3c); touching the namespaced
  reflect-config, Java source, build files, docs/**.

Affected crates: none (Java bridge resources only). Bd: rc-u3e3c.
