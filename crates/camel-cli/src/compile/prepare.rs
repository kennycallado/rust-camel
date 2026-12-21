//! Pre-boot prepare/substitution machinery for compiled artifacts
//! (openspec change `prepare-machinery-extract`; r2embed Task 3.2 and
//! mission 350/351).
//!
//! This module owns the single prepare step that runs after artifact
//! decode and before route/job kind dispatch:
//!
//! - registry population: the process-global asset registry is populated
//!   from the decoded store's entries, positionally paired with the
//!   manifest's `embedded_files` and verified by kind, length, and
//!   BLAKE3 digest (`populate_asset_registry`);
//! - path-safety enforcement: the substitution path-safety rule is
//!   enforced at every substitution site before anything is registered
//!   or written (`enforce_substitution_path_safety`);
//! - span rewriting: recorded byte spans are rewritten last-offset-first
//!   in the store's document and config entries (`apply_span_rewrites`,
//!   `rewrite_store_entries`);
//! - confined materialization request: disk-class targets (the TLS
//!   family) materialize into a confined per-boot directory returned as a
//!   `super::materialize::Materialization` guard, while the in-memory
//!   classes resolve to `camel-embedded:` references
//!   (`prepare_embedded_assets`,
//!   `prepare_embedded_assets_with_candidates`).
//!
//! Runtime resolution stays the ONLY consumer: the swap point lives in
//! `compile/runtime.rs` (`run_embedded_document_code`). The moved items
//! are byte-identical to their former runtime.rs home; only visibility
//! at the private-module boundary differs.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use super::CompileError;
use super::manifest;
use super::store::{
    StoreEntry, SubstitutionContext, SubstitutionEntry, SubstitutionSpan, VirtualDocumentStore,
};

/// URI-site percent-encoding set: everything except the RFC 3986
/// unreserved set (`A-Za-z0-9-._~`) and the path separator `/`. The
/// confined path must survive as a literal file path for the legacy
/// readers that do NOT percent-decode (`camel-xslt`, `camel-sql` open
/// the substituted value directly), so already-safe characters stay
/// raw; whitespace and URI-meaningful characters (`%`, `&`, `=`, `?`,
/// `#`, controls, non-ASCII) encode to `%XX` and round-trip through the
/// decoding consumers (`camel-validator` percent-decodes its schema
/// path).
pub(super) const URI_SITE_SET: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Pre-boot asset preparation failure: registry population, path-safety
/// enforcement, or confined materialization. Every variant is a
/// fail-closed exit-2 diagnostic; nothing boots.
#[derive(Debug)]
pub(crate) enum PrepareError {
    /// The embedded manifest could not be re-parsed (defense in depth;
    /// decode already validated it).
    Manifest(String),
    /// Registry population failed a positional/digest check.
    Registry(camel_bundles::AssetRegistryError),
    /// A disk-written class needs a writable directory for confined
    /// materialization and neither the system temp directory nor the
    /// directory next to the artifact is one. Names the class and a
    /// path-FREE cause derived from the OS error kind (read-only
    /// contract, r2embed Task 3.2 Step 5; in-memory class targets never
    /// reach this — proto/xslt/xsd/sql resolve in memory, mission
    /// 350/351).
    ///
    /// The Display is deliberately path-free: tempfile wraps
    /// directory-creation failures in a `PathError` whose Display prints
    /// the attempted absolute path, and absolute host paths must not leak
    /// into user-facing diagnostics or logs. The original io error (and
    /// its kind/raw OS code) stays in the variant and is reachable via
    /// [`std::error::Error::source`] for programmatic inspection.
    TempUnavailable {
        /// Class of the first disk-class substitution target.
        class: String,
        /// Underlying OS error (kept for `source()`; never Displayed).
        source: std::io::Error,
    },
    /// Confined materialization failed (planted entry, symlink,
    /// confinement check).
    Materialize(super::materialize::MaterializeError),
    /// The substitution path-safety rule rejected a site.
    Rule(CompileError),
    /// A store invariant the substitution rewrite relies on does not
    /// hold (unreadable entry, out-of-bounds range). Defensive: decode
    /// validates these.
    StoreInconsistent(String),
}

