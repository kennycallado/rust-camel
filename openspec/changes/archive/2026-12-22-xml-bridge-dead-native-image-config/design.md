# Design: xml-bridge-dead-native-image-config

## Approach

Delete both dead files under `bridges/xml/src/main/resources/META-INF/native-image/`;
the empty directory goes with them. No Java source, build file, or application
config changes. No CONTEXT-MAP ADR governs native-image config; ADR-0087
(Wiring) records the same direct-construction reasoning.

## Probe evidence (mission 815, bd rc-2xxvz)

### Reference audit — nothing loads or points at the two files

Repo-wide grep for `native-image`, `reflect-config`, `resource-config` (worktree
at 455eeb2fe):

- `application.yml:52-55` — per-app `resource-config.json` entries "did not
  reach the native image"; the globs "MUST live here" under
  `quarkus.native.resources.includes`.
- Archived openspec docs only (`2026-08-28-xml-bridge-xerces-messages`,
  `2026-10-22-xml-bridge-xerces-resources`, `2026-10-13-jms-bridge-080`,
  `2026-10-24-jms-tls-classic`).
- `bridges/jms/.../META-INF/native-image/README.md` — a regeneration guide for
  jms's live agent-generated configs, not a pointer precedent (see Decision).
- Benchmark sibling copy:
  `benchmarks/.../camel-quarkus-dsl/src/main/resources/META-INF/native-image/*.json`
  — likely shadowed the same way; out of scope, tracked rc-i9wtd.
- No build file, CI workflow, script, or test reads the xml bridge's
  `META-INF/native-image/` directory (jms has `NativeReflectionConfigTest`;
  xml has none).

Build files read (order said `bridges/xml/pom.xml`; actual build is Gradle):
`build.gradle.kts` (xercesImpl 2.12.2, Saxon-HE 12.7), `build-native.sh`
(musl/static/linker flags only), `native-build-args.env`
(`--initialize-at-run-time`, JDK XML limits, `-H:+AllowVMInspection`, charset).
No `-H:ReflectionConfigurationFiles` / `-H:ResourceConfigurationFiles` —
nothing feeds the JSONs to the build.

History: both files unchanged since c1c84f4a1 (2026-04-19, `git log
--follow`); Quarkus 3.39.1 unchanged on xml/jms/cxf since 2026-08-27 — the
archived verifications ran on the current toolchain.

### Why the files are dead — four independent proofs

1. `resource-config.json` has `"includes": []` — empty; resources reach the
   image only via `quarkus.native.resources.includes` (verified with glob and
   pattern entries in mission 376).
2. Quarkus ignores the application's own flat
   `META-INF/native-image/reflect-config.json`: registration at this path was a
   **verified no-op and reverted** (change `2026-08-28-xml-bridge-xerces-messages`;
   javadoc states it; jms-bridge change documents the mechanism: Quarkus
   generates its own flat file which shadows the source resource — only the
   flat path; namespaced paths survive).
3. No build flag passes the files to native-image (audit above).
4. No code references them (audit above).

### Annotation-vs-reflect-config class table

`reflect-config.json` has 10 entries. `NativeImageReflectionRegistrations.java`
`@RegisterForReflection` has 19 targets (:17-47); 4 appear below as duplicates.

| reflect-config.json entry | In @RegisterForReflection? | Actual mechanism |
|---|---|---|
| org.apache.xerces.jaxp.validation.XMLSchemaFactory | no | explicit `new` — SchemaSetCompiler.java:223 |
| org.apache.xerces.jaxp.SAXParserFactoryImpl | no | explicit `new` — SchemaSetCompiler.java:257, XsltTransformerService.java:217 |
| org.apache.xerces.parsers.SAXParser | no | static chain: `newSAXParser()` returns `jaxp.SAXParserImpl`, whose `JAXPSAXParser` extends `parsers.SAXParser` — SchemaSetCompiler.java:266, XsltTransformerService.java:224 |
| net.sf.saxon.TransformerFactoryImpl | no | explicit `new TransformerFactoryImpl(config)` — XsltTransformerService.java:195 |
| net.sf.saxon.Configuration | no | explicit `new Configuration()` — XsltTransformerService.java:159 |
| org.xmlresolver.loaders.XmlLoader | **yes** | annotation |
| org.xmlresolver.CatalogLoader | no | absent on the resolved classpath (Saxon-HE 12.7 → xmlresolver 5.3.3 exposes `org.xmlresolver.loaders.CatalogLoader`); dangling since c1c84f4a1 |
| org.xmlresolver.XMLResolverConfiguration | **yes** | annotation |
| org.xmlresolver.Resolver | **yes** | annotation |
| org.xmlresolver.CatalogManager | **yes** | annotation |

**STOP-condition disclosure (order guardrail fired, deletion is NOT silent):**
6 of 10 entries are only in `reflect-config.json` and not in
`@RegisterForReflection` — the order's STOP condition is literally met and
recorded here per "line up the diff and record it". Deletion
still loses nothing: (a) the file cannot deliver anything in any build
(proofs 1–4); (b) five of the 6 are reached through static construction chains
(`new`) — direct construction needs no reflection registration — and one is a
dangling name absent from the classpath; (c) native builds pass with the
annotation list alone (2026-08-28 live proof; ci.yml proof below). The
merge-gate reviewer makes the final call.

## Affected crates

- `bridges/xml` (resources only): both JSON files deleted,
  `META-INF/native-image/` removed. No Rust crate touched — all Rust/cargo
  gates N/A.

## Architecture boundaries

Pure bridge-resource cleanup; no Runtime/DSL/Components/Services/Languages/
Functions boundary crossed; no data/control-plane impact, no public surface.

## Decision — delete, no README

Delete both files. The two pointers sit at the registration sites —
`application.yml:52-55` (resources) and the
`NativeImageReflectionRegistrations.java` javadoc :13-15 (reflection). Accepted
residual gap: recreating the directory from jms/cxf/benchmark layout gets no
in-place warning; the order prefers clean deletion.
Rejected alternative — keep files + README: jms keeps live namespaced configs
there (regeneration hazard); xml has none, and a README would preserve dead
bytes as the "source" people copy from.

## Tests

No executable test surface (dead-config removal). Post-deletion proof exists
without local runs: ci.yml `full-tests-linux`:188-193 (native build +
`xml_bridge_validator_test`, `xml_bridge_xslt_test`,
`xml_bridge_xerces_diagnostics_test`) and `bridge-jvm-tests.yml` on
`bridges/**`. Local gradle packaging needs a JDK toolchain: N/A with reason.

## Specs

`skip_specs: true` in `.openspec.yaml` — no observable behavior change; the
deleted files are unreachable config. Delta-spec surface: none.

## Alternatives considered

- Keep both files + README pointer: rejected — duplicates the two existing
  registration-site pointers; keeps dead bytes as the "source" people copy from.
- Keep `reflect-config.json` "for safety": rejected — verified no-op; keeping
  it preserves the silent-loss trap bd asks to remove.
- Move entries into the annotation: rejected — 4 already there; the other 6
  need no registration; the list is a load-bearing, native-proof-verified
  surface.
