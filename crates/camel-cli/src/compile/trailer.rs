//! Deterministic EOF trailer codec for compiled artifacts.
//!
//! Artifacts append `CAMELTR1 || content || index || manifest || footer`;
//! the exact 76-byte footer is `CAMELTR1` magic (8), little-endian `u16`
//! version 2, `u8` kind (`1=route`, `2=job`), zero flags `u8`, little-endian
//! `u64` content length, `u64` index length, `u64` manifest length, 32-byte
//! BLAKE3, and terminal `CAMELTR1` magic (8). The leading magic keeps the
//! family marker so a marked artifact is recognized and an unsupported
//! version is rejected instead of being treated as a trailer-free executable.
//!
//! The v2 checksum domain is ASCII `rust-camel-trailer-v2`, one `0x00`
//! byte, then the little-endian encoded version, kind, and length fields,
//! followed by content/index/manifest. Both magic fields and the flags
//! byte are excluded.
//!
//! The version-1 framing (`payload || manifest || 68-byte footer`) is
//! deleted. Only its footer length survives, so a marked v1 image
//! tombstones with [`TrailerError::InvalidVersion`] naming version 1 and
//! the recompile remedy instead of adapting to a one-entry store.
//!
//! Decode distinguishes an absent trailer (no exact terminal magic — the
//! image is indistinguishable from a trailer-free executable and the caller
//! falls through to normal CLI behavior) from marked corruption (terminal
//! magic present but any field, bound, or checksum invalid — fail closed).
//! A marked footer carrying any version other than 2 fails closed with that
//! unsupported version named. A v2 decode applies
//! the strict version-matched manifest rules (schema 3 — the asset-aware
//! form with `asset_class`, the secret-material `class`, null paths for
//! secret-class entries, `total_embedded_bytes`, and `artifact_kind` —
//! schema 4 (r4sign) — the schema-3 fields plus the mandatory `signing`
//! block — and schema 5 (keypin) — the schema-4 signing block plus the
//! mandatory `freshness` marker — each with typed required fields, no
//! unknown fields, and canonical embedded digests; the removed schemas 1
//! and 2, and the schema-less legacy form, fail their tombstones), validates
//! the content/index sections through the canonical
//! `VirtualDocumentStore` decoder, enforces the schema pairing
//! (manifest 3, 4, or 5 ⇔ store 2 — defense in depth behind the manifest
//! and store validators, since removed schemas never reach it) and
//! the typed reference
//! invariants (entry point, configuration references, and source plan must
//! agree with the artifact kind), and enforces manifest/store agreement
//! (the manifest source name is the store entry point; every
//! `embedded_files` entry mirrors one store entry by position with the
//! matching content digest, and the entry path is exposed exactly when
//! the class is public — secret-class entries withhold it) before the
//! image is accepted.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

use super::CompileError;
use super::manifest;
use super::store::StoreIndex;

/// Leading and terminal footer magic.
pub const MAGIC: [u8; 8] = *b"CAMELTR1";

/// Exact v1 footer size in bytes. v1 framing is otherwise deleted; the
/// length survives only so a marked v1 image is recognized and tombstoned
/// with [`TrailerError::InvalidVersion`] instead of being misparsed.
const FOOTER_LEN_V1: usize = 68;

/// Exact v2 footer size in bytes: magic (8), version (2), kind (1), flags
/// (1), three lengths (24), BLAKE3 (32), terminal magic (8).
pub const FOOTER_LEN_V2: usize = 76;

/// Trailer format version written by `encode_v2` and required by the v2
/// branch of `decode_artifact`.
pub const FORMAT_VERSION_V2: u16 = 2;

/// ASCII domain separator prefixed to every v2 checksum input.
const CHECKSUM_DOMAIN_V2: &[u8] = b"rust-camel-trailer-v2";

/// Default value of the configurable aggregate payload cap
/// (`--max-payload-bytes`, 16 MiB). Not an enforcement constant: the cap
/// the compiler enforces is the one the operator configured, threaded to
/// the single aggregation point in [`normalize_documents`] plus the
/// combined document-plus-asset check in `crate::compile::sources`.
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

/// The kind of document embedded in an artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrailerKind {
    /// A single route document (`*.yaml`/`*.json`).
    Route,
    /// A single job document (`*.job.yaml`).
    Job,
}

impl TrailerKind {
    /// Footer discriminator byte (`1=route`, `2=job`).
    pub fn disc(self) -> u8 {
        match self {
            Self::Route => 1,
            Self::Job => 2,
        }
    }

    /// Inverse of [`TrailerKind::disc`].
    pub fn from_disc(disc: u8) -> Option<Self> {
        match disc {
            1 => Some(Self::Route),
            2 => Some(Self::Job),
            _ => None,
        }
    }

    /// Canonical lowercase name used in the manifest JSON and reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Route => "route",
            Self::Job => "job",
        }
    }

    /// Inverse of [`TrailerKind::as_str`].
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "route" => Some(Self::Route),
            "job" => Some(Self::Job),
            _ => None,
        }
    }
}

/// Trailer decode failure. Every variant is a MARKED corruption: the terminal
/// magic was present, so the caller must fail closed instead of falling back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrailerError {
    /// Terminal magic present but fewer than [`FOOTER_LEN_V2`] trailing bytes.
    Truncated,
    /// Leading footer magic is not [`MAGIC`].
    InvalidMagic,
    /// Footer declares an unsupported artifact version (the removed v1
    /// framing tombstones here).
    InvalidVersion(u16),
    /// Footer kind byte is neither `1` nor `2`.
    InvalidKind(u8),
    /// v2 flags byte is not zero.
    InvalidFlags(u8),
    /// Payload and manifest lengths overflow when added.
    LengthOverflow,
    /// Payload and manifest lengths exceed the bytes preceding the footer.
    LengthOutOfBounds,
    /// BLAKE3 checksum does not match the recomputed domain hash.
    ChecksumMismatch,
    /// Footer kind disagrees with the manifest JSON `kind` field.
    KindMismatch,
    /// Manifest is not JSON with a recognizable `kind` field.
    InvalidManifest,
    /// Manifest fails the strict field rules of its declared schema (for
    /// example a schema-3 manifest without `embedded_files` or a required
    /// typed string field).
    InvalidManifestFields(String),
    /// Manifest declares a `manifest_schema` the reader does not support,
    /// including the removed schemas 1 and 2.
    InvalidManifestSchema(u64),
    /// Manifest schema is not an accepted pair of the store index schema
    /// (store 2 pairs with manifest 3, 4, or 5). Checked only when both
    /// schemas are known values.
    InvalidSchemaPairing {
        /// The decoded store index schema.
        store_schema: u64,
        /// The declared manifest schema.
        manifest_schema: u64,
        /// The manifest schemas the store schema accepts.
        accepted_manifest_schemas: &'static [u64],
    },
    /// Embedded store content or index is invalid.
    InvalidStore(String),
}

impl fmt::Display for TrailerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(
                f,
                "trailer is truncated (terminal magic present, footer incomplete)"
            ),
            Self::InvalidMagic => write!(f, "trailer header magic is not {MAGIC:?}"),
            Self::InvalidVersion(v) => write!(
                f,
                "unsupported compiled artifact version {v}: recompile from source with this \
                 version (camel compile)"
            ),
            Self::InvalidKind(k) => write!(f, "invalid trailer kind byte {k}"),
            Self::InvalidFlags(flags) => {
                write!(f, "trailer flags byte is {flags}, must be zero")
            }
            Self::LengthOverflow => write!(f, "trailer length fields overflow"),
            Self::LengthOutOfBounds => write!(f, "trailer lengths exceed the artifact size"),
            Self::ChecksumMismatch => write!(f, "trailer checksum mismatch"),
            Self::KindMismatch => write!(f, "footer kind does not match the manifest kind"),
            Self::InvalidManifest => write!(f, "trailer manifest is not valid manifest JSON"),
            Self::InvalidManifestFields(reason) => {
                write!(f, "manifest does not satisfy its schema: {reason}")
            }
            Self::InvalidManifestSchema(schema) => write!(
                f,
                "unsupported manifest schema {schema}: recompile from source with this version \
                 (camel compile)"
            ),
            Self::InvalidSchemaPairing {
                store_schema,
                manifest_schema,
                accepted_manifest_schemas,
            } => write!(
                f,
                "manifest schema {manifest_schema} is not a pair of store schema \
                 {store_schema}: store schema {store_schema} requires manifest schema {}",
                schema_set(accepted_manifest_schemas)
            ),
            Self::InvalidStore(reason) => write!(f, "embedded store is invalid: {reason}"),
        }
    }
}

impl std::error::Error for TrailerError {}

/// A v2 artifact's three sections in encoded order: content (the store's
/// document bytes), index (canonical store-index JSON), and manifest
/// (canonical operational-manifest JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrailerV2 {
    pub kind: TrailerKind,
    pub content: Vec<u8>,
    pub index: Vec<u8>,
    pub manifest: Vec<u8>,
}

/// Build the v2 checksum domain bytes: `rust-camel-trailer-v2`, `0x00`, then
/// the little-endian version/kind/content/index/manifest lengths, then
/// content, index, and manifest. Magic fields and the flags byte are
/// excluded. Lengths are derived from the section slices; on the decode
/// path they equal the footer fields because the sections were sliced with
/// exactly those bounds.
fn checksum_domain_v2(
    version: u16,
    kind: u8,
    content: &[u8],
    index: &[u8],
    manifest: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(
        CHECKSUM_DOMAIN_V2.len()
            + 1
            + 2
            + 1
            + 8
            + 8
            + 8
            + content.len()
            + index.len()
            + manifest.len(),
    );
    buf.extend_from_slice(CHECKSUM_DOMAIN_V2);
    buf.push(0x00);
    buf.extend_from_slice(&version.to_le_bytes());
    buf.push(kind);
    buf.extend_from_slice(&(content.len() as u64).to_le_bytes());
    buf.extend_from_slice(&(index.len() as u64).to_le_bytes());
    buf.extend_from_slice(&(manifest.len() as u64).to_le_bytes());
    buf.extend_from_slice(content);
    buf.extend_from_slice(index);
    buf.extend_from_slice(manifest);
    buf
}

/// Encode a v2 artifact image: `CAMELTR1 || content || index || manifest ||
/// footer` with the exact 76-byte footer.
pub fn encode_v2(trailer: &TrailerV2) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        MAGIC.len()
            + trailer.content.len()
            + trailer.index.len()
            + trailer.manifest.len()
            + FOOTER_LEN_V2,
    );
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&trailer.content);
    out.extend_from_slice(&trailer.index);
    out.extend_from_slice(&trailer.manifest);

    let mut footer = [0u8; FOOTER_LEN_V2];
    footer[0..8].copy_from_slice(&MAGIC);
    footer[8..10].copy_from_slice(&FORMAT_VERSION_V2.to_le_bytes());
    footer[10] = trailer.kind.disc();
    // footer[11]: flags byte stays zero.
    footer[12..20].copy_from_slice(&(trailer.content.len() as u64).to_le_bytes());
    footer[20..28].copy_from_slice(&(trailer.index.len() as u64).to_le_bytes());
    footer[28..36].copy_from_slice(&(trailer.manifest.len() as u64).to_le_bytes());
    let checksum = blake3::hash(&checksum_domain_v2(
        FORMAT_VERSION_V2,
        trailer.kind.disc(),
        &trailer.content,
        &trailer.index,
        &trailer.manifest,
    ));
    footer[36..68].copy_from_slice(checksum.as_bytes());
    footer[68..76].copy_from_slice(&MAGIC);
    out.extend_from_slice(&footer);
    out
}