impl fmt::Display for PrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Manifest(reason) => write!(f, "compiled artifact manifest is invalid: {reason}"),
            Self::Registry(e) => write!(f, "asset registry population failed: {e}"),
            Self::TempUnavailable { class, source } => {
                // Path-FREE cause: `source` is a tempfile `PathError`
                // whose Display leaks the attempted absolute path.
                let cause = match source.kind() {
                    std::io::ErrorKind::PermissionDenied => {
                        "the location is not writable".to_string()
                    }
                    std::io::ErrorKind::NotFound => "the location does not exist".to_string(),
                    _ => format!(
                        "the location rejected directory creation (os error {})",
                        source.raw_os_error().unwrap_or_default()
                    ),
                };
                write!(
                    f,
                    "{class} asset requires a writable directory for confined materialization \
                     (tried the system temp directory and the directory next to the artifact): \
                     {cause}"
                )
            }
            Self::Materialize(e) => write!(f, "confined materialization failed: {e}"),
            Self::Rule(e) => e.fmt(f),
            Self::StoreInconsistent(reason) => write!(f, "substitution rewrite failed: {reason}"),
        }
    }
}

impl std::error::Error for PrepareError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Registry(e) => Some(e),
            Self::TempUnavailable { source, .. } => Some(source),
            Self::Materialize(e) => Some(e),
            Self::Rule(e) => Some(e),
            _ => None,
        }
    }
}

/// Renders a store logical path for boot diagnostics: secret-class
/// entries ([`super::policy::is_secret_asset_class`]) render the opaque
/// [`camel_bundles::SECRET_ASSET_LABEL`], public entries and paths
/// naming no store entry render verbatim.
pub(crate) fn asset_diagnostic_path(entries: &[StoreEntry], path: &str) -> String {
    if let Some(entry) = entries.iter().find(|entry| entry.path == path)
        && super::policy::is_secret_asset_class(entry.asset_class.as_deref())
    {
        return camel_bundles::SECRET_ASSET_LABEL.to_string();
    }
    path.to_string()
}

/// Populates the process-global asset registry from the decoded store's
/// entries, positionally paired with the manifest's `embedded_files`
/// (same canonical order), verifying every entry's kind, length, and
/// BLAKE3 digest. Population happens exactly once per process; normal
/// `camel run` never populates the registry.
fn populate_asset_registry(
    store: &VirtualDocumentStore,
    manifest: &manifest::Manifest,
) -> Result<(), PrepareError> {
    let registry = camel_bundles::AssetRegistry::global();
    if registry.is_populated() {
        return Ok(());
    }
    let mut assets = Vec::with_capacity(store.index.entries.len());
    for entry in &store.index.entries {
        let Some(bytes) = store.read(&entry.path) else {
            return Err(PrepareError::StoreInconsistent(format!(
                "store entry {} is unreadable",
                asset_diagnostic_path(std::slice::from_ref(entry), &entry.path)
            )));
        };
        assets.push(camel_bundles::RegistryAsset {
            logical_path: entry.path.clone(),
            kind: entry.kind.as_str().to_string(),
            bytes: bytes.to_vec(),
            secret: super::policy::is_secret_asset_class(entry.asset_class.as_deref()),
        });
    }
    let declared: Vec<camel_bundles::RegistryManifestEntry> = manifest
        .embedded_files
        .iter()
        .map(|file| camel_bundles::RegistryManifestEntry {
            kind: file.kind.as_str().to_string(),
            length: file.length,
            digest: file.digest.clone(),
        })
        .collect();
    registry
        .populate(assets, &declared)
        .map_err(PrepareError::Registry)
}

/// Enforces the substitution path-safety rule at one substitution site
/// (r2embed Task 3.2, Step 2): every site requires the confined path to
/// be valid UTF-8 (guaranteed by the `&str` parameter; the caller
/// rejects non-UTF-8 confined paths with the same diagnostic) with no
/// ASCII control characters; `literal` sites additionally restrict the
/// characters to `[A-Za-z0-9._/+-]`. A violation fails closed with the
/// named diagnostic `substitution path-safety rule violation`, naming
/// the site and the offending character. URI sites pass the charset
/// clause: their value is percent-encoded afterwards.
pub(super) fn enforce_substitution_path_safety(
    site: &str,
    confined: &str,
    context: SubstitutionContext,
) -> Result<(), CompileError> {
    let violation = |detail: String| {
        CompileError::InvalidDocument(format!(
            "substitution path-safety rule violation at site '{site}': {detail}"
        ))
    };
    for c in confined.chars() {
        if c.is_ascii_control() {
            return Err(violation(format!(
                "character {c:?} (U+{:04X}) is an ASCII control character, rejected at every \
                 site",
                c as u32
            )));
        }
    }
    if context == SubstitutionContext::Literal {
        for c in confined.chars() {
            if !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '+' | '-')) {
                return Err(violation(format!(
                    "character {c:?} (U+{:04X}) is outside the literal-site safe set \
                     [A-Za-z0-9._/+-]",
                    c as u32
                )));
            }
        }
    }
    Ok(())
}

