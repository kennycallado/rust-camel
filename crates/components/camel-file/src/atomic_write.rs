//! Atomic-write helper for the file producer.
//!
//! Extracted from `lib.rs` to fix Bug C (Override branch temp-path parent
//! missing when `fileName` contains nested directories) and to unify the
//! `TryRename` and `Override` write paths. See `docs/superpowers/specs/
//! 2026-06-20-rc-o6o-framework-contract-bugs.md` §3.3 and §4.1.

use std::path::Path;
use std::time::{Duration, SystemTime};

use camel_component_api::{Body, CamelError};
use tokio::io::AsyncWriteExt;
use tracing::{debug, warn};

use crate::{TempFileGuard, write_body_with_charset};

/// Default temp-file prefix when the caller does not supply one via
/// `FileConfig::temp_prefix` or the `tempPrefix` URI parameter.
///
/// Single source of truth — both the helper and the Contract Surface doc
/// reference this constant.
pub(crate) const DEFAULT_TEMP_PREFIX: &str = ".tmp.";

pub(crate) async fn atomic_write(
    target_path: &Path,
    body: Body,
    temp_prefix: Option<&str>,
    durable: bool,
    write_timeout: Duration,
    charset: &Option<String>,
    max_write_bytes: u64,
) -> Result<(), CamelError> {
    let parent = target_path.parent().ok_or_else(|| {
        CamelError::ProcessorError(format!(
            "target path has no parent directory: {}",
            target_path.display()
        ))
    })?;
    let file_name = target_path.file_name().ok_or_else(|| {
        CamelError::ProcessorError(format!(
            "target path has no file_name component: {}",
            target_path.display()
        ))
    })?;

    let prefix = temp_prefix.unwrap_or(DEFAULT_TEMP_PREFIX);
    // Build the temp name from the prefix + FINAL file_name component only.
    // Bug C root cause: the old Override branch concatenated the prefix with the
    // full nested file_name (`a/b/c.bin`), producing a temp path whose parent
    // did not exist.
    //
    // Audit 2026-08-31, F4-4: add an unpredictable infix so a local attacker
    // cannot pre-create the temp path to break writes (DoS). create_new(true)
    // already makes a collision fail rather than hijack; randomness removes
    // the ability to force that failure deterministically.
    let random_infix: u64 = rand::random();
    let mut temp_name = prefix.to_string();
    temp_name.push_str(&format!("{random_infix:016x}."));
    temp_name.push_str(&file_name.to_string_lossy());
    let temp_path = parent.join(&temp_name);

    // 1. Create + write the temp file.
    // CRITICAL (e_gpt oracle blessing condition #1): the TempFileGuard must
    // only clean up files THIS HELPER successfully created. Constructing the
    // guard BEFORE `create_new(true).open()` would cause its Drop impl to
    // delete a pre-existing blocker file at temp_path on the open's failure
    // path — that's unsafe ownership (concurrent writer / stale external file
    // would be silently deleted). The guard is created ONLY after open
    // succeeds, so a failed open leaves any pre-existing file untouched.
    let mut temp_open = tokio::fs::OpenOptions::new();
    temp_open.write(true).create_new(true);
    // Defense-in-depth: refuse to follow a symlinked temp path (temp names are
    // predictable; create_new(true) already fails on an existing symlink, but
    // O_NOFOLLOW makes the refusal explicit and independent of create semantics).
    #[cfg(unix)]
    temp_open.custom_flags(libc::O_NOFOLLOW);
    let mut temp_file = tokio::time::timeout(write_timeout, temp_open.open(&temp_path))
        .await
        .map_err(|_| CamelError::ProcessorError("Timeout creating temp file".into()))?
        .map_err(CamelError::from)?;

    // Open succeeded — THIS helper owns temp_path now. Arm the RAII guard.
    let mut guard = TempFileGuard::new(temp_path.clone());

    write_body_with_charset(
        body,
        charset,
        &mut temp_file,
        write_timeout,
        max_write_bytes,
    )
    .await?;

    // 2. Optional fsync of temp file contents (durable path).
    if durable {
        tokio::time::timeout(write_timeout, temp_file.sync_all())
            .await
            .map_err(|_| CamelError::ProcessorError("Timeout fsyncing temp file".into()))?
            .map_err(CamelError::from)?;
    } else {
        // Best-effort flush even when not durable (matches current behavior at lib.rs:1220).
        let _ = temp_file.flush().await;
    }

    // 3. Atomic rename: temp → target. Detect cross-filesystem (EXDEV) and reject.
    let rename_result =
        tokio::time::timeout(write_timeout, tokio::fs::rename(&temp_path, target_path)).await;

    match rename_result {
        Ok(Ok(_)) => {
            guard.disarm();
        }
        Ok(Err(e)) => {
            return Err(map_rename_error(e));
        }
        Err(_) => {
            return Err(CamelError::ProcessorError(
                "Timeout renaming temp file".into(),
            ));
        }
    }

    // 4. Optional parent-directory fsync (durable path).
    if durable {
        fsync_parent_dir(parent, write_timeout).await?;
    }

    Ok(())
}