/// Decode a v2 artifact image whose terminal magic is already present.
///
/// The caller has verified the image ends with the exact terminal magic, so
/// every failure here is marked corruption. Beyond framing, checksum, and
/// manifest validation, the content/index sections are decoded through the
/// canonical store decoder and the typed reference invariants are enforced
/// before the image is accepted.
fn decode_v2_marked(bytes: &[u8]) -> Result<TrailerV2, TrailerError> {
    if bytes.len() < FOOTER_LEN_V2 {
        return Err(TrailerError::Truncated);
    }
    let footer = &bytes[bytes.len() - FOOTER_LEN_V2..];

    if footer[0..8] != MAGIC {
        return Err(TrailerError::InvalidMagic);
    }
    let mut field2 = [0u8; 2];
    field2.copy_from_slice(&footer[8..10]);
    let version = u16::from_le_bytes(field2);
    if version != FORMAT_VERSION_V2 {
        return Err(TrailerError::InvalidVersion(version));
    }
    let kind_disc = footer[10];
    let kind = TrailerKind::from_disc(kind_disc).ok_or(TrailerError::InvalidKind(kind_disc))?;
    let flags = footer[11];
    if flags != 0 {
        return Err(TrailerError::InvalidFlags(flags));
    }

    let mut field8 = [0u8; 8];
    field8.copy_from_slice(&footer[12..20]);
    let content_len = u64::from_le_bytes(field8);
    field8.copy_from_slice(&footer[20..28]);
    let index_len = u64::from_le_bytes(field8);
    field8.copy_from_slice(&footer[28..36]);
    let manifest_len = u64::from_le_bytes(field8);

    let total_len = content_len
        .checked_add(index_len)
        .and_then(|len| len.checked_add(manifest_len))
        .ok_or(TrailerError::LengthOverflow)?;
    let data_end = bytes.len() - FOOTER_LEN_V2;
    if total_len > data_end as u64 {
        return Err(TrailerError::LengthOutOfBounds);
    }

    // Bounded by `data_end`, so the usize casts cannot truncate.
    let content_start = data_end - total_len as usize;
    let content_end = content_start + content_len as usize;
    let index_end = content_end + index_len as usize;
    let content = &bytes[content_start..content_end];
    let index = &bytes[content_end..index_end];
    let manifest = &bytes[index_end..data_end];

    // Image framing: the v2 region opens with the family magic right
    // before the content. The checksum excludes both magic fields, so this
    // check is what catches leading-magic tampering.
    if content_start < MAGIC.len() || bytes[content_start - MAGIC.len()..content_start] != MAGIC {
        return Err(TrailerError::InvalidMagic);
    }

    let checksum = blake3::hash(&checksum_domain_v2(
        version, kind_disc, content, index, manifest,
    ));
    if checksum.as_bytes() != &footer[36..68] {
        return Err(TrailerError::ChecksumMismatch);
    }

    let manifest_kind = manifest::validate_manifest(manifest)?;
    if manifest_kind != kind {
        return Err(TrailerError::KindMismatch);
    }

    // Content/index validation through the canonical store decoder, then
    // the schema pairing and typed reference invariants: a
    // checksum-consistent image with an inconsistent store still fails
    // closed, by name. The pairing check runs AFTER the store decode (the
    // only site that knows both schemas) and only when both schemas are
    // known values — an unknown store or manifest schema is named by its
    // own decoder first.
    let decoded_index = StoreIndex::decode(index, content.len())
        .map_err(|e| TrailerError::InvalidStore(e.to_string()))?;
    enforce_schema_pairing(&decoded_index, manifest)?;
    super::store::validate_typed_references(&decoded_index, kind)
        .map_err(|e| TrailerError::InvalidStore(e.to_string()))?;

    // Manifest/store agreement: the manifest must describe the very store
    // embedded next to it — same entries in the same canonical order, with
    // matching kinds, lengths, and content digests.
    validate_manifest_store_agreement(manifest, content, &decoded_index)?;

    Ok(TrailerV2 {
        kind,
        content: content.to_vec(),
        index: index.to_vec(),
        manifest: manifest.to_vec(),
    })
}

/// Enforce the v2 schema pairing (r2embed Task 2.2, design "nit a";
/// widened by r4sign Task 1.2 and keypin Task 2.1): `manifest_schema: 3`
/// (unsigned), `manifest_schema: 4` (signed), or `manifest_schema: 5`
/// (signed freshness) is valid only with `store_schema: 2`, because the
/// substitution table and asset classes only exist when both halves
/// evolve together. This check is defense in depth behind the manifest
/// and store validators: `validate_manifest` tombstones every schema
/// other than 3, 4, and 5 (including the removed schemas 1 and 2) before
/// the store decode, and `StoreIndex::decode` names an unsupported store
/// schema first. It runs AFTER `StoreIndex::decode`, so the only
/// surviving case is a current manifest beside a store schema this arm
/// does not accept; the fail-closed `other` arm rejects that pairing.
fn enforce_schema_pairing(index: &StoreIndex, manifest: &[u8]) -> Result<(), TrailerError> {
    let value: serde_json::Value =
        serde_json::from_slice(manifest).map_err(|_| TrailerError::InvalidManifest)?;
    let schema = manifest::manifest_schema_of(&value).map_err(|_| TrailerError::InvalidManifest)?;
    let accepted: &'static [u64] = match index.store_schema {
        2 => &[
            manifest::MANIFEST_SCHEMA,
            manifest::MANIFEST_SCHEMA_V4,
            manifest::MANIFEST_SCHEMA_V5,
        ],
        // Unreachable through `decode_v2_marked` (the store decoder fails
        // closed on any other schema first); kept fail-closed for defense
        // in depth so a hand-routed index cannot bypass the pairing. The
        // removed store-1/manifest-2 arm is gone.
        other => {
            return Err(TrailerError::InvalidStore(format!(
                "unsupported store schema {other}"
            )));
        }
    };
    if !accepted.contains(&schema) {
        return Err(TrailerError::InvalidSchemaPairing {
            store_schema: index.store_schema,
            manifest_schema: schema,
            accepted_manifest_schemas: accepted,
        });
    }
    Ok(())
}

/// Human-readable schema-set list for the pairing diagnostic: `3, 4, or 5`.
fn schema_set(schemas: &[u64]) -> String {
    schemas
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(" or ")
}

/// Enforce v2 manifest/store agreement: the manifest `source_name`
/// is the store `entry_point`, every `embedded_files` entry mirrors one
/// store entry by position (kind, length, and content digest are always
/// compared), and the path rule follows the secret-material class: a
/// `public` entry carries its path and it equals the store entry path, a
/// `secret` entry withholds it (`path: null` — the digest-only exposure
/// of bd rc-p823t), so `path` is null if and only if the class is
/// `secret`. The manifest was already parsed under the strict per-schema
/// field rules; this closes the loop to the content/index sections so a
/// checksum-consistent image whose manifest describes a different store
/// still fails closed, by name.
fn validate_manifest_store_agreement(
    manifest: &[u8],
    content: &[u8],
    index: &StoreIndex,
) -> Result<(), TrailerError> {
    let parsed = manifest::Manifest::from_canonical_json(manifest)
        .map_err(|e| TrailerError::InvalidManifestFields(e.to_string()))?;
    if parsed.source_name != index.entry_point {
        return Err(TrailerError::InvalidManifestFields(format!(
            "manifest source_name {:?} is not the store entry point {:?}",
            parsed.source_name, index.entry_point
        )));
    }
    if parsed.embedded_files.len() != index.entries.len() {
        return Err(TrailerError::InvalidManifestFields(format!(
            "embedded_files lists {} entries, the store index carries {}",
            parsed.embedded_files.len(),
            index.entries.len()
        )));
    }
    for (file, entry) in parsed.embedded_files.iter().zip(&index.entries) {
        if file.kind != entry.kind || file.length != entry.length {
            let displayed = if super::policy::is_secret_asset_class(entry.asset_class.as_deref()) {
                camel_bundles::SECRET_ASSET_LABEL.to_string()
            } else {
                entry.path.clone()
            };
            return Err(TrailerError::InvalidManifestFields(format!(
                "embedded_files entry for {:?} disagrees with the store entry kind/length",
                displayed
            )));
        }
        match file.class {
            manifest::ManifestClass::Secret => {
                if let Some(path) = &file.path {
                    // allow-secret: names the class and path, never a value.
                    return Err(TrailerError::InvalidManifestFields(format!(
                        "embedded_files entry for {:?} is class secret but carries the path \
                         {:?}: secret entries must withhold their path",
                        entry.path, path
                    )));
                }
            }
            manifest::ManifestClass::Public => match &file.path {
                Some(path) if path == &entry.path => {}
                Some(path) => {
                    return Err(TrailerError::InvalidManifestFields(format!(
                        "embedded_files path {:?} disagrees with the store entry path {:?}",
                        super::runtime::asset_diagnostic_path(&index.entries, path),
                        super::runtime::asset_diagnostic_path(&index.entries, &entry.path)
                    )));
                }
                None => {
                    return Err(TrailerError::InvalidManifestFields(format!(
                        "embedded_files entry for {:?} is class public but carries no path: \
                         public entries must carry their path",
                        entry.path
                    )));
                }
            },
        }
        let range = entry.offset as usize..(entry.offset + entry.length) as usize;
        let Some(bytes) = content.get(range) else {
            return Err(TrailerError::InvalidStore(
                "entry range is out of content bounds".to_string(),
            ));
        };
        if file.digest != blake3::hash(bytes).to_hex().to_string() {
            let displayed = if super::policy::is_secret_asset_class(entry.asset_class.as_deref()) {
                camel_bundles::SECRET_ASSET_LABEL.to_string()
            } else {
                entry.path.clone()
            };
            return Err(TrailerError::InvalidManifestFields(format!(
                "embedded_files digest for {:?} does not match the store content",
                displayed
            )));
        }
    }
    Ok(())
}

/// Decode an artifact image with v2-reader semantics.
///
/// Returns `Ok(None)` when the image cannot contain a trailer (shorter than
/// the magic, or the final 8 bytes are not the exact terminal magic).
/// Otherwise the version is taken from the candidate 76-byte footer window:
/// a window declaring version 2 decodes through the v2 codec. A window
/// declaring any other version fails closed with
/// [`TrailerError::InvalidVersion`] naming the declared version. When the
/// last `FOOTER_LEN_V1` bytes open with the family magic, that footer
/// declares the version, so a genuine v1 image tombstones as version 1
/// instead of surfacing a nonsense version aliased from its magic bytes.
/// The version-1 framing is otherwise deleted: no v1 payload, manifest, or
/// checksum is parsed and no one-entry store is adapted. The tombstone error
/// is payload-free.
///
/// The probe-tail equivalence is preserved: every byte this function reads
/// lies in the footer window or the `FOOTER_LEN_V1` tail, both of which
/// [`read_probe_tail`] always returns.
pub fn decode_artifact(bytes: &[u8]) -> Result<Option<TrailerV2>, TrailerError> {
    if bytes.len() < MAGIC.len() || bytes[bytes.len() - MAGIC.len()..] != MAGIC {
        return Ok(None);
    }
    if bytes.len() >= FOOTER_LEN_V2 {
        let window = &bytes[bytes.len() - FOOTER_LEN_V2..];
        let version = u16::from_le_bytes([window[8], window[9]]);
        if version == FORMAT_VERSION_V2 {
            return decode_v2_marked(bytes).map(Some);
        }
        if let Some(declared) = declared_v1_version(bytes) {
            return Err(TrailerError::InvalidVersion(declared));
        }
        return Err(TrailerError::InvalidVersion(version));
    }
    // A marked image shorter than the v2 window: only a complete v1-shaped
    // footer can name a version; anything else is marked truncation.
    if let Some(declared) = declared_v1_version(bytes) {
        return Err(TrailerError::InvalidVersion(declared));
    }
    Err(TrailerError::Truncated)
}

