# integration-tier delta — namespace error position + reserved-source naming

## MODIFIED Requirements

### Requirement: Document namespaces

<!-- openspec-scenario-ops
renamed: bindVar colliding with env is a load error -> bindVar colliding with a reserved name is a load error
-->

A scenario document MAY declare a top-level `namespaces:` list of
`{bindVar: NAME, base: BASE}` entries. The harness SHALL mint one namespace
value per entry per document with the fixed grammar
`BASE "~it~" RUN "~" ORD "~"`, where `BASE` matches
`[A-Za-z0-9][A-Za-z0-9_-]{0,31}`, `RUN` is four bytes from the
OS CSPRNG rendered as exactly eight lowercase hex characters, generated
once per `camel test` invocation and shared by every document of that run
(never derived from time, pid, or hostname), and `ORD`
is the 1-based zero-padded four-digit index of the document in the
deterministic sorted discovered-document list, before every filter (tier,
name, or explicit-set). An example
mint is `112~it~3f9a1c0e~0007~`; the maximum length is 50 bytes. The set of
minted values SHALL be prefix-free by two independent guarantees — the
trailing `~` terminator and the fixed-width zero-padded fields — and both
guarantees are load-bearing: no minted value is a prefix of another, so the
prefix of document 10's value never matches document 100's keys.

At load, the parser SHALL reject, with `doc-validation` errors naming the
offending entry: a `bindVar` duplicate within the document, a `base`
duplicate within the document (two entries with the same base would mint
identical values), a `base` outside the `BASE` grammar, and a `bindVar`
colliding with any document `env:` key, `envPassthrough` name, partner
`bindVar` (checked in both directions), or the inbound listener's
`bindVar`. A collision reported under the `namespaces[i]:` position SHALL
name the reserved source kind (env key, `envPassthrough` name, or inbound
`bindVar`) alongside the colliding key; a partner `bindVar` collision is
reported by the action-indexed walk below and names the endpoint. More
than 9999 discovered documents
in one invocation SHALL be a load error. The minted value SHALL bind in the
harness-provisioned layer of the layered environment — the same layer as
partner `bindVar` values — so `${env:NAME}` resolves to it with harness
precedence and the reserved-key rule keeps `NAME` out of the document env
map. Namespace grammar, validation, and minting SHALL run in every build
(no feature gate); they are harness-side and touch no datasource.

`namespaces:`-section load errors SHALL render under the
`doc-validation: namespaces[i]:` position prefix — never under the
`scenario[i]:` prefix, which names a failing scenario action. The
partner-vs-namespace walk remains action-indexed: an endpoint whose
`bindVar` shadows a declared namespace renders `scenario[i]:` because the
action is the offender.

#### Scenario: mint is prefix-free across documents 10 and 100

- **GIVEN** the same run id and base, with ordinals 10 and 100
- **WHEN** the harness mints both values
- **THEN** neither literal string is a prefix of the other

#### Scenario: namespace is minted per document and visible to env

- **GIVEN** one document declaring a `namespaces:` entry
- **WHEN** the harness runs an invocation with two scenario documents
- **THEN** each document's mint differs, matches the grammar, and
  `${env:NAME}` resolves to that document's mint in the harness layer

#### Scenario: run id is per invocation and shared

- **GIVEN** one `camel test` invocation over several documents
- **WHEN** every document's namespace is minted
- **THEN** the run segment is 8 lowercase hex and identical across all of
  them

#### Scenario: duplicate bindVar or base is a load error

- **GIVEN** a document whose `namespaces:` declares two entries with the
  same `bindVar`, or two entries with the same `base`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `namespaces[i]:`
  position prefix, naming the duplicated field, the offending value, and
  the entry

#### Scenario: bindVar colliding with a reserved name is a load error

- **GIVEN** a document whose `namespaces:` declares a `bindVar` equal to a
  document `env:` key or an `envPassthrough` name
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `namespaces[i]:`
  position prefix, naming the colliding key and the reserved source kind

#### Scenario: partner bindVar shadowing a namespace renders the action position

- **GIVEN** a document whose send/receive endpoint declares a `bindVar`
  equal to a declared namespace `bindVar` (either declaration order)
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `scenario[i]:`
  position prefix, naming the offending endpoint and the collision

#### Scenario: bindVar colliding with the inbound listener is a load error

- **GIVEN** a document (built with the `http` feature, the demand gate that
  admits an `inbound:` declaration) whose `inbound:` `bindVar` and
  `namespaces:` `bindVar` are equal
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `namespaces[i]:`
  position prefix naming the colliding key and the `inbound bindVar`
  reserved source

#### Scenario: namespace errors never render the scenario position

- **GIVEN** a document whose `namespaces:` section fails load validation
  (grammar, duplicate, or a reservation against an env key, an
  `envPassthrough` name, or the inbound `bindVar`)
- **WHEN** the error renders
- **THEN** the message carries the `doc-validation: namespaces[i]:` prefix
  and contains no `scenario[` fragment

#### Scenario: ordinal is zero-padded and bounded

- **GIVEN** documents at ordinal positions 3 and 10000 of one invocation
- **WHEN** the mints render
- **THEN** ordinal 3 renders `0003`, and the 10000th document is a load
  error because more than 9999 documents were discovered