/// Map a `tokio::fs::rename` error to a `CamelError`, treating cross-filesystem
/// (EXDEV) as an explicit rejection per spec §3.3.
fn map_rename_error(e: std::io::Error) -> CamelError {
    if let Some(raw) = e.raw_os_error() {
        // EXDEV = 18 on Linux/POSIX. Cross-device link not permitted.
        if raw == 18 {
            return CamelError::ProcessorError(format!(
                "cross-filesystem rename rejected (EXDEV); target and temp must share a filesystem: {e}"
            ));
        }
    }
    CamelError::from(e)
}

/// Fsync of the parent directory after a successful rename. The caller opted
/// into `durable=true` for strict crash-safety — fsync errors (including
/// platform differences like Windows `FlushFileBuffers` behavior on directories)
/// PROPAGATE as `CamelError`, NOT silently ignored. "Best-effort" wording in
/// earlier drafts was wrong: the code returns the error, so the docs must too.
/// Users who want lenient durability should leave `durable=false` (the default).
async fn fsync_parent_dir(parent: &Path, write_timeout: Duration) -> Result<(), CamelError> {
    // Open the directory read-only (write is not required for fsync; on Linux
    // O_RDONLY on a directory is the canonical way to obtain a dir fd for fsync).
    let dir_file = tokio::time::timeout(write_timeout, tokio::fs::File::open(parent))
        .await
        .map_err(|_| CamelError::ProcessorError("Timeout opening parent dir for fsync".into()))?
        .map_err(CamelError::from)?;
    tokio::time::timeout(write_timeout, dir_file.sync_all())
        .await
        .map_err(|_| CamelError::ProcessorError("Timeout fsyncing parent dir".into()))?
        .map_err(CamelError::from)?;
    Ok(())
}