/// The version declared by a v1-shaped footer (the last [`FOOTER_LEN_V1`]
/// bytes opening with [`MAGIC`]), if the image is long enough to carry one.
fn declared_v1_version(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < FOOTER_LEN_V1 {
        return None;
    }
    let footer = &bytes[bytes.len() - FOOTER_LEN_V1..];
    if footer[..MAGIC.len()] != MAGIC {
        return None;
    }
    Some(u16::from_le_bytes([footer[8], footer[9]]))
}

/// Read the smallest tail slice of an image that carries every byte
/// [`decode_artifact`] may inspect, so a startup probe never reads the
/// whole executable (rc-j329x: the previous whole-image read cost ~80 ms
/// and one-binary-size RSS allocation on every CLI invocation of a
/// ~100 MB image, including `--help`).
///
/// Equivalence contract with `decode_artifact(&whole_image)`:
///
/// - terminal magic absent → `Ok(None)`; the probe reads at most
///   [`FOOTER_LEN_V2`] bytes, never the image body;
/// - terminal magic present → `Ok(Some(tail))` where `tail` covers the
///   footer plus every declared section (v2 also its leading magic), so
///   `decode_artifact(&tail)` returns exactly what the whole image
///   returns: valid trailers decode identically because all framing
///   arithmetic is relative to the image end, and marked corruption
///   fails closed through the same error paths;
/// - a declared span wider than the image clamps to the image length,
///   and `decode_artifact` then reports the same out-of-bounds
///   corruption it reports on the full image.
///
/// The span floor at the footer-window length keeps the tail at least
/// as wide as the dispatch window, so `decode_artifact(&tail)` walks
/// the same version-dispatch path as the whole image.
pub fn read_probe_tail<R: Read + Seek>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let len = reader.seek(SeekFrom::End(0))?;
    let footer_win = read_tail(reader, len, FOOTER_LEN_V2 as u64)?;
    if footer_win.len() < MAGIC.len() || footer_win[footer_win.len() - MAGIC.len()..] != MAGIC {
        return Ok(None);
    }
    let span = probe_declared_span(&footer_win)
        .min(len)
        .max(footer_win.len() as u64);
    Ok(Some(read_tail(reader, len, span)?))
}

/// One seek-plus-read of the last `want` bytes of a `len`-byte image.
fn read_tail<R: Read + Seek>(reader: &mut R, len: u64, want: u64) -> io::Result<Vec<u8>> {
    let take = want.min(len);
    reader.seek(SeekFrom::End(-(take as i64)))?;
    let mut buf = vec![0u8; take as usize];
    reader.read_exact(&mut buf)?;
    Ok(buf)
}

/// Footer-relative span arithmetic for a marked image (terminal magic
/// present): mirror the [`decode_artifact`] dispatch to derive the exact
/// byte span the declared trailer occupies, without trusting the
/// declaration. Saturating sums keep a corrupt length field from
/// panicking; the clamp in [`read_probe_tail`] turns an oversized span
/// into a full-image read that `decode_artifact` then rejects as
/// out-of-bounds, exactly as it does today.
fn probe_declared_span(footer_win: &[u8]) -> u64 {
    if footer_win.len() < FOOTER_LEN_V2 {
        // Short marked image: the whole image is the only candidate tail.
        return footer_win.len() as u64;
    }
    let version = u16::from_le_bytes([footer_win[8], footer_win[9]]);
    if version == FORMAT_VERSION_V2 {
        let sections = le_u64(&footer_win[12..20])
            .saturating_add(le_u64(&footer_win[20..28]))
            .saturating_add(le_u64(&footer_win[28..36]));
        return sections.saturating_add(FOOTER_LEN_V2 as u64 + MAGIC.len() as u64);
    }
    // Unsupported versions — including a v1-shaped footer — tombstone on
    // the footer window alone; no section bytes are needed. The
    // `read_probe_tail` floor keeps the tail at least this wide.
    FOOTER_LEN_V2 as u64
}

/// Little-endian `u64` from the first 8 bytes of `win`.
fn le_u64(win: &[u8]) -> u64 {
    let mut field8 = [0u8; 8];
    field8.copy_from_slice(&win[..8]);
    u64::from_le_bytes(field8)
}

/// Normalize raw document bytes for embedding: valid UTF-8 only, remove one
/// leading BOM, convert CRLF and lone CR to LF, and preserve
/// terminal-newline state. Pure normalization — the payload cap is the
/// configured knob, enforced once on the aggregate.
pub fn normalize_document(bytes: &[u8]) -> Result<String, CompileError> {
    let text = std::str::from_utf8(bytes).map_err(|_| CompileError::InvalidUtf8)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // CRLF first, then any surviving lone CR; a terminal newline maps to a
    // terminal LF, and a document without one stays without one.
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Enforce the configured aggregate payload cap over `total_bytes` of
/// embedded payload. This is the single bound the compile enforces: the
/// caller passes the aggregate of normalized document bytes plus verbatim
/// asset bytes; the reader enforces no cap (decode validates lengths
/// against file bounds and checksum).
pub fn enforce_payload_cap(total_bytes: u64, max_payload_bytes: u64) -> Result<(), CompileError> {
    if total_bytes > max_payload_bytes {
        return Err(CompileError::PayloadTooLarge {
            total: total_bytes,
            cap: max_payload_bytes,
        });
    }
    Ok(())
}

/// Normalize a set of documents with [`normalize_document`] and enforce the
/// AGGREGATE `max_payload_bytes` limit across all embedded document bytes:
/// the sum of normalized byte lengths must not exceed the configured cap,
/// so no single document can smuggle an artifact past the cap by splitting
/// it. Normalization rules are byte-for-byte the per-document rules: valid
/// UTF-8 only, one BOM removed, CRLF and lone CR converted to LF,
/// terminal-newline state preserved.
pub fn normalize_documents(
    documents: &[&[u8]],
    max_payload_bytes: u64,
) -> Result<Vec<String>, CompileError> {
    let mut normalized = Vec::with_capacity(documents.len());
    let mut total = 0u64;
    for document in documents {
        let text = normalize_document(document)?;
        total = total.saturating_add(u64::try_from(text.len()).unwrap_or(u64::MAX));
        normalized.push(text);
    }
    enforce_payload_cap(total, max_payload_bytes)?;
    Ok(normalized)
}

// ---------------------------------------------------------------------------
// Tests. The six blessed tests live at MODULE level (not in a nested `mod
// tests`) so the mandated filter commands
// `cargo test -p camel-cli --lib compile::trailer::<name>` match exactly.
// Extra coverage lives in `mod tests` below.
// ---------------------------------------------------------------------------

#[test]
fn trailer_without_terminal_marker_is_absent() {
    // Ordinary bytes never carried a trailer.
    assert_eq!(decode_artifact(b"an ordinary executable image"), Ok(None));
    // Empty image.
    assert_eq!(decode_artifact(b""), Ok(None));
    // Shorter than the magic.
    assert_eq!(decode_artifact(b"CAMEL"), Ok(None));
    // Truncation that removes the terminal marker: bytes of a valid
    // image survive, but presence is undecidable -> absent.
    let encoded = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: b"content".to_vec(),
        index: b"index".to_vec(),
        manifest: b"{}".to_vec(),
    });
    let truncated = &encoded[..encoded.len() - 4];
    assert_eq!(decode_artifact(truncated), Ok(None));
    // Partial magic lookalike.
    assert_eq!(decode_artifact(b"x\x00CAMELTR"), Ok(None));
}

#[test]
fn normalization_removes_bom_and_normalizes_line_endings() {
    // BOM removed, CRLF and lone CR converted, terminal state preserved
    // (no trailing newline added, none removed).
    let bom = "\u{feff}";
    let input = format!("{bom}a\r\nb\rc");
    assert_eq!(normalize_document(input.as_bytes()), Ok("a\nb\nc".into()));

    // Terminal newline preserved when present.
    assert_eq!(normalize_document(b"x\r\n"), Ok("x\n".into()));
    assert_eq!(normalize_document(b"x"), Ok("x".into()));

    // Invalid UTF-8 is named.
    assert_eq!(
        normalize_document(&[0xFF, 0xFE]),
        Err(CompileError::InvalidUtf8)
    );
}

/// The payload cap is the configured `--max-payload-bytes` knob, enforced
/// by the aggregate normalization pass: an aggregate at the cap passes, one
/// byte over is named with its total and cap, and raising the cap accepts
/// what the smaller cap rejected.
#[test]
fn normalize_documents_enforces_configured_cap() {
    let docs: Vec<&[u8]> = vec![b"one\n", b"two\n"];
    let total = ("one\n".len() + "two\n".len()) as u64;

    // Under a generous cap: both normalize.
    let normalized = normalize_documents(&docs, 1 << 20).expect("under cap");
    assert_eq!(normalized, vec!["one\n", "two\n"]);

    // Exactly at the configured cap passes.
    assert!(normalize_documents(&docs, total).is_ok());

    // One byte over the configured cap is named with the total AND cap.
    assert_eq!(
        normalize_documents(&docs, total - 1),
        Err(CompileError::PayloadTooLarge {
            total,
            cap: total - 1
        })
    );

    // Raising the cap accepts what the smaller cap rejected.
    assert!(normalize_documents(&docs, total + 1).is_ok());
}

/// `Read` wrapper that counts delivered bytes, so the probe tests can pin
/// the bounded-read mechanism (rc-j329x) without any wall-clock assert.
#[cfg(test)]
struct CountingReader<R> {
    inner: R,
    read_bytes: usize,
}

#[cfg(test)]
impl<R: std::io::Read> std::io::Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read_bytes += n;
        Ok(n)
    }
}

#[cfg(test)]
impl<R: std::io::Seek> std::io::Seek for CountingReader<R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

#[cfg(test)]
fn counting<R>(inner: R) -> CountingReader<R> {
    CountingReader {
        inner,
        read_bytes: 0,
    }
}

/// Debug-string comparison: whole-image decode vs tail decode must agree
/// in the `Debug` rendering of their `Result` (value or named error).
#[cfg(test)]
fn assert_tail_decode_matches_whole(tail: &[u8], whole: &[u8]) {
    assert_eq!(
        format!("{:?}", decode_artifact(tail)),
        format!("{:?}", decode_artifact(whole)),
        "bounded tail decode must equal whole-image decode"
    );
}

