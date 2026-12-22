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