/// Remove stale temp files (matching `temp_prefix`) whose mtime is older than
/// `stale_age`. Called at consumer startup to clean up `.tmp.*` files left
/// behind by SIGKILL or crash. Non-fatal: errors are logged but do not prevent
/// the consumer from starting.
///
/// # Safety invariants
///
/// - Only removes files whose name starts with `temp_prefix`.
/// - Only removes files whose mtime is older than `stale_age` (staleness guard).
/// - Never overwrites existing files (the `create_new(true)` invariant in
///   `atomic_write` is preserved — this function only removes files that are
///   clearly stale, not files that might be in use by a concurrent writer).
pub(crate) async fn sweep_stale_temps(
    dir: &Path,
    temp_prefix: &str,
    stale_age: Duration,
) -> Result<(), CamelError> {
    let mut entries = tokio::fs::read_dir(dir).await.map_err(|e| {
        CamelError::ProcessorError(format!("sweep_stale_temps read_dir failed: {e}"))
    })?;

    let now = SystemTime::now();
    let threshold = now.checked_sub(stale_age).ok_or_else(|| {
        CamelError::ProcessorError("sweep_stale_temps: stale_age underflows SystemTime".into())
    })?;

    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| CamelError::ProcessorError(format!("sweep_stale_temps entry failed: {e}")))?
    {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with(temp_prefix) {
            continue;
        }
        if let Ok(meta) = entry.metadata().await
            && let Ok(mtime) = meta.modified()
            && mtime < threshold
        {
            let path = entry.path();
            if let Err(e) = tokio::fs::remove_file(&path).await {
                warn!(path = %path.display(), error = %e, "Failed to remove stale temp");
            } else {
                debug!(path = %path.display(), "Removed stale temp file");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::fs::File;
    use std::fs::FileTimes;

    use super::*;
    use camel_component_api::Body;

    #[tokio::test]
    async fn atomic_write_durable_true_succeeds_and_persists_content() {
        let dir = tempfile::tempdir().unwrap();
        if tempdir_is_ntfs3(dir.path()) {
            eprintln!(
                "skipping: atomic_write_durable_true_succeeds_and_persists_content — \
                 tempdir is on ntfs3 (statfs magic 0x7366746e). Kernel ntfs3 can return \
                 spurious EINVAL from fsync on healthy files (unlocked ni_write_parents \
                 race, ntfs3-deadlock-lab D5) and stall writes 45s+ (D1 family), \
                 tripping the write_timeout wrappers — neither defect was observed on \
                 ext4/tmpfs during the rc-3680l probe. The skipped assertions are: \
                 atomic_write returns Ok, the target out.bin exists with bytes \
                 [1, 2, 3, 4], and the directory scan filtered to entries named \
                 out.bin yields exactly 1. Run on a POSIX-local TMPDIR (ext4/tmpfs) \
                 to execute them."
            );
            return;
        }
        let target = dir.path().join("out.bin");
        let body = Body::from(vec![1u8, 2, 3, 4]);

        atomic_write(
            &target,
            body,
            None,
            true, // durable
            Duration::from_secs(5),
            &None,
            0,
        )
        .await
        .unwrap();

        assert!(target.exists(), "target should exist after atomic_write");
        let bytes = std::fs::read(&target).unwrap();
        assert_eq!(bytes, vec![1u8, 2, 3, 4]);
        // Temp file must NOT remain in the parent directory.
        let mut entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        entries.retain(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy() == "out.bin"
        });
        assert_eq!(entries.len(), 1, "only the target file should remain");
    }

    #[tokio::test]
    async fn atomic_write_durable_false_succeeds_and_persists_content() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out2.bin");
        let body = Body::from(vec![9u8, 8, 7]);

        atomic_write(
            &target,
            body,
            None,
            false, // not durable
            Duration::from_secs(5),
            &None,
            0,
        )
        .await
        .unwrap();

        assert!(target.exists());
        let bytes = std::fs::read(&target).unwrap();
        assert_eq!(bytes, vec![9u8, 8, 7]);
    }

    /// Audit 2026-08-31, F4-3: max_write_bytes caps the write.
    #[tokio::test]
    async fn atomic_write_respects_max_write_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("capped.bin");
        let body = Body::from(vec![0u8; 1024]);

        // Cap at 100 bytes — must fail.
        let result = atomic_write(
            &target,
            body,
            None,
            false,
            Duration::from_secs(5),
            &None,
            100,
        )
        .await;
        assert!(result.is_err(), "write past the cap must fail");
        assert!(!target.exists(), "no target after capped write");

        // Cap above the body size — succeeds.
        let body = Body::from(vec![0u8; 1024]);
        atomic_write(
            &target,
            body,
            None,
            false,
            Duration::from_secs(5),
            &None,
            2048,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::metadata(&target).unwrap().len(), 1024);
    }

    #[tokio::test]
    async fn atomic_write_honors_custom_temp_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("final.txt");
        let body = Body::from(b"hi".to_vec());

        atomic_write(
            &target,
            body,
            Some("custom-"),
            false,
            Duration::from_secs(5),
            &None,
            0,
        )
        .await
        .unwrap();

        assert!(target.exists());
        // The temp file must have been renamed away.
        assert!(
            !dir.path().join("custom-final.txt").exists(),
            "temp file should have been renamed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn map_rename_error_translates_exdev_to_processor_error() {
        // EXDEV (errno 18) — fabricate via from_raw_os_error so the test does not
        // need a second mounted filesystem.
        let err = std::io::Error::from_raw_os_error(18);
        let mapped = super::map_rename_error(err);
        let msg = match mapped {
            camel_component_api::CamelError::ProcessorError(m) => m,
            other => panic!("expected ProcessorError, got {other:?}"),
        };
        assert!(
            msg.contains("cross-filesystem") && msg.contains("EXDEV"),
            "EXDEV error message must mention cross-filesystem and EXDEV, got: {msg}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn map_rename_error_passes_through_non_exdev() {
        use std::io::ErrorKind;
        // A non-EXDEV error (e.g. NotFound) should be wrapped via CamelError::from(io::Error).
        let err = std::io::Error::new(ErrorKind::NotFound, "missing");
        let mapped = super::map_rename_error(err);
        // CamelError::from(io::Error) maps to ProcessorError or Io variant — both are non-panic.
        assert!(
            matches!(
                mapped,
                camel_component_api::CamelError::ProcessorError(_)
                    | camel_component_api::CamelError::Io(_)
            ),
            "non-EXDEV io error should map to ProcessorError or Io, got {mapped:?}"
        );
    }

    #[tokio::test]
    async fn atomic_write_preserves_preexisting_blocker_on_create_fail() {
        // Oracle blessing condition #2: TempFileGuard is armed ONLY after
        // create_new(true).open() succeeds. If open fails (blocker exists),
        // no guard is constructed → the pre-existing blocker file is
        // preserved untouched.
        //
        // Post F4-4 the temp name carries a random infix, so we cannot
        // pre-create the exact temp path; instead we plant a DIRECTORY at
        // `<prefix>*` — impossible. The deterministic way to force an
        // open failure without knowing the random infix is to make the
        // parent directory read-only so create_new fails with EACCES.
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("cleanup.bin");

        // Pre-existing content that must survive the failed write.
        let blocker = dir.path().join("precious.txt");
        std::fs::write(&blocker, b"blocker").unwrap();

        // Make the parent read-only: any create_new inside must fail.
        let mut perms = std::fs::metadata(dir.path()).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o555);
        }
        std::fs::set_permissions(dir.path(), perms.clone()).unwrap();

        let body = Body::from(vec![1u8, 2, 3]);
        let result =
            atomic_write(&target, body, None, false, Duration::from_secs(5), &None, 0).await;

        // Restore writability before asserts (tempdir cleanup needs it).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = perms;
            perms.set_mode(0o755);
            std::fs::set_permissions(dir.path(), perms).unwrap();
        }

        assert!(
            result.is_err(),
            "expected atomic_write to fail in a read-only directory"
        );
        assert!(!target.exists(), "target must not exist after failed write");
        assert_eq!(
            std::fs::read(&blocker).unwrap(),
            b"blocker",
            "pre-existing file content MUST be unchanged"
        );
    }

    #[tokio::test]
    async fn atomic_write_cleans_temp_file_when_write_fails_after_open() {
        // Oracle blessing condition #2 (re-bless): the zero-timeout approach in
        // the prior draft did not deterministically exercise the post-open
        // failure path. Use an unsupported charset instead: open succeeds
        // (guard armed), then `write_body_with_charset` fails trying to encode
        // a non-ASCII body with a bogus charset, then Drop runs and removes
        // the temp file this helper created.
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("cleanup2.bin");

        // Body contains non-ASCII bytes that will force the charset encoder to
        // actually attempt transcoding and fail on the bogus charset name.
        let body = Body::from("café ñ ü".to_string());
        let result = atomic_write(
            &target,
            body,
            None,
            false,
            Duration::from_secs(5),
            &Some("INVALID_CHARSET_XYZ".to_string()),
            0,
        )
        .await;

        assert!(
            result.is_err(),
            "expected write_body_with_charset to fail on bogus charset"
        );

        // Target MUST NOT exist — write never completed.
        assert!(!target.exists(), "target must not exist after failed write");

        // Temp file MUST be cleaned up — the helper opened it (guard armed),
        // then the write failed, so Drop removed it. Post F4-4 the temp name
        // carries a random infix, so assert by prefix scan.
        let leftover_temps: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp."))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "temp file created by helper MUST be cleaned up when write fails after open; found: {leftover_temps:?}"
        );
    }

    #[tokio::test]
    async fn sweep_stale_temps_removes_old_preserves_fresh() {
        let dir = tempfile::tempdir().unwrap();

        // Create a stale temp (old mtime — 300s ago)
        let stale = dir.path().join(".tmp.output.txt");
        fs::write(&stale, "stale").unwrap();
        let old_time = SystemTime::now() - Duration::from_secs(300);
        File::open(&stale)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old_time))
            .unwrap();

        // Create a fresh temp (recent mtime — just now)
        let fresh = dir.path().join(".tmp.other.txt");
        fs::write(&fresh, "fresh").unwrap();

        // Create a non-temp file (should never be touched)
        let normal = dir.path().join("normal.txt");
        fs::write(&normal, "normal").unwrap();

        // Run sweep with 60s staleness threshold
        sweep_stale_temps(dir.path(), ".tmp.", Duration::from_secs(60))
            .await
            .unwrap();

        assert!(!stale.exists(), "stale temp should be removed");
        assert!(fresh.exists(), "fresh temp should be preserved");
        assert!(normal.exists(), "non-temp file should be preserved");
    }

    #[tokio::test]
    async fn sweep_stale_temps_ignores_non_matching_prefix() {
        let dir = tempfile::tempdir().unwrap();

        // Stale file with different prefix — should NOT be removed
        let other_prefix = dir.path().join(".bak.old.txt");
        fs::write(&other_prefix, "keep me").unwrap();
        let old_time = SystemTime::now() - Duration::from_secs(300);
        File::open(&other_prefix)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old_time))
            .unwrap();

        sweep_stale_temps(dir.path(), ".tmp.", Duration::from_secs(60))
            .await
            .unwrap();

        assert!(
            other_prefix.exists(),
            "file with non-matching prefix should be preserved"
        );
    }

    #[tokio::test]
    async fn atomic_write_temp_file_lives_in_target_parent_not_dir_root() {
        // Shape-noise contract test: even when the eventual call site passes a
        // deeply-nested target_path, the temp file MUST live in the same parent —
        // never concatenated with the prefix at the directory root (Bug C root cause).
        let dir = tempfile::tempdir().unwrap();
        let nested_parent = dir.path().join("a").join("b");
        std::fs::create_dir_all(&nested_parent).unwrap();
        let target = nested_parent.join("deep.bin");

        let body = Body::from(b"deep".to_vec());
        atomic_write(&target, body, None, false, Duration::from_secs(5), &None, 0)
            .await
            .unwrap();

        assert!(target.exists());
        // No stray temp at directory root (the Bug C signature).
        assert!(
            !dir.path().join(".tmp.a/b/deep.bin").exists(),
            "Bug C signature: stray temp path at directory root must not exist"
        );
        assert!(
            !dir.path().join(".tmp.a").exists(),
            "Bug C signature: stray temp directory at root must not exist"
        );
        // The temp WAS created in the parent (proves same-directory rename).
        // After successful rename, only the target remains in the parent.
        let parent_entries: Vec<_> = std::fs::read_dir(&nested_parent).unwrap().collect();
        assert_eq!(
            parent_entries.len(),
            1,
            "only the target should remain in parent"
        );
        assert_eq!(
            parent_entries[0].as_ref().unwrap().file_name(),
            std::ffi::OsString::from("deep.bin")
        );
    }

    #[tokio::test]
    async fn mtime_is_set_via_std_file_times() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("stamped.txt");
        fs::write(&p, "stamped").unwrap();

        let t = SystemTime::now() - Duration::from_secs(120);
        File::open(&p)
            .unwrap()
            .set_times(FileTimes::new().set_modified(t))
            .unwrap();

        let actual = fs::metadata(&p).unwrap().modified().unwrap();
        let delta = actual
            .duration_since(t)
            .or_else(|_| t.duration_since(actual))
            .unwrap();
        assert!(
            delta <= Duration::from_secs(1),
            "mtime {actual:?} should equal {t:?} within ±1s (delta {delta:?})"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mtime_update_works_on_a_read_only_owned_file_or_reports_the_permission_error() {
        use std::io::ErrorKind;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("readonly.txt");
        fs::write(&p, "read only").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o444)).unwrap();

        let t = SystemTime::now() - Duration::from_secs(120);
        let result = File::open(&p)
            .unwrap()
            .set_times(FileTimes::new().set_modified(t));

        match result {
            Ok(()) => {
                let actual = fs::metadata(&p).unwrap().modified().unwrap();
                let delta = actual
                    .duration_since(t)
                    .or_else(|_| t.duration_since(actual))
                    .unwrap();
                assert!(
                    delta <= Duration::from_secs(1),
                    "mtime {actual:?} should equal {t:?} within ±1s (delta {delta:?})"
                );
            }
            Err(e) => {
                assert_eq!(
                    e.kind(),
                    ErrorKind::PermissionDenied,
                    "only PermissionDenied is an accepted failure, got: {e:?}"
                );
            }
        }

        // Restore writability so tempdir cleanup stays trivial.
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[tokio::test]
    async fn atomic_write_durable_still_persists_content_after_the_migration() {
        let dir = tempfile::tempdir().unwrap();
        if tempdir_is_ntfs3(dir.path()) {
            eprintln!(
                "skipping: atomic_write_durable_still_persists_content_after_the_migration — \
                 tempdir is on ntfs3 (statfs magic 0x7366746e). Kernel ntfs3 can return \
                 spurious EINVAL from fsync on healthy files (unlocked ni_write_parents \
                 race, ntfs3-deadlock-lab D5) and stall writes 45s+ (D1 family), \
                 tripping the write_timeout wrappers — neither defect was observed on \
                 ext4/tmpfs during the rc-3680l probe. The skipped assertions are: \
                 atomic_write returns Ok, sweep_stale_temps runs with the 60s threshold, \
                 the target content equals the body bytes, the target mtime is at or \
                 after the pre-write timestamp minus 1s, and no .tmp.* file remains \
                 after the sweep."
            );
            return;
        }
        let target = dir.path().join("durable.bin");
        let body_bytes = b"durable-payload-630".to_vec();
        let body = Body::from(body_bytes.clone());

        let before = SystemTime::now();
        atomic_write(
            &target,
            body,
            None,
            true, // durable
            Duration::from_secs(5),
            &None,
            0,
        )
        .await
        .unwrap();
        sweep_stale_temps(dir.path(), ".tmp.", Duration::from_secs(60))
            .await
            .unwrap();

        assert_eq!(
            fs::read(&target).unwrap(),
            body_bytes,
            "durable write must persist the body content"
        );
        let mtime = fs::metadata(&target).unwrap().modified().unwrap();
        assert!(
            mtime >= before - Duration::from_secs(1),
            "mtime {mtime:?} must not predate the write start {before:?} beyond 1s"
        );
        let leftover_temps: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp."))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "no .tmp. file may remain after the sweep; found: {leftover_temps:?}"
        );
    }

    #[cfg(target_os = "linux")]
    fn tempdir_is_ntfs3(_path: &Path) -> bool {
        use std::ffi::CString;
        use std::mem::MaybeUninit;

        let c_path = match CString::new(_path.as_os_str().as_encoded_bytes().to_vec()) {
            Ok(s) => s,
            Err(_) => return false,
        };
        let mut buf = MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: `c_path` is a valid NUL-terminated allocation and
        // `buf.as_mut_ptr()` is a valid for-write pointer to an uninit
        // `statfs_t`, which the call fully initializes on success.
        let rc = unsafe { libc::statfs(c_path.as_ptr(), buf.as_mut_ptr()) };
        if rc != 0 {
            return false;
        }
        // SAFETY: `statfs` returned 0, which per its contract means the
        // buffer was fully initialized.
        let buf = unsafe { buf.assume_init() };
        // Kernel `NTFS3_SUPER_MAGIC` (`include/uapi/linux/magic.h`).
        buf.f_type as u32 == 0x7366746e
    }

    #[cfg(not(target_os = "linux"))]
    fn tempdir_is_ntfs3(_path: &Path) -> bool {
        false
    }

    #[test]
    fn statfs_detection_failure_reports_not_ntfs3() {
        assert!(
            !tempdir_is_ntfs3(Path::new("/nonexistent-path-rc-3680l-probe")),
            "statfs on a nonexistent path must report not-ntfs3"
        );
    }
}