#[test]
fn probe_tail_plain_image_reads_only_footer_window() {
    // A plain (non-artifact) image: absence after one footer-window read.
    // The bound is the mechanism pin: a regression back to whole-image
    // reads delivers `image.len()` bytes and fails this assert.
    let image = vec![0u8; 4 * 1024 * 1024];
    let mut reader = counting(std::io::Cursor::new(image));
    let tail = read_probe_tail(&mut reader).expect("plain image must probe cleanly");
    assert!(tail.is_none(), "no terminal magic: absence, not corruption");
    assert!(
        reader.read_bytes <= FOOTER_LEN_V2,
        "probe read {} bytes; footer window is {}",
        reader.read_bytes,
        FOOTER_LEN_V2
    );
}

#[test]
fn probe_tail_short_image_is_absence() {
    for short in [0u8, 1, 7] {
        let mut reader = counting(std::io::Cursor::new(vec![0u8; short as usize]));
        let tail = read_probe_tail(&mut reader).expect("short image must probe cleanly");
        assert!(tail.is_none(), "{short}-byte image cannot carry magic");
    }
}

#[test]
fn probe_tail_v2_image_equivalence_and_bound() {
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &["cfg/camel.toml".to_string()],
        &[
            "routes/main.yaml".to_string(),
            "routes/other.yaml".to_string(),
        ],
    )
    .expect("store must build");
    let manifest_struct = sample_manifest(&documents, &store.index);
    let trailer = TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content.clone(),
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: manifest_struct.to_canonical_json().into_bytes(),
    };
    let mut image = vec![0u8; 64 * 1024];
    image.extend_from_slice(&encode_v2(&trailer));
    let mut reader = counting(std::io::Cursor::new(image.clone()));
    let tail = read_probe_tail(&mut reader)
        .expect("marked image must probe cleanly")
        .expect("terminal magic is present");
    assert_tail_decode_matches_whole(&tail, &image);
    // One footer window plus the exact v2 span (footer + leading magic +
    // all three sections) — never the image.
    assert!(
        reader.read_bytes
            <= FOOTER_LEN_V2
                + FOOTER_LEN_V2
                + MAGIC.len()
                + trailer.content.len()
                + trailer.index.len()
                + trailer.manifest.len(),
        "probe read {} bytes",
        reader.read_bytes
    );
}

#[test]
fn probe_tail_marked_corruption_stays_fail_closed() {
    // Checksum-corrupted v2 image: the tail probe must surface Some and
    // the whole-image decode error, never a silent absence.
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &["cfg/camel.toml".to_string()],
        &[
            "routes/main.yaml".to_string(),
            "routes/other.yaml".to_string(),
        ],
    )
    .expect("store must build");
    let manifest_struct = sample_manifest(&documents, &store.index);
    let mut image = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content.clone(),
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: manifest_struct.to_canonical_json().into_bytes(),
    });
    // Corrupt one checksum byte inside the footer, terminal magic intact.
    let last = image.len() - 1;
    image[last - 20] ^= 0xFF;
    let mut reader = counting(std::io::Cursor::new(image.clone()));
    let tail = read_probe_tail(&mut reader)
        .expect("marked image must probe cleanly")
        .expect("terminal magic is present");
    assert_tail_decode_matches_whole(&tail, &image);
    assert!(
        decode_artifact(&tail).is_err(),
        "checksum corruption must fail closed from the tail"
    );
}

#[test]
fn probe_tail_truncated_marked_image_fail_closed() {
    // An image that ends in the terminal magic but is shorter than any
    // footer: whole-image decode reports the named error; the probe
    // must agree.
    let mut image = vec![0u8; 40];
    image.extend_from_slice(&MAGIC);
    let mut reader = counting(std::io::Cursor::new(image.clone()));
    let tail = read_probe_tail(&mut reader)
        .expect("marked image must probe cleanly")
        .expect("terminal magic is present");
    assert_tail_decode_matches_whole(&tail, &image);
    assert!(decode_artifact(&image).is_err());
}

#[test]
fn probe_tail_unsupported_version_without_v1_magic_reads_footer_only() {
    // A marked 76-byte window declaring version 3 whose last-68 bytes
    // do not open with the family magic: decode_artifact fails on the
    // footer window alone (InvalidVersion), so the probe must return
    // exactly that window — never more, never absence.
    let mut window = vec![0u8; FOOTER_LEN_V2];
    window[8..10].copy_from_slice(&3u16.to_le_bytes());
    window[FOOTER_LEN_V2 - MAGIC.len()..].copy_from_slice(&MAGIC);
    let mut image = vec![0u8; 1000];
    image.extend_from_slice(&window);
    let mut reader = counting(std::io::Cursor::new(image.clone()));
    let tail = read_probe_tail(&mut reader)
        .expect("marked image must probe cleanly")
        .expect("terminal magic is present");
    assert_tail_decode_matches_whole(&tail, &image);
    assert!(decode_artifact(&tail).is_err());
    assert!(
        reader.read_bytes <= 2 * FOOTER_LEN_V2,
        "probe read {} bytes; two footer windows suffice",
        reader.read_bytes
    );
}

#[test]
fn probe_tail_overflowing_declared_lengths_fail_closed() {
    // A v2-marked footer whose content length is u64::MAX: the probe's
    // saturating span clamps to the image length (one whole-image read,
    // the corruption ceiling) and decode_artifact reports the same
    // length-overflow error as it does on the full image.
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &["cfg/camel.toml".to_string()],
        &[
            "routes/main.yaml".to_string(),
            "routes/other.yaml".to_string(),
        ],
    )
    .expect("store must build");
    let manifest_struct = sample_manifest(&documents, &store.index);
    let mut image = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content.clone(),
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: manifest_struct.to_canonical_json().into_bytes(),
    });
    let len = image.len();
    // Footer content-length field: last 76 bytes, offset 12..20.
    image[len - FOOTER_LEN_V2 + 12..len - FOOTER_LEN_V2 + 20]
        .copy_from_slice(&u64::MAX.to_le_bytes());
    let mut reader = counting(std::io::Cursor::new(image.clone()));
    let tail = read_probe_tail(&mut reader)
        .expect("marked image must probe cleanly")
        .expect("terminal magic is present");
    assert_tail_decode_matches_whole(&tail, &image);
    assert!(decode_artifact(&tail).is_err());
}

#[test]
fn probe_tail_out_of_bounds_declared_lengths_fail_closed() {
    // A v2-marked footer declaring sections wider than the image (but
    // not u64-overflowing): the clamp yields the whole image and
    // decode_artifact reports LengthOutOfBounds, as on the full image.
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &["cfg/camel.toml".to_string()],
        &[
            "routes/main.yaml".to_string(),
            "routes/other.yaml".to_string(),
        ],
    )
    .expect("store must build");
    let manifest_struct = sample_manifest(&documents, &store.index);
    let mut image = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content.clone(),
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: manifest_struct.to_canonical_json().into_bytes(),
    });
    let len = image.len();
    // Content length far beyond the image, no u64 overflow.
    image[len - FOOTER_LEN_V2 + 12..len - FOOTER_LEN_V2 + 20]
        .copy_from_slice(&(len as u64 * 4).to_le_bytes());
    let mut reader = counting(std::io::Cursor::new(image.clone()));
    let tail = read_probe_tail(&mut reader)
        .expect("marked image must probe cleanly")
        .expect("terminal magic is present");
    assert_tail_decode_matches_whole(&tail, &image);
    assert!(decode_artifact(&tail).is_err());
}

#[test]
fn probe_tail_short_marked_window_between_v1_footer_and_v2_footer() {
    // 68..75-byte image ending in the terminal magic: shorter than the
    // v2 dispatch window, long enough for the v1 footer check — the
    // short-image branch probes the whole image and stays fail-closed.
    let mut image = vec![0u8; 64];
    image.extend_from_slice(&MAGIC);
    let mut reader = counting(std::io::Cursor::new(image.clone()));
    let tail = read_probe_tail(&mut reader)
        .expect("marked image must probe cleanly")
        .expect("terminal magic is present");
    assert_tail_decode_matches_whole(&tail, &image);
    assert!(decode_artifact(&image).is_err());
}

#[cfg(test)]
mod tests {
    use super::super::store::{StoreAsset, StoreDocument};
    use super::*;

    /// Fixture route document shared by the trailer-redaction tests.
    const ROUTE_FIXTURE: &str = "routes:\n- id: a\n  from: timer:a\n  steps:\n    - to: direct:a\n";

    /// Fixed 64-char lowercase hex digest that differs from any fixture
    /// content digest.
    const WRONG_DIGEST: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    /// Private-key-class fixture asset (`tls/server.key`).
    fn secret_asset() -> StoreAsset {
        StoreAsset {
            path: "tls/server.key".to_string(),
            class: Some("private key".to_string()),
            bytes: b"fixture-secret-material-763\n".to_vec(),
        }
    }

    /// Certificate-class fixture asset (`grpc/svc763.crt`).
    fn certificate_asset() -> StoreAsset {
        StoreAsset {
            path: "grpc/svc763.crt".to_string(),
            class: Some("certificate".to_string()),
            bytes: b"fixture-certificate-material-763\n".to_vec(),
        }
    }

    /// Parses the derived manifest through its canonical JSON form so the
    /// redaction tests patch only schema-visible fields.
    fn parsed_manifest(derived: &manifest::Manifest) -> manifest::Manifest {
        manifest::Manifest::from_canonical_json(&derived.to_canonical_json().into_bytes())
            .expect("derived manifest must parse")
    }

    /// Builds a route store embedding the given assets and derives its
    /// unsigned manifest.
    fn asset_store(assets: &[StoreAsset]) -> (VirtualDocumentStore, manifest::Manifest) {
        let documents = [StoreDocument {
            path: "routes/app.yaml".to_string(),
            kind: StoreEntryKind::Route,
            bytes: ROUTE_FIXTURE.as_bytes().to_vec(),
        }];
        let store = VirtualDocumentStore::build_with_assets(
            "routes/app.yaml",
            &documents,
            assets,
            &[],
            &["routes/app.yaml".to_string()],
            &[],
        )
        .expect("store must build");
        let manifest = manifest::derive_for_store(
            &store,
            TrailerKind::Route,
            &[("routes/app.yaml".to_string(), ROUTE_FIXTURE.to_string())],
        )
        .expect("manifest must derive");
        (store, manifest)
    }

    /// Encodes a v2 route image for the store and manifest (checksum
    /// recomputed by `encode_v2`).
    fn encoded_image(
        store: &VirtualDocumentStore,
        manifest_struct: &manifest::Manifest,
    ) -> Vec<u8> {
        encode_v2(&TrailerV2 {
            kind: TrailerKind::Route,
            content: store.content.clone(),
            index: store.index.encode_canonical().expect("index encodes"),
            manifest: manifest_struct.to_canonical_json().into_bytes(),
        })
    }

    /// D2 secret digest mismatch: the paired secret entry decides, so the
    /// diagnostic renders the opaque label instead of the store path.
    #[test]
    fn decode_secret_digest_mismatch_withholds_path() {
        let (store, derived) = asset_store(&[secret_asset()]);
        let mut manifest_struct = parsed_manifest(&derived);
        let secret = manifest_struct
            .embedded_files
            .iter_mut()
            .find(|f| f.kind == StoreEntryKind::Asset)
            .expect("the private-key asset must be listed");
        secret.digest = WRONG_DIGEST.to_string();

        let err = decode_artifact(&encoded_image(&store, &manifest_struct))
            .expect_err("a digest mismatch must fail closed");
        assert!(
            matches!(&err, TrailerError::InvalidManifestFields(_)),
            "unexpected error variant: {err:?}"
        );
        let display = err.to_string();
        assert!(
            display.contains("manifest does not satisfy its schema:"),
            "the diagnostic must carry the schema prefix: {display}"
        );
        assert!(
            display.contains("does not match the store content"),
            "the diagnostic must name the digest mismatch: {display}"
        );
        assert!(
            display.contains(camel_bundles::SECRET_ASSET_LABEL),
            "secret path must render the label: {display}"
        );
        assert!(
            !display.contains("tls/server.key"),
            "secret path must not leak: {display}"
        );
        assert!(
            !display.contains("fixture-secret-material-763"),
            "secret bytes must not leak: {display}"
        );
    }