/// Applies the recorded substitution spans to one site entry's bytes,
/// LAST-OFFSET-FIRST: later spans are rewritten before earlier ones so
/// every earlier offset — and with it every line start — stays stable
/// across applications. Each recorded span is replaced exactly once;
/// non-recorded text is untouched. An out-of-bounds, inverted, or
/// overlapping span pair fails closed.
pub(super) fn apply_span_rewrites(
    bytes: &[u8],
    replacements: &[(SubstitutionSpan, Vec<u8>)],
) -> Result<Vec<u8>, CompileError> {
    let mut ordered: Vec<&(SubstitutionSpan, Vec<u8>)> = replacements.iter().collect();
    ordered.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    for window in ordered.windows(2) {
        let (later, earlier) = (window[0].0, window[1].0);
        if later.start < earlier.end {
            return Err(CompileError::InvalidDocument(format!(
                "overlapping substitution spans {}..{} and {}..{}",
                earlier.start, earlier.end, later.start, later.end
            )));
        }
    }
    let mut out = bytes.to_vec();
    for (span, replacement) in ordered {
        let start = span.start as usize;
        let end = span.end as usize;
        if start > end || end > out.len() {
            return Err(CompileError::InvalidDocument(format!(
                "substitution span {}..{} is out of bounds for a {}-byte entry",
                span.start,
                span.end,
                out.len()
            )));
        }
        out.splice(start..end, replacement.iter().cloned());
    }
    Ok(out)
}

/// Rewrites every site entry's recorded spans inside the store: site
/// bytes are replaced, and the content blob is rebuilt with every
/// entry's offset and length recomputed, so the store's canonical
/// invariants (contiguous coverage, per-entry ranges) hold for the
/// by-value consumers downstream.
pub(super) fn rewrite_store_entries(
    store: &mut VirtualDocumentStore,
    sites: &BTreeMap<String, Vec<(SubstitutionSpan, Vec<u8>)>>,
) -> Result<(), CompileError> {
    if sites.is_empty() {
        return Ok(());
    }
    let old = std::mem::take(&mut store.content);
    let mut new_content = Vec::with_capacity(old.len());
    let mut cursor = 0usize;
    for entry in &mut store.index.entries {
        let start = entry.offset as usize;
        let end = start + entry.length as usize;
        if start > end || end > old.len() {
            return Err(CompileError::InvalidDocument(format!(
                "store entry {} has an out-of-bounds range",
                asset_diagnostic_path(std::slice::from_ref(&*entry), &entry.path)
            )));
        }
        if start > cursor {
            new_content.extend_from_slice(&old[cursor..start]);
        }
        cursor = cursor.max(end);
        match sites.get(&entry.path) {
            Some(spans) => {
                let rewritten = apply_span_rewrites(&old[start..end], spans)?;
                entry.offset = new_content.len() as u64;
                entry.length = rewritten.len() as u64;
                new_content.extend_from_slice(&rewritten);
            }
            None => {
                entry.offset = new_content.len() as u64;
                new_content.extend_from_slice(&old[start..end]);
            }
        }
    }
    if cursor < old.len() {
        new_content.extend_from_slice(&old[cursor..]);
    }
    store.content = new_content;
    Ok(())
}

/// The reserved in-memory reference prefix, shared with
/// `camel_proto_compiler::embedded::EMBEDDED_REF_PREFIX` on grpc builds.
/// The string rewrite below MUST work in every flavor (an artifact must
/// never carry unrewritten protoFile spans), so the non-grpc fallback
/// keeps the literal; the grpc build reads the constant.
#[cfg(feature = "grpc")]
pub(super) fn embedded_ref(asset: &str) -> String {
    format!(
        "{}{asset}",
        camel_proto_compiler::embedded::EMBEDDED_REF_PREFIX
    )
}
#[cfg(not(feature = "grpc"))]
pub(super) fn embedded_ref(asset: &str) -> String {
    format!("camel-embedded:{asset}")
}

