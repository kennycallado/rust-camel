# Proposal: xml-bridge-dead-native-image-config

## Why

`bridges/xml/src/main/resources/META-INF/native-image/` holds two config files
that cannot reach the native image:

- `resource-config.json` — empty `includes`; resource inclusion goes through
  `quarkus.native.resources.includes` in `application.yml` (verified in mission
  376: bundle entries here never reached the image, the same entry in
  `quarkus.native.resources.includes` did).
- `reflect-config.json` — 10 Xerces/Saxon/xmlresolver entries. Quarkus ignores
  the application's own flat `META-INF/native-image/reflect-config.json` (only
  the flat path is shadowed; namespaced paths survive — the jms bridge relies
  on that). Verified no-op, reverted, in change
  `2026-08-28-xml-bridge-xerces-messages`; the generated flat file shadows the
  source resource at that path. Effective reflection registration lives in
  `NativeImageReflectionRegistrations.java` via `@RegisterForReflection`.

The dead files are a trap: a developer adding a resource or reflection entry
there silently loses it. bd: **rc-2xxvz** (p3 chore).

## What Changes

- Delete `bridges/xml/src/main/resources/META-INF/native-image/resource-config.json`
  and `bridges/xml/src/main/resources/META-INF/native-image/reflect-config.json`
  (the directory becomes empty and is removed with them).
- No new pointer artifact: the two re-add scenarios already have pointer text at
  the places a developer would act — `application.yml` (`quarkus.native.resources.includes`
  comment: entries "MUST live here", the per-app `resource-config.json` path
  "did not reach the native image") and the `NativeImageReflectionRegistrations`
  javadoc ("Quarkus ignores the application's own `reflect-config.json` —
  registration must stay here via `@RegisterForReflection` only").
- Not included: bridges/cxf and bridges/jms native-image config (different,
  verified-live situations: namespaced paths survive the Quarkus-generated
  collision); no Java source changes; no docs/** changes.

## Acceptance criteria

- Both JSON files no longer exist in the worktree; `bridges/xml/src/main/resources/META-INF/`
  no longer contains a `native-image/` directory.
- No Java source, build file (`build.gradle.kts`, `build-native.sh`,
  `native-build-args.env`), or application config text is modified.
- Probe evidence (reference audit + annotation-vs-reflect-config class table)
  recorded in `design.md`.
- `openspec validate xml-bridge-dead-native-image-config --type change --json`
  passes with `skip_specs: true` (no behavior change).

## Risk budget

- Zero runtime risk: the files are unreachable config (four independent proofs
  in `design.md`). The annotation-vs-reflect-config diff is fully lined up —
  4 of 10 entries duplicate `@RegisterForReflection` targets; of the other 6,
  5 are reached through static construction chains (`new`) and 1 is a dangling
  class name absent from the resolved classpath (see `design.md` class table).
- Out of bounds: deleting or editing any other bridge's native-image config;
  touching the registration annotation list (load-bearing compatibility surface,
  re-verify on GraalVM/Xerces bumps only).

## Affected crates/components

- `bridges/xml` (Java bridge resources only). No Rust crates touched.

## References

- bd rc-2xxvz; mission 376 probe (`2026-10-22-xml-bridge-xerces-resources/design.md`);
  `2026-08-28-xml-bridge-xerces-messages/design.md` (reflect-config no-op proof).