    /// D2 public control: a public entry's digest mismatch keeps the path.
    #[test]
    fn decode_public_digest_control_keeps_path() {
        let (store, derived) = asset_store(&[certificate_asset()]);
        let mut manifest_struct = parsed_manifest(&derived);
        let public = manifest_struct
            .embedded_files
            .iter_mut()
            .find(|f| f.kind == StoreEntryKind::Asset)
            .expect("the certificate asset must be listed");
        public.digest = WRONG_DIGEST.to_string();

        let err = decode_artifact(&encoded_image(&store, &manifest_struct))
            .expect_err("a digest mismatch must fail closed");
        assert!(
            matches!(&err, TrailerError::InvalidManifestFields(_)),
            "unexpected error variant: {err:?}"
        );
        let display = err.to_string();
        assert!(
            display.contains("grpc/svc763.crt"),
            "public path must stay visible: {display}"
        );
        assert!(
            !display.contains(camel_bundles::SECRET_ASSET_LABEL),
            "public control must not render the label: {display}"
        );
    }

    /// D4 manifest operand: the declared public path names the secret
    /// store entry, which resolves through the full-index lookup to the
    /// opaque label while the public store operand keeps its path.
    #[test]
    fn decode_disagreement_labels_manifest_operand() {
        let (store, derived) = asset_store(&[secret_asset(), certificate_asset()]);
        let mut manifest_struct = parsed_manifest(&derived);
        let row = manifest_struct
            .embedded_files
            .iter_mut()
            .find(|f| f.path.as_deref() == Some("assets/grpc/svc763.crt"))
            .expect("the public certificate row must be listed");
        row.path = Some("assets/tls/server.key".to_string());

        let err = decode_artifact(&encoded_image(&store, &manifest_struct))
            .expect_err("a path disagreement must fail closed");
        assert!(
            matches!(&err, TrailerError::InvalidManifestFields(_)),
            "unexpected error variant: {err:?}"
        );
        let display = err.to_string();
        assert!(
            display.contains("disagrees with the store entry path"),
            "the diagnostic must name the path disagreement: {display}"
        );
        assert!(
            display.contains(camel_bundles::SECRET_ASSET_LABEL),
            "the secret manifest operand must render the label: {display}"
        );
        assert!(
            display.contains("grpc/svc763.crt"),
            "the public store operand must stay visible: {display}"
        );
        assert!(
            !display.contains("tls/server.key"),
            "secret path must not leak: {display}"
        );
    }

    /// D4 paired store operand: the row paired with the secret store entry
    /// is schema-valid public naming the certificate path; the paired
    /// secret entry resolves through the full-index lookup to the label.
    #[test]
    fn decode_disagreement_labels_paired_store_operand() {
        let (store, derived) = asset_store(&[secret_asset(), certificate_asset()]);
        let mut manifest_struct = parsed_manifest(&derived);
        let secret_pos = store
            .index
            .entries
            .iter()
            .position(|entry| entry.path == "assets/tls/server.key")
            .expect("the secret entry must be in the store index");
        let row = &mut manifest_struct.embedded_files[secret_pos];
        row.class = manifest::ManifestClass::Public;
        row.asset_class = Some("certificate".to_string());
        row.path = Some("assets/grpc/svc763.crt".to_string());

        let err = decode_artifact(&encoded_image(&store, &manifest_struct))
            .expect_err("a path disagreement must fail closed");
        assert!(
            matches!(&err, TrailerError::InvalidManifestFields(_)),
            "unexpected error variant: {err:?}"
        );
        let display = err.to_string();
        assert!(
            display.contains("disagrees with the store entry path"),
            "the diagnostic must name the path disagreement: {display}"
        );
        assert!(
            display.contains(camel_bundles::SECRET_ASSET_LABEL),
            "the paired secret store operand must render the label: {display}"
        );
        assert!(
            display.contains("assets/grpc/svc763.crt"),
            "the declared public operand must stay visible: {display}"
        );
        assert!(
            !display.contains("tls/server.key"),
            "secret path must not leak: {display}"
        );
    }

    /// D1 secret length disagreement: the paired entry decides, so the
    /// diagnostic withholds the secret store path.
    #[test]
    fn decode_length_disagreement_withholds_secret_path() {
        let (store, derived) = asset_store(&[secret_asset()]);
        let mut manifest_struct = parsed_manifest(&derived);
        let secret = manifest_struct
            .embedded_files
            .iter_mut()
            .find(|f| f.kind == StoreEntryKind::Asset)
            .expect("the private-key asset must be listed");
        secret.length += 1;
        manifest_struct.total_embedded_bytes += 1;

        let err = decode_artifact(&encoded_image(&store, &manifest_struct))
            .expect_err("a kind/length disagreement must fail closed");
        assert!(
            matches!(&err, TrailerError::InvalidManifestFields(_)),
            "unexpected error variant: {err:?}"
        );
        let display = err.to_string();
        assert!(
            display.contains("disagrees with the store entry kind/length"),
            "the diagnostic must name the kind/length disagreement: {display}"
        );
        assert!(
            display.contains(camel_bundles::SECRET_ASSET_LABEL),
            "secret path must render the label: {display}"
        );
        assert!(
            !display.contains("tls/server.key"),
            "secret path must not leak: {display}"
        );
    }

    /// D1 public control: a length disagreement on the certificate row
    /// keeps its path visible.
    #[test]
    fn decode_length_disagreement_public_control() {
        let (store, derived) = asset_store(&[certificate_asset()]);
        let mut manifest_struct = parsed_manifest(&derived);
        let public = manifest_struct
            .embedded_files
            .iter_mut()
            .find(|f| f.kind == StoreEntryKind::Asset)
            .expect("the certificate asset must be listed");
        public.length += 1;
        manifest_struct.total_embedded_bytes += 1;

        let err = decode_artifact(&encoded_image(&store, &manifest_struct))
            .expect_err("a kind/length disagreement must fail closed");
        assert!(
            matches!(&err, TrailerError::InvalidManifestFields(_)),
            "unexpected error variant: {err:?}"
        );
        let display = err.to_string();
        assert!(
            display.contains("grpc/svc763.crt"),
            "public path must stay visible: {display}"
        );
        assert!(
            !display.contains(camel_bundles::SECRET_ASSET_LABEL),
            "public control must not render the label: {display}"
        );
    }

    /// A v1-shaped footer: magic, the declared version, kind 1 (route),
    /// zero reserved/lengths/checksum, terminal magic. v1 framing is
    /// otherwise deleted; the shape exists only to prove the tombstone.
    fn v1_footer(version: u16) -> [u8; FOOTER_LEN_V1] {
        let mut footer = [0u8; FOOTER_LEN_V1];
        footer[0..MAGIC.len()].copy_from_slice(&MAGIC);
        footer[8..10].copy_from_slice(&version.to_le_bytes());
        footer[10] = TrailerKind::Route.disc();
        footer[FOOTER_LEN_V1 - MAGIC.len()..].copy_from_slice(&MAGIC);
        footer
    }

    #[test]
    fn v1_trailer_is_a_tombstone_naming_version_one() {
        let mut image = b"arbitrary payload bytes".to_vec();
        image.extend_from_slice(&v1_footer(1));

        let err = decode_artifact(&image).expect_err("a v1 image must not decode");
        assert_eq!(err, TrailerError::InvalidVersion(1));
        let message = err.to_string();
        assert!(
            message.contains("unsupported compiled artifact version 1"),
            "the tombstone must name version 1: {message}"
        );
        assert!(
            message.contains("recompile from source with this version"),
            "the tombstone must carry the remedy: {message}"
        );
        assert!(
            message.contains("camel compile"),
            "the tombstone must name the command: {message}"
        );
        assert!(
            !message.contains("arbitrary payload bytes"),
            "the tombstone must be payload-free: {message}"
        );
    }

    #[test]
    fn unsupported_version_without_v1_footer_names_declared_version() {
        let mut image = vec![0u8; 1000];
        let mut window = [0u8; FOOTER_LEN_V2];
        window[8..10].copy_from_slice(&9u16.to_le_bytes());
        window[FOOTER_LEN_V2 - MAGIC.len()..].copy_from_slice(&MAGIC);
        image.extend_from_slice(&window);

        let err = decode_artifact(&image).expect_err("version 9 must not decode");
        assert_eq!(err, TrailerError::InvalidVersion(9));
        let message = err.to_string();
        assert!(
            message.contains("unsupported compiled artifact version 9"),
            "the tombstone must name version 9: {message}"
        );
        assert!(
            message.contains("recompile from source with this version"),
            "the tombstone must carry the remedy: {message}"
        );
    }

    #[test]
    fn probe_tail_v1_image_tombstone_equivalence() {
        let mut image = vec![0u8; 64 * 1024];
        image.extend_from_slice(b"arbitrary payload bytes");
        image.extend_from_slice(&v1_footer(1));

        let mut reader = counting(std::io::Cursor::new(image.clone()));
        let tail = read_probe_tail(&mut reader)
            .expect("marked image must probe cleanly")
            .expect("terminal magic is present");

        let from_tail = decode_artifact(&tail);
        let from_whole = decode_artifact(&image);
        assert_eq!(from_tail, Err(TrailerError::InvalidVersion(1)));
        assert_eq!(
            from_tail, from_whole,
            "bounded tail decode must equal whole-image decode"
        );
    }

    #[test]
    fn v2_round_trip_still_decodes() {
        let documents = sample_documents();
        let store = VirtualDocumentStore::build(
            "routes/main.yaml",
            &documents,
            &["cfg/camel.toml".to_string()],
            &[
                "routes/main.yaml".to_string(),
                "routes/other.yaml".to_string(),
            ],
        )
        .expect("store must build");
        let trailer = TrailerV2 {
            kind: TrailerKind::Route,
            content: store.content.clone(),
            index: store.index.encode_canonical().expect("index encodes"),
            manifest: sample_manifest(&documents, &store.index)
                .to_canonical_json()
                .into_bytes(),
        };

        let decoded = decode_artifact(&encode_v2(&trailer))
            .expect("valid v2 image must decode")
            .expect("terminal magic must mark the trailer present");
        assert_eq!(decoded, trailer);
    }

    #[test]
    fn trailer_free_image_still_falls_through() {
        assert_eq!(
            decode_artifact(b"an ordinary executable image"),
            Ok(None),
            "no terminal magic is absence, not corruption"
        );
        assert_eq!(decode_artifact(b"CAMEL"), Ok(None));
    }