/// Pushes the replacement for every recorded span of `entry` into `sites`.
///
/// `raw` is the site value: the embedded reference for the in-memory class,
/// or the confined path for a disk class. A `literal` site keeps the raw
/// bytes; a `uri` site percent-encodes them.
fn push_replacement(
    sites: &mut BTreeMap<String, Vec<(SubstitutionSpan, Vec<u8>)>>,
    entry: &SubstitutionEntry,
    raw: &str,
) {
    let replacement = match entry.context {
        SubstitutionContext::Literal => raw.as_bytes().to_vec(),
        SubstitutionContext::Uri => utf8_percent_encode(raw, URI_SITE_SET)
            .to_string()
            .into_bytes(),
    };
    let site_spans = sites.entry(entry.document.clone()).or_default();
    for span in &entry.spans {
        site_spans.push((*span, replacement.clone()));
    }
}

/// The pre-boot asset preparation at the DECIDED single swap point
/// (r2embed Task 3.2; proto re-plumbed to in-memory resolution in mission
/// 350, xslt/xsd/sql in mission 351): after decode, before the route/job
/// kind dispatch.
///
/// 1. The asset registry is populated from the store's entries
///    (positional manifest pairing, digest verification) — the
///    memory-served class's FS of record.
/// 2. Substitution targets partition by class. The FOUR in-memory
///    classes — `proto file`, `xslt stylesheet`, `xsd schema`, `sql
///    file` ([`super::policy::is_in_memory_class`]) — resolve IN MEMORY:
///    each asset registers into its process-global embedded-asset
///    registry and its site rewrites to a `camel-embedded:` reference —
///    no disk write, so an artifact carrying only those classes boots on
///    a host with no writable temp directory. The disk classes are the
///    TLS family only (`certificate`, `private key`, `client CA`): their
///    assets materialize into a per-boot confined directory (static-file
///    entries stay memory-served and never touch the filesystem).
/// 3. The substitution path-safety rule is enforced at every site
///    BEFORE anything is registered or written; `uri` sites then receive
///    the percent-encoded replacement (confined path or embedded
///    reference), `literal` sites the raw value.
/// 4. The recorded byte spans — and only those — are rewritten in the
///    store's document and config entries, applied last-offset-first.
///    Runtime never text-searches or canonicalizes declared strings, and
///    TLS-class resolution is embedded-only: no host fallback exists.
///
/// Returns the materialization guard when a per-boot directory exists —
/// exactly when TLS-family targets exist; dropping it removes the
/// directory on shutdown AND boot failure. Proto/xslt/xsd/sql-only
/// artifacts return `Ok(None)` with ZERO temp writes.
pub(super) fn prepare_embedded_assets(
    store: &mut VirtualDocumentStore,
    manifest_json: &str,
) -> Result<Option<super::materialize::Materialization>, PrepareError> {
    prepare_embedded_assets_with_candidates(
        store,
        manifest_json,
        &super::materialize::standard_materialization_candidates(),
    )
}