    /// bd rc-n6dof: the store-1 pairing arm is gone. The removed
    /// store-1/manifest-2 pair surfaces the manifest-schema tombstone,
    /// because manifest validation precedes the store decode; if the
    /// pairing check is reached directly with a store-1 index it falls
    /// through the fail-closed store-schema arm, never the deleted
    /// manifest-2 acceptance.
    #[test]
    fn pairing_arm_for_store_one_is_gone() {
        use super::super::store::{SourcePlan, StoreEntry, StoreEntryKind};

        let schema2_manifest = br#"{"components":["direct"],"embedded_files":[],"env_names":[],"kind":"route","listeners":[],"manifest_schema":2,"runtime_version":"0.0.0","source_name":"app.yaml"}"#.to_vec();

        // The tombstone the legacy pair surfaces: manifest validation
        // precedes store decoding.
        let err = manifest::validate_manifest(&schema2_manifest)
            .expect_err("the removed manifest schema 2 must tombstone");
        assert_eq!(err, TrailerError::InvalidManifestSchema(2));
        assert!(
            err.to_string()
                .contains("recompile from source with this version"),
            "the tombstone must carry the remedy: {err}"
        );

        // The pairing arm itself is gone: a store-1 index now falls
        // through the fail-closed store-schema arm.
        let index = StoreIndex {
            config_references: Vec::new(),
            entry_point: "app.yaml".to_string(),
            entries: vec![StoreEntry {
                asset_class: None,
                kind: StoreEntryKind::Route,
                length: 8,
                offset: 0,
                path: "app.yaml".to_string(),
            }],
            source_plan: SourcePlan {
                references: vec!["app.yaml".to_string()],
            },
            store_schema: 1,
            substitutions: Vec::new(),
        };
        let Err(TrailerError::InvalidStore(reason)) =
            enforce_schema_pairing(&index, &schema2_manifest)
        else {
            panic!("the removed store-1 pairing arm must not accept manifest schema 2");
        };
        assert!(
            reason.contains("unsupported store schema 1"),
            "the store-1 index must fail through the store-schema arm: {reason}"
        );
    }
}

// ---------------------------------------------------------------------------
// v2 store trailer tests. The four blessed v2 tests live at MODULE level
// (not in a nested `mod tests`) so the mandated filter commands
// `cargo test -p camel-cli --lib compile::trailer::<name>` match exactly.
// ---------------------------------------------------------------------------

#[cfg(test)]
use super::manifest::Manifest;

#[cfg(test)]
use super::store::StoreAsset;

#[cfg(test)]
use super::store::StoreDocument;

#[cfg(test)]
use super::store::{StoreEntryKind, VirtualDocumentStore};

/// BLAKE3 hex digest used in manifest `embedded_files` entries.
#[cfg(test)]
fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Sample multi-document inputs: two route entries and one config entry.
#[cfg(test)]
fn sample_documents() -> [StoreDocument; 3] {
    [
        StoreDocument {
            path: "cfg/camel.toml".to_string(),
            kind: StoreEntryKind::Config,
            bytes: b"[profiles.default]\n".to_vec(),
        },
        StoreDocument {
            path: "routes/main.yaml".to_string(),
            kind: StoreEntryKind::Route,
            bytes: b"routes:\n- id: main\n  from: direct:in\n".to_vec(),
        },
        StoreDocument {
            path: "routes/other.yaml".to_string(),
            kind: StoreEntryKind::Route,
            bytes: b"routes:\n- id: other\n  from: direct:aux\n".to_vec(),
        },
    ]
}

/// A schema-3 manifest for the entry-point document, listing every embedded
/// file in canonical index order (same order as the store index).
#[cfg(test)]
fn sample_manifest(documents: &[StoreDocument], index: &StoreIndex) -> Manifest {
    let embedded_files: Vec<manifest::EmbeddedFile> = index
        .entries
        .iter()
        .map(|entry| {
            let bytes = &documents
                .iter()
                .find(|d| d.path == entry.path)
                .expect("entry must reference a sampled document")
                .bytes;
            manifest::EmbeddedFile {
                asset_class: entry.asset_class.clone(),
                class: manifest::ManifestClass::Public,
                digest: digest(bytes),
                kind: entry.kind,
                length: entry.length,
                path: Some(entry.path.clone()),
            }
        })
        .collect();
    let total_embedded_bytes = embedded_files.iter().map(|f| f.length).sum();
    Manifest {
        manifest_schema: manifest::MANIFEST_SCHEMA,
        source_name: "routes/main.yaml".to_string(),
        runtime_version: manifest::RUNTIME_VERSION.to_string(),
        kind: TrailerKind::Route,
        artifact_kind: "server".to_string(),
        components: vec!["direct".to_string()],
        env_names: vec![],
        listeners: vec![],
        embedded_files,
        total_embedded_bytes,
        signing: None,
    }
}

#[test]
fn v2_trailer_round_trip_preserves_store_and_manifest() {
    // Setup: two route entries, one config entry, canonical index, and a
    // schema-3 manifest.
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &["cfg/camel.toml".to_string()],
        &[
            "routes/main.yaml".to_string(),
            "routes/other.yaml".to_string(),
        ],
    )
    .expect("store must build");
    let index_bytes = store.index.encode_canonical().expect("index encodes");
    let manifest_struct = sample_manifest(&documents, &store.index);
    let manifest_bytes = manifest_struct.to_canonical_json().into_bytes();

    // Action: encode then decode v2.
    let trailer = TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content.clone(),
        index: index_bytes.clone(),
        manifest: manifest_bytes.clone(),
    };
    let encoded = encode_v2(&trailer);
    let decoded = decode_artifact(&encoded)
        .expect("valid v2 encoding must decode")
        .expect("terminal magic must mark the trailer present");
    let got = decoded;

    // Kind, content, index, and manifest bytes are identical.
    assert_eq!(got.kind, TrailerKind::Route);
    assert_eq!(got.content, store.content);
    assert_eq!(got.index, index_bytes);
    assert_eq!(got.manifest, manifest_bytes);

    // Entry paths/types/ranges and the source plan are identical.
    let reparsed = VirtualDocumentStore::decode(got.content.clone(), &got.index)
        .expect("decoded index must validate against the content");
    assert_eq!(reparsed.index, store.index);
    let paths: Vec<&str> = reparsed
        .index
        .entries
        .iter()
        .map(|e| e.path.as_str())
        .collect();
    assert_eq!(
        paths,
        ["cfg/camel.toml", "routes/main.yaml", "routes/other.yaml"]
    );
    let kinds: Vec<StoreEntryKind> = reparsed.index.entries.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            StoreEntryKind::Config,
            StoreEntryKind::Route,
            StoreEntryKind::Route
        ]
    );
    let mut expected_offset = 0u64;
    for entry in &reparsed.index.entries {
        assert_eq!(entry.offset, expected_offset, "range offsets are canonical");
        expected_offset += entry.length;
        assert_eq!(
            reparsed.read(&entry.path),
            Some(
                documents
                    .iter()
                    .find(|d| d.path == entry.path)
                    .map(|d| d.bytes.as_slice())
                    .expect("path must round-trip")
            ),
            "content range must address the original bytes"
        );
    }
    assert_eq!(
        reparsed.index.source_plan.references,
        ["routes/main.yaml", "routes/other.yaml"]
    );

    // Manifest schema is identical.
    let got_manifest =
        Manifest::from_canonical_json(&got.manifest).expect("decoded manifest must validate");
    assert_eq!(got_manifest, manifest_struct);
    assert_eq!(got_manifest.manifest_schema, manifest::MANIFEST_SCHEMA);

    // Checksum is identical: footer bytes match the v2 domain recomputed
    // over the decoded sections.
    let footer = &encoded[encoded.len() - FOOTER_LEN_V2..];
    let expected = blake3::hash(&checksum_domain_v2(
        FORMAT_VERSION_V2,
        TrailerKind::Route.disc(),
        &got.content,
        &got.index,
        &got.manifest,
    ));
    assert_eq!(&footer[36..68], expected.as_bytes());
}

#[test]
fn v2_trailer_uses_exact_footer_and_checksum_domain() {
    // Setup: a real canonical store and its schema-3 manifest — the decode
    // path validates both, so the framing and checksum-domain assertions
    // below are byte-exact for decodable inputs.
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &["cfg/camel.toml".to_string()],
        &[
            "routes/main.yaml".to_string(),
            "routes/other.yaml".to_string(),
        ],
    )
    .expect("store must build");
    let content = store.content.clone();
    let index = store.index.encode_canonical().expect("index encodes");
    let manifest = sample_manifest(&documents, &store.index)
        .to_canonical_json()
        .into_bytes();
    let encoded = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: content.clone(),
        index: index.clone(),
        manifest: manifest.clone(),
    });

    // Layout: leading CAMELTR1, then content, index, manifest, then the
    // exact 76-byte footer.
    assert_eq!(
        encoded.len(),
        MAGIC.len() + content.len() + index.len() + manifest.len() + 76
    );
    assert_eq!(&encoded[..8], &MAGIC, "leading CAMELTR1");
    assert_eq!(&encoded[8..8 + content.len()], &content[..]);
    assert_eq!(
        &encoded[8 + content.len()..8 + content.len() + index.len()],
        &index[..]
    );
    assert_eq!(
        &encoded[8 + content.len() + index.len()..encoded.len() - 76],
        &manifest[..]
    );

    // Footer fields.
    let footer = &encoded[encoded.len() - 76..];
    assert_eq!(&footer[0..8], &MAGIC, "footer leading magic");
    assert_eq!(&footer[8..10], &2u16.to_le_bytes(), "version 2");
    assert_eq!(footer[10], 1, "kind 1=route");
    assert_eq!(footer[11], 0, "zero flags");
    assert_eq!(
        &footer[12..20],
        &(content.len() as u64).to_le_bytes(),
        "content_len"
    );
    assert_eq!(
        &footer[20..28],
        &(index.len() as u64).to_le_bytes(),
        "index_len"
    );
    assert_eq!(
        &footer[28..36],
        &(manifest.len() as u64).to_le_bytes(),
        "manifest_len"
    );
    assert_eq!(&footer[68..76], &MAGIC, "terminal CAMELTR1");

    // Checksum covers ONLY the specified domain: rust-camel-trailer-v2, one
    // zero byte, LE version/kind/three lengths, content, index, manifest.
    let mut domain = Vec::new();
    domain.extend_from_slice(b"rust-camel-trailer-v2");
    domain.push(0x00);
    domain.extend_from_slice(&2u16.to_le_bytes());
    domain.push(1);
    domain.extend_from_slice(&(content.len() as u64).to_le_bytes());
    domain.extend_from_slice(&(index.len() as u64).to_le_bytes());
    domain.extend_from_slice(&(manifest.len() as u64).to_le_bytes());
    domain.extend_from_slice(&content);
    domain.extend_from_slice(&index);
    domain.extend_from_slice(&manifest);
    assert_eq!(
        &footer[36..68],
        blake3::hash(&domain).as_bytes(),
        "checksum domain"
    );

    // Mutating only excluded fields (magic, flags) keeps the checksum valid:
    // flip a leading-magic byte -> decode names InvalidMagic, not a
    // checksum mismatch, proving magic is outside the domain.
    let mut corrupted = encoded.clone();
    corrupted[0] ^= 0xFF;
    assert_eq!(decode_artifact(&corrupted), Err(TrailerError::InvalidMagic));

    // The fixed inputs still decode end-to-end.
    assert!(decode_artifact(&encoded).is_ok());
}

#[test]
fn aggregate_normalization_preserves_utf8_bom_newlines_and_cap() {
    // Setup: a BOM+CRLF entry with a terminal newline and a lone-CR entry
    // without one.
    let docs: Vec<&[u8]> = vec![
        b"\xEF\xBB\xBFroutes:\n- id: a\r\n  from: direct:a\n",
        b"routes:\n- id: b\rfrom: direct:b",
    ];

    // Action + assertion: normalization is byte-for-byte the per-document
    // rules — BOM removed, CRLF and lone CR to LF, terminal-newline state
    // preserved (one keeps its trailing LF, the other stays without one).
    let normalized =
        normalize_documents(&docs, MAX_PAYLOAD_BYTES as u64).expect("valid set must normalize");
    assert_eq!(normalized[0], "routes:\n- id: a\n  from: direct:a\n");
    assert_eq!(normalized[1], "routes:\n- id: b\nfrom: direct:b");

    // Invalid UTF-8 in any entry is named.
    let invalid: Vec<&[u8]> = vec![b"ok", &[0xFF, 0xFE]];
    assert_eq!(
        normalize_documents(&invalid, MAX_PAYLOAD_BYTES as u64),
        Err(CompileError::InvalidUtf8)
    );

    // Aggregate cap: two documents each under the cap, but their sum
    // over the configured 16 MiB default is rejected with the total
    // and cap named.
    let half = vec![b'a'; MAX_PAYLOAD_BYTES / 2 + 1];
    let over: Vec<&[u8]> = vec![&half, &half];
    assert_eq!(
        normalize_documents(&over, MAX_PAYLOAD_BYTES as u64),
        Err(CompileError::PayloadTooLarge {
            total: (2 * (MAX_PAYLOAD_BYTES / 2 + 1)) as u64,
            cap: MAX_PAYLOAD_BYTES as u64,
        })
    );

    // Exactly at the aggregate cap passes.
    let half = &half[..MAX_PAYLOAD_BYTES / 2];
    let at_cap: Vec<&[u8]> = vec![half, half];
    let normalized =
        normalize_documents(&at_cap, MAX_PAYLOAD_BYTES as u64).expect("aggregate at cap must pass");
    assert_eq!(normalized[0].len() + normalized[1].len(), MAX_PAYLOAD_BYTES);
}

/// Regression: a marked v2-family footer carrying an unsupported version
/// reports `InvalidVersion` naming that version (the 68-byte footer
/// candidate of a 76-byte-footer image opens with footer bytes, not the
/// family magic, so it cannot be mistaken for a v1 footer).
#[test]
fn marked_v2_family_footer_with_unsupported_version_reports_invalid_version() {
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &[],
        &["routes/main.yaml".to_string()],
    )
    .expect("store must build");
    let encoded = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content,
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: sample_manifest(&documents, &store.index)
            .to_canonical_json()
            .into_bytes(),
    });
    let f = encoded.len() - FOOTER_LEN_V2;

    for version in [3u16, 9, u16::MAX] {
        let mut corrupted = encoded.clone();
        corrupted[f + 8..f + 10].copy_from_slice(&version.to_le_bytes());
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::InvalidVersion(version)),
            "version {version} must be named by the v2-family dispatch"
        );
    }

    // A genuine v1 image tombstones as version 1 rather than aliasing its
    // magic bytes into a nonsense version.
    let mut v1 = b"arbitrary v1 payload".to_vec();
    let mut v1_footer = [0u8; 68];
    v1_footer[0..8].copy_from_slice(&MAGIC);
    v1_footer[8..10].copy_from_slice(&1u16.to_le_bytes());
    v1_footer[10] = TrailerKind::Route.disc();
    v1_footer[60..68].copy_from_slice(&MAGIC);
    v1.extend_from_slice(&v1_footer);
    assert_eq!(decode_artifact(&v1), Err(TrailerError::InvalidVersion(1)));
}

/// Regression: manifest/store agreement is enforced at v2 decode — a
/// checksum-consistent image whose manifest describes a different
/// store (entry count, path/kind/length, or content digest) fails closed
/// by name.
#[test]
fn v2_manifest_store_disagreement_fails_closed() {
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &["cfg/camel.toml".to_string()],
        &[
            "routes/main.yaml".to_string(),
            "routes/other.yaml".to_string(),
        ],
    )
    .expect("store must build");

    // Count disagreement: the manifest lists only the entry point while
    // the index carries all three entries. encode_v2 seals these exact
    // bytes, so only the agreement rule can reject the image.
    let short_manifest = Manifest {
        manifest_schema: manifest::MANIFEST_SCHEMA,
        source_name: "routes/main.yaml".to_string(),
        runtime_version: manifest::RUNTIME_VERSION.to_string(),
        kind: TrailerKind::Route,
        artifact_kind: "server".to_string(),
        components: vec![],
        env_names: vec![],
        listeners: vec![],
        total_embedded_bytes: store.index.entries[..1].iter().map(|e| e.length).sum(),
        embedded_files: store.index.entries[..1]
            .iter()
            .map(|entry| manifest::EmbeddedFile {
                asset_class: entry.asset_class.clone(),
                class: manifest::ManifestClass::Public,
                digest: digest(b"[profiles.default]\n"),
                kind: entry.kind,
                length: entry.length,
                path: Some(entry.path.clone()),
            })
            .collect(),
        signing: None,
    };
    let encoded = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content.clone(),
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: short_manifest.to_canonical_json().into_bytes(),
    });
    assert!(matches!(
        decode_artifact(&encoded),
        Err(TrailerError::InvalidManifestFields(reason))
            if reason.contains("lists 1 entries, the store index carries 3")
    ));

    // Digest disagreement: same entries, but one digest does not match the
    // embedded content bytes.
    let mut wrong_digest = sample_manifest(&documents, &store.index);
    wrong_digest.embedded_files[1].digest = digest(b"tampered");
    let encoded = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content.clone(),
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: wrong_digest.to_canonical_json().into_bytes(),
    });
    assert!(matches!(
        decode_artifact(&encoded),
        Err(TrailerError::InvalidManifestFields(reason))
            if reason.contains("digest for \"routes/main.yaml\" does not match")
    ));

    // Path/kind/length disagreement: one entry's length points elsewhere.
    // The aggregate is moved with it so the schema-3 total check passes
    // and the positional agreement rule is what rejects the image.
    let mut wrong_length = sample_manifest(&documents, &store.index);
    wrong_length.embedded_files[2].length += 1;
    wrong_length.total_embedded_bytes += 1;
    let encoded = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content,
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: wrong_length.to_canonical_json().into_bytes(),
    });
    assert!(matches!(
        decode_artifact(&encoded),
        Err(TrailerError::InvalidManifestFields(reason))
            if reason.contains("disagrees with the store entry kind/length")
    ));
}

/// Regression: manifest/store agreement requires
/// `manifest.source_name == index.entry_point`. A checksum-consistent
/// image whose manifest names a different existing entry (a coherent
/// manifest, just not of this store) fails closed by name.
#[test]
fn v2_manifest_source_name_entry_point_mismatch_fails_closed() {
    let documents = sample_documents();
    let store = VirtualDocumentStore::build(
        "routes/main.yaml",
        &documents,
        &[],
        &["routes/main.yaml".to_string()],
    )
    .expect("store must build");
    let mut manifest = sample_manifest(&documents, &store.index);
    manifest.source_name = "routes/other.yaml".to_string();

    // encode_v2 seals these exact bytes, so the checksum is consistent and
    // only the agreement rule can reject the image.
    let encoded = encode_v2(&TrailerV2 {
        kind: TrailerKind::Route,
        content: store.content,
        index: store.index.encode_canonical().expect("index encodes"),
        manifest: manifest.to_canonical_json().into_bytes(),
    });
    assert!(matches!(
        decode_artifact(&encoded),
        Err(TrailerError::InvalidManifestFields(reason))
            if reason.contains(
                "manifest source_name \"routes/other.yaml\" is not the store entry point \
                 \"routes/main.yaml\""
            )
    ));
}

/// r2embed Task 2.2: schema-2-store/schema-3-manifest agreement handles
/// null-path secret entries — the derived form (secret entry with
/// `path: null`) passes, a secret entry carrying a path fails closed, and
/// a public entry with a null path fails closed, each with a named
/// class/path diagnostic.
#[test]
fn v2_manifest_store_agreement_handles_secret_null_path() {
    let route_text = "routes:\n- id: a\n  from: timer:a\n  steps:\n    - to: direct:a\n";
    let documents = [StoreDocument {
        path: "routes/app.yaml".to_string(),
        kind: StoreEntryKind::Route,
        bytes: route_text.as_bytes().to_vec(),
    }];
    let assets = [
        StoreAsset {
            bytes: b"CERT-BYTES".to_vec(),
            class: Some("certificate".to_string()),
            path: "tls/server.crt".to_string(),
        },
        StoreAsset {
            bytes: b"KEY-BYTES".to_vec(),
            class: Some("private key".to_string()),
            path: "tls/server.key".to_string(),
        },
    ];
    let store = VirtualDocumentStore::build_with_assets(
        "routes/app.yaml",
        &documents,
        &assets,
        &[],
        &["routes/app.yaml".to_string()],
        &[],
    )
    .expect("store must build");
    let index_bytes = store.index.encode_canonical().expect("index encodes");
    let base = manifest::derive_for_store(
        &store,
        TrailerKind::Route,
        &[("routes/app.yaml".to_string(), route_text.to_string())],
    )
    .expect("manifest must derive");

    let encode_with = |manifest: &Manifest| {
        encode_v2(&TrailerV2 {
            kind: TrailerKind::Route,
            content: store.content.clone(),
            index: index_bytes.clone(),
            manifest: manifest.to_canonical_json().into_bytes(),
        })
    };

    // Variant A (valid): the derived secret entry withholds its path.
    let decoded = decode_artifact(&encode_with(&base))
        .expect("the null-path secret form must decode")
        .expect("terminal magic must mark the trailer present");
    assert_eq!(decoded.kind, TrailerKind::Route);

    // Variant B (invalid): a secret entry carrying a non-null path. The
    // schema-3 field rules name it first; the agreement check (below,
    // never reached for this shape) enforces the same rule against the
    // store index as defense in depth.
    let mut leaked = base.clone();
    let secret = leaked
        .embedded_files
        .iter_mut()
        .find(|f| f.class == manifest::ManifestClass::Secret)
        .expect("the private-key asset must be class secret");
    secret.path = Some("assets/tls/server.key".to_string());
    assert!(
        matches!(
            decode_artifact(&encode_with(&leaked)),
            Err(TrailerError::InvalidManifestFields(reason))
                if reason.contains("secret entry must withhold its path")
                    && reason.contains("server.key")
        ),
        "a secret entry with a path must fail closed by name"
    );

    // Variant C (invalid): a public entry with a null path.
    let mut hidden = base.clone();
    let public = hidden
        .embedded_files
        .iter_mut()
        .find(|f| f.class == manifest::ManifestClass::Public && f.kind == StoreEntryKind::Asset)
        .expect("the certificate asset must be listed");
    public.path = None;
    assert!(
        matches!(
            decode_artifact(&encode_with(&hidden)),
            Err(TrailerError::InvalidManifestFields(reason))
                if reason.contains("public entry must carry its path")
        ),
        "a public entry with a null path must fail closed by name"
    );
}

#[cfg(test)]
mod v2_corruption_tests {
    use super::*;