/// [`prepare_embedded_assets`] with an injected materialization candidate
/// chain. The boot path passes the standard chain; tests inject their own
/// (a missing child directory under a test-owned temp root, so no test
/// ever writes to the ambient machine temp directory). Candidate
/// semantics are identical to [`super::materialize::Materialization::create_with_candidates`].
pub(crate) fn prepare_embedded_assets_with_candidates(
    store: &mut VirtualDocumentStore,
    manifest_json: &str,
    candidates: &[PathBuf],
) -> Result<Option<super::materialize::Materialization>, PrepareError> {
    let manifest = manifest::Manifest::from_canonical_json(manifest_json.as_bytes())
        .map_err(|e| PrepareError::Manifest(e.to_string()))?;
    populate_asset_registry(store, &manifest)?;

    // The substitution targets in canonical table order, with their
    // relative path under the per-boot directory and their class (for
    // the read-only diagnostic and the boot partition below).
    let mut targets: Vec<(&SubstitutionEntry, String, String)> = Vec::new();
    for entry in &store.index.substitutions {
        let Some(rel) = entry.asset.strip_prefix("assets/") else {
            // A hand-routed store index passes decode with a substitution
            // whose `asset` field names the secret asset entry WITHOUT the
            // `assets/` prefix (`StoreIndex::decode` checks path validity and
            // reference kind but does not enforce the prefix,
            // `embedded_store.rs:418-435`, `:626-639`); this arm then prints
            // that path, so the uniform lookup is load-bearing here, not
            // decorative.
            return Err(PrepareError::StoreInconsistent(format!(
                "substitution target {} is not an asset entry",
                asset_diagnostic_path(&store.index.entries, &entry.asset)
            )));
        };
        let Some(class) = store
            .index
            .entries
            .iter()
            .find(|candidate| candidate.path == entry.asset)
            .and_then(|candidate| candidate.asset_class.clone())
        else {
            return Err(PrepareError::StoreInconsistent(format!(
                "substitution target {} is not a store asset entry",
                asset_diagnostic_path(&store.index.entries, &entry.asset)
            )));
        };
        targets.push((entry, rel.to_string(), class));
    }
    if targets.is_empty() {
        return Ok(None);
    }

    // Partition FIRST: the proto class never materializes, so the
    // materialization directory (and its writability requirement) is
    // created only when a disk class actually needs one.
    let mut sites: BTreeMap<String, Vec<(SubstitutionSpan, Vec<u8>)>> = BTreeMap::new();
    let mut disk_targets: Vec<(&SubstitutionEntry, String, String)> = Vec::new();
    for (entry, rel, class) in targets {
        if super::policy::is_in_memory_class(&class) {
            // In-memory class: rewrite the site to the reserved
            // reference and register the bytes with the process-global
            // embedded-asset registry. The reference carries only `:`
            // `/` `.` `_` `-` and alphanumerics, so a `uri` site passes
            // the safety rule; a `literal` site fails the literal charset
            // clause (`:` is outside `[A-Za-z0-9._/+-]`), keeping
            // hand-crafted stores fail-closed. These sites are URI
            // operands or URI parameters, so the uri context is the only
            // producer shape.
            let reference = embedded_ref(&entry.asset);
            enforce_substitution_path_safety(&entry.document, &reference, entry.context)
                .map_err(PrepareError::Rule)?;
            // Every in-memory class reads its bytes from the verified
            // store: the `StoreInconsistent` guard applies to all four,
            // so an unreadable substitution target never reaches a
            // registry or a rewritten site. This branch serves the
            // in-memory partition only: `is_in_memory_class`
            // (`policy.rs:162-166`) admits exactly the proto, xslt, xsd,
            // and sql classes — never `SECRET_ASSET_CLASS` — so a secret
            // target always partitions to the disk branch and site 6.
            let Some(bytes) = store.read(&entry.asset) else {
                return Err(PrepareError::StoreInconsistent(format!(
                    "substitution target {} is unreadable",
                    asset_diagnostic_path(&store.index.entries, &entry.asset)
                )));
            };
            camel_component_api::embedded_assets::register(&entry.asset, bytes.to_vec());
            // The grpc build additionally feeds the proto compiler's own
            // registry: its resolver reads that registry, not the shared
            // one.
            #[cfg(feature = "grpc")]
            if class == super::policy::PROTO_ASSET_CLASS {
                camel_proto_compiler::embedded::register(&entry.asset, bytes.to_vec());
            }
            push_replacement(&mut sites, entry, &reference);
        } else {
            disk_targets.push((entry, rel, class));
        }
    }

    // A disk-written class exists, so a writable temp location is
    // required: the read-only contract's materialized-class side. An
    // artifact carrying only in-memory classes never reaches this
    // branch.
    let materialization = if disk_targets.is_empty() {
        None
    } else {
        let first_class = disk_targets[0].2.clone();
        Some(
            super::materialize::Materialization::create_with_candidates(candidates).map_err(
                |source| PrepareError::TempUnavailable {
                    class: first_class,
                    source,
                },
            )?,
        )
    };

    if let Some(materialization) = &materialization {
        // Path-safety rule at EVERY disk site before anything is written.
        for (entry, rel, _class) in &disk_targets {
            let confined_path = materialization
                .confined_path(rel)
                .map_err(PrepareError::Materialize)?;
            let Some(confined) = confined_path.to_str() else {
                return Err(PrepareError::Rule(CompileError::InvalidDocument(format!(
                    "substitution path-safety rule violation at site '{}': the confined path is \
                     not valid UTF-8",
                    entry.document
                ))));
            };
            enforce_substitution_path_safety(&entry.document, confined, entry.context)
                .map_err(PrepareError::Rule)?;
            push_replacement(&mut sites, entry, confined);
        }

        // Write exactly the targeted assets (deduped), never the whole
        // store.
        let mut written: Vec<&str> = Vec::new();
        for (entry, rel, _class) in &disk_targets {
            if written.contains(&entry.asset.as_str()) {
                continue;
            }
            let Some(bytes) = store.read(&entry.asset) else {
                return Err(PrepareError::StoreInconsistent(format!(
                    "substitution target {} is unreadable",
                    asset_diagnostic_path(&store.index.entries, &entry.asset)
                )));
            };
            materialization
                .write(rel, bytes)
                .map_err(PrepareError::Materialize)?;
            written.push(entry.asset.as_str());
        }
    }

    rewrite_store_entries(store, &sites).map_err(PrepareError::Rule)?;
    Ok(materialization)
}