    #[test]
    fn v2_decoder_rejects_marked_corruption() {
        let documents = sample_documents();
        let store = VirtualDocumentStore::build(
            "routes/main.yaml",
            &documents,
            &[],
            &["routes/main.yaml".to_string()],
        )
        .expect("store must build");
        let index_bytes = store.index.encode_canonical().expect("index encodes");
        let manifest_bytes = sample_manifest(&documents, &store.index)
            .to_canonical_json()
            .into_bytes();
        let encoded = encode_v2(&TrailerV2 {
            kind: TrailerKind::Route,
            content: store.content,
            index: index_bytes,
            manifest: manifest_bytes,
        });
        let f = encoded.len() - FOOTER_LEN_V2;

        // Mutated content -> checksum mismatch.
        let mut corrupted = encoded.clone();
        corrupted[10] ^= 0xFF;
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::ChecksumMismatch)
        );

        // Mutated checksum -> checksum mismatch.
        let mut corrupted = encoded.clone();
        corrupted[f + 36] ^= 0xFF;
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::ChecksumMismatch)
        );

        // Non-zero flags byte, checksum-consistent -> named by flags check.
        let mut corrupted = encoded.clone();
        corrupted[f + 11] = 1;
        let corrupted = reseal_v2(corrupted);
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::InvalidFlags(1))
        );
        // Invalid kind byte, checksum-consistent.
        let mut corrupted = encoded.clone();
        corrupted[f + 10] = 7;
        let corrupted = reseal_v2(corrupted);
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::InvalidKind(7))
        );

        // Overflowing length fields (content u64::MAX + index 1).
        let mut corrupted = encoded.clone();
        corrupted[f + 12..f + 20].copy_from_slice(&u64::MAX.to_le_bytes());
        corrupted[f + 20..f + 28].copy_from_slice(&1u64.to_le_bytes());
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::LengthOverflow)
        );

        // Footer kind disagrees with the manifest kind, checksum-consistent.
        let mut corrupted = encoded.clone();
        corrupted[f + 10] = TrailerKind::Job.disc();
        let corrupted = reseal_v2(corrupted);
        assert_eq!(decode_artifact(&corrupted), Err(TrailerError::KindMismatch));

        // Manifest with an unknown schema, checksum-consistent.
        let documents = sample_documents();
        let store = VirtualDocumentStore::build(
            "routes/main.yaml",
            &documents,
            &[],
            &["routes/main.yaml".to_string()],
        )
        .expect("store must build");
        let mut bad_schema_manifest = sample_manifest(&documents, &store.index)
            .to_canonical_json()
            .into_bytes();
        let needle = br#""manifest_schema":3"#.to_vec();
        let pos = bad_schema_manifest
            .windows(needle.len())
            .position(|w| w == needle.as_slice())
            .expect("manifest carries its schema field");
        bad_schema_manifest.splice(
            pos..pos + needle.len(),
            br#""manifest_schema":99"#.iter().copied(),
        );
        let corrupted = encode_v2(&TrailerV2 {
            kind: TrailerKind::Route,
            content: store.content.clone(),
            index: store.index.encode_canonical().expect("index encodes"),
            manifest: bad_schema_manifest,
        });
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::InvalidManifestSchema(99))
        );

        // Out-of-bounds v2 lengths (sum fits u64, data does not).
        let mut corrupted = encoded.clone();
        corrupted[f + 12..f + 20].copy_from_slice(&(1u64 << 40).to_le_bytes());
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::LengthOutOfBounds)
        );

        // Truncation that keeps the terminal magic is marked truncation.
        let mut short = Vec::new();
        short.extend_from_slice(b"ab");
        short.extend_from_slice(&MAGIC);
        short.extend_from_slice(&MAGIC);
        assert_eq!(decode_artifact(&short), Err(TrailerError::Truncated));

        // Absent trailer falls through (never an error).
        assert_eq!(decode_artifact(b"an ordinary executable image"), Ok(None));
    }

    /// Reseal a v2 footer checksum after mutating excluded fields so later
    /// checks (flags, kind, schema) surface by name.
    #[cfg(test)]
    fn reseal_v2(mut encoded: Vec<u8>) -> Vec<u8> {
        let f = encoded.len() - FOOTER_LEN_V2;
        let mut b2 = [0u8; 2];
        b2.copy_from_slice(&encoded[f + 8..f + 10]);
        let version = u16::from_le_bytes(b2);
        let kind = encoded[f + 10];
        let mut b8 = [0u8; 8];
        b8.copy_from_slice(&encoded[f + 12..f + 20]);
        let content_len = u64::from_le_bytes(b8);
        b8.copy_from_slice(&encoded[f + 20..f + 28]);
        let index_len = u64::from_le_bytes(b8);
        b8.copy_from_slice(&encoded[f + 28..f + 36]);
        let manifest_len = u64::from_le_bytes(b8);
        let data_end = f;
        let content_start = data_end - (content_len + index_len + manifest_len) as usize;
        let content = &encoded[content_start..content_start + content_len as usize];
        let index = &encoded[content_start + content_len as usize
            ..content_start + (content_len + index_len) as usize];
        let manifest = &encoded[content_start + (content_len + index_len) as usize..data_end];
        let sum = blake3::hash(&checksum_domain_v2(version, kind, content, index, manifest));
        encoded[f + 36..f + 68].copy_from_slice(sum.as_bytes());
        encoded
    }

    /// Regression: an index that fails the canonical store decoder is
    /// rejected even when the footer checksum is recomputed over the
    /// corruption — checksum validity alone never admits a broken store.
    #[test]
    fn v2_resealed_invalid_index_fails_closed() {
        let documents = sample_documents();
        let store = VirtualDocumentStore::build(
            "routes/main.yaml",
            &documents,
            &["cfg/camel.toml".to_string()],
            &[
                "routes/main.yaml".to_string(),
                "routes/other.yaml".to_string(),
            ],
        )
        .expect("store must build");
        let content_len = store.content.len();
        let index_bytes = store.index.encode_canonical().expect("index encodes");
        let manifest_bytes = sample_manifest(&documents, &store.index)
            .to_canonical_json()
            .into_bytes();
        let encoded = encode_v2(&TrailerV2 {
            kind: TrailerKind::Route,
            content: store.content,
            index: index_bytes,
            manifest: manifest_bytes,
        });

        // The index region starts right after the leading magic + content.
        let index_start = MAGIC.len() + content_len;
        let mut corrupted = encoded.clone();
        corrupted[index_start] = b'x';
        // Without resealing, the mutation is a plain checksum mismatch.
        assert_eq!(
            decode_artifact(&corrupted),
            Err(TrailerError::ChecksumMismatch)
        );

        // Recompute the checksum over the corruption: the image is now
        // checksum-consistent, and the canonical store decoder must still
        // reject the broken index by name.
        let corrupted = reseal_v2(corrupted);
        assert!(matches!(
            decode_artifact(&corrupted),
            Err(TrailerError::InvalidStore(_))
        ));
    }

    /// Regression: typed-reference mismatches fail closed even though the
    /// image seals and decodes structurally — the entry point must match
    /// the artifact kind, configuration references must target
    /// config/include/profile entries, and the source plan must target
    /// route/job entries.
    #[test]
    fn v2_resealed_typed_reference_mismatch_fails_closed() {
        let documents = sample_documents();
        let cfg = "cfg/camel.toml".to_string();
        let main = "routes/main.yaml".to_string();
        let other = "routes/other.yaml".to_string();

        // (entry point, config references, source plan, expected reason
        // substring) — `VirtualDocumentStore::build` accepts any references
        // to existing entries; the artifact-kind invariants are enforced at
        // decode.
        let cases = [
            (
                cfg.clone(),
                vec![cfg.clone()],
                vec![main.clone()],
                "expected route",
            ),
            (
                main.clone(),
                vec![other.clone()],
                vec![main.clone()],
                "config, include, or profile",
            ),
            (main.clone(), vec![cfg.clone()], vec![cfg], "route or job"),
        ];
        for (entry_point, config_references, source_plan, reason) in cases {
            let store = VirtualDocumentStore::build(
                &entry_point,
                &documents,
                &config_references,
                &source_plan,
            )
            .expect("references name existing entries");
            let encoded = encode_v2(&TrailerV2 {
                kind: TrailerKind::Route,
                content: store.content,
                index: store.index.encode_canonical().expect("index encodes"),
                manifest: sample_manifest(&documents, &store.index)
                    .to_canonical_json()
                    .into_bytes(),
            });
            // No mutation, so the footer checksum is already valid: only
            // the typed-reference invariants can reject this image.
            let err =
                decode_artifact(&encoded).expect_err("typed-reference mismatch must fail closed");
            assert!(
                matches!(&err, TrailerError::InvalidStore(msg) if msg.contains(reason)),
                "unexpected error for entry point {entry_point:?}: {err:?}"
            );
        }
    }

    /// Regression: v2 manifest parsing is strict — schema 3 requires
    /// `embedded_files` and the required typed string fields, and a
    /// manifest with no `manifest_schema` field is no longer accepted.
    #[test]
    fn v2_manifest_strictness_rejects_incomplete_and_schemaless_forms() {
        let documents = sample_documents();
        let store = VirtualDocumentStore::build(
            "routes/main.yaml",
            &documents,
            &["cfg/camel.toml".to_string()],
            &[
                "routes/main.yaml".to_string(),
                "routes/other.yaml".to_string(),
            ],
        )
        .expect("store must build");
        let encode_with = |manifest: Vec<u8>| {
            encode_v2(&TrailerV2 {
                kind: TrailerKind::Route,
                content: store.content.clone(),
                index: store.index.encode_canonical().expect("index encodes"),
                manifest,
            })
        };

        // Schema 3 without `embedded_files`: rejected by name.
        let incomplete = format!(
            r#"{{"artifact_kind":"server","components":["direct"],"env_names":[],"kind":"route","listeners":[],"manifest_schema":3,"runtime_version":"{rt}","source_name":"routes/main.yaml","total_embedded_bytes":0}}"#,
            rt = manifest::RUNTIME_VERSION,
        );
        assert_eq!(
            decode_artifact(&encode_with(incomplete.into_bytes())),
            Err(TrailerError::InvalidManifestFields(
                "schema-3 manifest carries no embedded_files array".to_string()
            ))
        );

        // Schema 3 without `runtime_version`: required typed field.
        let no_runtime = br#"{"artifact_kind":"server","components":[],"embedded_files":[],"env_names":[],"kind":"route","listeners":[],"manifest_schema":3,"source_name":"routes/main.yaml","total_embedded_bytes":0}"#.to_vec();
        assert_eq!(
            decode_artifact(&encode_with(no_runtime)),
            Err(TrailerError::InvalidManifestFields(
                "schema-3 manifest carries no runtime_version".to_string()
            ))
        );

        // Schema-less legacy manifest: the missing field is named with the
        // recompile remedy, never the generic invalid-JSON diagnostic.
        let legacy = br#"{"kind":"route","source_name":"routes/main.yaml"}"#.to_vec();
        let Err(TrailerError::InvalidManifestFields(reason)) =
            decode_artifact(&encode_with(legacy))
        else {
            panic!("the schema-less legacy form must be rejected");
        };
        assert!(
            reason.contains("manifest_schema field is missing"),
            "the diagnostic must name the missing field: {reason}"
        );
        assert!(
            reason.contains("recompile from source with this version"),
            "the diagnostic must carry the remedy: {reason}"
        );
    }
}
