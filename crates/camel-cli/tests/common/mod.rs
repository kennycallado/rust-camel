//! Shared subprocess plumbing for the `camel-cli` integration tests that
//! spawn the real `camel` binary: pipe drainers, a drained-capture wrapper,
//! a kill-on-drop child guard, a bounded marker wait, bounded exit waits
//! (bool and exit-code), a single-SIGTERM sender, and the standard
//! `camel run`/`camel job` spawns. Observation and exit deadlines here are
//! deliberately generous (30 s): under a whole-workspace `cargo test` run the
//! OS is saturated by hundreds of peer processes and subprocess startup slows
//! roughly 100x, while the happy path still returns the moment the marker is
//! seen or the child exits, so the headroom never slows the fast path.

use std::io::Read;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// Process-wide serialization between `fork` and any write-to-be-executed
/// window (bd rc-vio10). Every fork site holds this lock across the fork
/// (`spawn`/`status`/`output`); every section that writes an artifact and
/// then chmods it holds it across write+chmod. A `fork` copies the fd
/// table, so a child created while a write fd is open inherits it;
/// `O_CLOEXEC` only closes it at the child's own `execve`, never before.
/// Until then the inode is write-open system-wide, and `execve` of the
/// same inode fails with ETXTBSY. All threads of one test process share a
/// single fd table; sibling test binaries are separate processes with
/// private temp dirs, so one `Mutex` per test binary is complete.
#[allow(dead_code)] // each test binary compiles its own copy of this module
pub fn artifact_spawn_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

/// Capture buffer written by a reader thread and polled by the test.
pub type SharedBuf = Arc<Mutex<String>>;

/// Drain `reader` (a pipe from a child process) into `buffer` until EOF.
/// Designed to be called inside a `std::thread::spawn` closure. Without a
/// concurrent drain the OS pipe buffer fills (64 KiB on Linux) and the child
/// blocks on its next write, deadlocking the test.
pub fn drain_to_buffer<R: Read + Send + 'static>(mut reader: R, buffer: SharedBuf) {
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return, // EOF
            Ok(n) => {
                let text = String::from_utf8_lossy(&chunk[..n]);
                let mut guard = buffer.lock().expect("buffer lock poisoned");
                guard.push_str(&text);
            }
            Err(e) => {
                eprintln!("reader thread io error: {e}");
                return;
            }
        }
    }
}

/// Pipe-drained capture for a child's piped output streams: one reader
/// thread per stream (`drain_to_buffer`) feeding a shared buffer the test
/// can poll for markers (`Drained::markers`) and print on failure
/// (`Drained::captured` / `Drained::finish`).
// Only the signal test binaries call it; the test binaries that include
// `common` without calling it would otherwise warn dead_code (each
// compilation unit gets its own copy of the module).
#[allow(dead_code)]
pub struct Drained {
    out_handle: thread::JoinHandle<()>,
    err_handle: thread::JoinHandle<()>,
    out_buf: SharedBuf,
    err_buf: SharedBuf,
}

// All methods are used only by the signal test binaries; see the struct
// comment.
#[allow(dead_code)]
impl Drained {
    /// Both captured streams, labeled, for failure messages.
    pub fn captured(&self) -> String {
        format!(
            "stdout:\n{}\nstderr:\n{}",
            self.out_buf.lock().expect("stdout buffer lock poisoned"),
            self.err_buf.lock().expect("stderr buffer lock poisoned")
        )
    }

    /// Join the drain threads (the child has exited, so both hit EOF)
    /// and return the labeled capture.
    pub fn finish(self) -> String {
        let Drained {
            out_handle,
            err_handle,
            out_buf,
            err_buf,
        } = self;
        let _ = out_handle.join();
        let _ = err_handle.join();
        format!(
            "stdout:\n{}\nstderr:\n{}",
            out_buf.lock().expect("stdout buffer lock poisoned"),
            err_buf.lock().expect("stderr buffer lock poisoned")
        )
    }

    /// Both buffers as a `wait_for_marker` slice.
    pub fn markers(&self) -> [SharedBuf; 2] {
        [Arc::clone(&self.out_buf), Arc::clone(&self.err_buf)]
    }
}

/// Take the child's piped stdout/stderr and spawn a drain thread per
/// stream so the OS pipe buffer (64 KiB) never fills and deadlocks the
/// child. The child stays kill-on-drop via the `KillOnDrop` returned by
/// the spawn helpers; the `Drained` guard only joins the readers.
// Shared by the signal test binaries; the test binaries that include
// `common` without calling it would otherwise warn dead_code (each
// compilation unit gets its own copy of the module).
#[allow(dead_code)]
pub fn spawn_drained(child: &mut Child) -> Drained {
    let out_buf: SharedBuf = Arc::new(Mutex::new(String::new()));
    let err_buf: SharedBuf = Arc::new(Mutex::new(String::new()));
    let stdout = child
        .stdout
        .take()
        .expect("child stdout was configured as piped");
    let stderr = child
        .stderr
        .take()
        .expect("child stderr was configured as piped");
    let out_handle = thread::spawn({
        let buf = Arc::clone(&out_buf);
        move || drain_to_buffer(stdout, buf)
    });
    let err_handle = thread::spawn({
        let buf = Arc::clone(&err_buf);
        move || drain_to_buffer(stderr, buf)
    });
    Drained {
        out_handle,
        err_handle,
        out_buf,
        err_buf,
    }
}

/// Wrapper that force-kills the child on drop so a failed assertion mid-test
/// cannot leak the process. After the child has been reaped, `Child::kill` is
/// a no-op (std refuses to signal a possibly-recycled pid), so the guard is
/// harmless on the normal exit path.
pub struct KillOnDrop(pub Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // Best-effort cleanup: ignore errors (child may have exited already).
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Deref for KillOnDrop {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.0
    }
}

impl DerefMut for KillOnDrop {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

/// Poll `buffers` until `marker` appears on any of them, the child dies on
/// its own, or `timeout` elapses. Returns `false` when the child died or the
/// deadline hit; callers assert and print the captured output.
///
/// Observation deadlines are 30 s, not a tight value: these tests spawn the
/// full ~283 MB `camel` binary, which initializes ~15 always-on component
/// bundles. Under a whole-workspace `cargo test` run the OS is saturated by
/// hundreds of peer processes and subprocess startup slows ~100x. The poll
/// short-circuits the moment the marker is seen, so the generous ceiling
/// only buys headroom under load; it never slows the fast path.
// Not every test binary that includes `common` calls it (each compilation
// unit gets its own copy of the module); mirror `spawn_camel_run`.
#[allow(dead_code)]
pub fn wait_for_marker(
    child: &mut Child,
    buffers: &[SharedBuf],
    marker: &str,
    timeout: Duration,
) -> bool {
    let start = Instant::now();
    let step = Duration::from_millis(25);
    loop {
        if buffers
            .iter()
            .any(|buf| buf.lock().expect("buffer lock poisoned").contains(marker))
        {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        // Bail out early if the child already died: the marker will never
        // arrive and the caller's assert should show what was captured.
        if let Ok(Some(_)) = child.try_wait() {
            return false;
        }
        thread::sleep(step);
    }
}

/// Send exactly ONE SIGTERM to the child. The CLI's `tokio::select!` arm
/// handles SIGTERM as a graceful shutdown that exits 0; a second signal
/// would force `exit(1)`, so callers must not double-tap.
// Not every test binary that includes `common` calls it (each compilation
// unit gets its own copy of the module); mirror `spawn_camel_run`.
#[allow(dead_code)]
pub fn send_term(child: &Child) {
    let status = {
        let _guard = artifact_spawn_lock().lock().expect("artifact spawn lock");
        Command::new("kill")
            .arg("-TERM")
            .arg(child.id().to_string())
            .status()
            .expect("failed to spawn `kill -TERM`")
    };
    assert!(
        status.success(),
        "`kill -TERM` returned non-zero: {status:?}"
    );
}

/// Send exactly one signal to the child, named in `kill` syntax
/// (e.g. `-INT`, `-TERM`). Like `send_term`, one delivery is a graceful
/// shutdown; a second is the force-exit escape hatch (rc-kz85m).
// Shared by the run signal tests; the test binaries that include `common`
// without calling it would otherwise warn dead_code (each compilation unit
// gets its own copy of the module).
#[allow(dead_code)]
pub fn send_signal(child: &Child, signal: &str) {
    let status = {
        let _guard = artifact_spawn_lock().lock().expect("artifact spawn lock");
        Command::new("kill")
            .arg(signal)
            .arg(child.id().to_string())
            .status()
            .expect("failed to spawn `kill`")
    };
    assert!(
        status.success(),
        "`kill {signal}` returned non-zero: {status:?}"
    );
}

/// Build the `Command` that launches the `camel` binary against `dir`'s
/// `Camel.toml`, with both stdout and stderr piped. No `--no-watch` flag is
/// passed: watching is controlled by the fixture config (`watch = true`
/// enables it, otherwise the run is single-shot). The child is wrapped in a
/// kill-on-drop guard so a failed assertion mid-test cannot leak the process.
// Shared by run_watch_test_doc_test.rs, test_intercepts.rs, and
// run_route_add_failure_test.rs; the test binaries that include `common`
// without calling these would otherwise warn dead_code (each compilation
// unit gets its own copy of the module).
#[allow(dead_code)]
pub fn spawn_camel_run(dir: &Path) -> KillOnDrop {
    let config_path = dir.join("Camel.toml");
    let child = {
        let _guard = artifact_spawn_lock().lock().expect("artifact spawn lock");
        Command::new(env!("CARGO_BIN_EXE_camel"))
            .arg("run")
            .arg("--config")
            .arg(&config_path)
            .current_dir(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()
            .expect("failed to spawn `camel` binary") // allow-unwrap
    };
    KillOnDrop(child)
}

/// Build the `Command` that runs one job document through the `camel`
/// binary: `camel job <doc>` inside `dir` (whose `Camel.toml` feeds the
/// real boot composition), with both stdout and stderr piped. The child
/// is wrapped in a kill-on-drop guard so a failed assertion mid-test
/// cannot leak the process.
// Shared by job_one_shot_test.rs and job_signal_test.rs; the test
// binaries that include `common` without calling it would otherwise
// warn dead_code (each compilation unit gets its own copy of the
// module).
#[allow(dead_code)]
pub fn spawn_camel_job(dir: &Path, doc: &Path) -> KillOnDrop {
    spawn_camel_job_with_args(dir, doc, &[])
}

/// `spawn_camel_job` with extra trailing CLI arguments appended after
/// the document (e.g. `--report=<path>`, which keeps stdout clean and
/// routes the JSON report to a file the test asserts on). Same kill-on-
/// drop guard and piped stdio as `spawn_camel_job`. The spawn also
/// opts in to the `signal streams armed` stderr marker
/// (`CAMEL_JOB_SIGNAL_MARKER`): the marker is a test-synchronization
/// device the CLI emits only on request, so these signal tests keep
/// their pre-config-load synchronization point.
// Shared by job_signal_test.rs; the test binaries that include `common`
// without calling it would otherwise warn dead_code (each compilation
// unit gets its own copy of the module).
#[allow(dead_code)]
pub fn spawn_camel_job_with_args(dir: &Path, doc: &Path, extra_args: &[&str]) -> KillOnDrop {
    spawn_camel_job_with_env(dir, doc, extra_args, &[])
}

/// `spawn_camel_job_with_args` plus extra environment pairs layered over
/// the inherited environment (last write wins). Used by the teardown-
/// observation tests to opt in to the shutdown-completion marker
/// (`CAMEL_JOB_SHUTDOWN_MARKER`): the marker is a test-observation
/// device the CLI emits exactly once per shutdown invocation, so the
/// early-failure tests can distinguish a real bounded teardown from a
/// bare exit 2 (bd rc-7wl19).
// Shared by job_early_failure_test.rs; the test binaries that include
// `common` without calling it would otherwise warn dead_code (each
// compilation unit gets its own copy of the module).
#[allow(dead_code)]
pub fn spawn_camel_job_with_env(
    dir: &Path,
    doc: &Path,
    extra_args: &[&str],
    envs: &[(&str, &str)],
) -> KillOnDrop {
    let mut command = Command::new(env!("CARGO_BIN_EXE_camel"));
    command.arg("job").arg(doc);
    for arg in extra_args {
        command.arg(arg);
    }
    command.env("CAMEL_JOB_SIGNAL_MARKER", "1");
    for (key, value) in envs {
        command.env(key, value);
    }
    let child = {
        let _guard = artifact_spawn_lock().lock().expect("artifact spawn lock");
        command
            .current_dir(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()
            .expect("failed to spawn `camel` binary") // allow-unwrap
    };
    KillOnDrop(child)
}

/// Bounded wait for the child to exit: `Some(code)` once it has self-exited
/// within `timeout` (a death by signal maps to the `-1` sentinel, since
/// `ExitStatus::code` is `None` for a killed process); `None` when it was
/// still alive at the deadline — it is force-killed and reaped first.
// Private core of `wait_exit_bounded`/`wait_exit_code_bounded`; in the test
// binaries that call neither wrapper it is dead code like them (each
// compilation unit gets its own copy of the module).
#[allow(dead_code)]
fn wait_exit_core(child: &mut Child, timeout: Duration) -> Option<i32> {
    let start = Instant::now();
    let step = Duration::from_millis(25);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.code().unwrap_or(-1)),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(step);
            }
            Err(e) => panic!("try_wait failed: {e}"),
        }
    }
}

/// Wait for the child to exit, but at most `timeout`. If it is still alive
/// at the deadline, force-kill and reap, returning `false`.
#[allow(dead_code)]
pub fn wait_exit_bounded(child: &mut Child, timeout: Duration) -> bool {
    wait_exit_core(child, timeout).is_some()
}

/// Wait for the child to exit, at most `timeout`; force-kill and reap at
/// the deadline, returning the `-1` sentinel. A death by signal (what a
/// shell reports as 130/143) also surfaces as `-1`: `status.code()` is
/// `None` when the process was killed.
// Shared by the job/run signal tests; the test binaries that include
// `common` without calling it would otherwise warn dead_code (each
// compilation unit gets its own copy of the module).
#[allow(dead_code)]
pub fn wait_exit_code_bounded(child: &mut Child, timeout: Duration) -> i32 {
    wait_exit_core(child, timeout).unwrap_or(-1)
}

/// Run `program` with `args` inside `dir` to completion and return
/// `(exit_code, stdout, stderr)` with both pipes drained concurrently (a
/// pipe buffer can otherwise deadlock a chatty child). The environment is
/// inherited plus `envs`. The 90 s deadline follows the generous-deadline
/// note at the module head; a child still alive there is force-killed and
/// reported as exit `-1`.
// Shared by job_one_shot_test.rs and compiled_artifact_test.rs; the test
// binaries that include `common` without calling it would otherwise warn
// dead_code (each compilation unit gets its own copy of the module).
#[allow(dead_code)]
pub fn run_binary(
    dir: &Path,
    program: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> (i32, String, String) {
    let mut child = {
        let _guard = artifact_spawn_lock().lock().expect("artifact spawn lock");
        Command::new(program)
            .args(args)
            .envs(envs.iter().copied())
            .current_dir(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()
            .expect("spawn child process")
    };
    let out_buf = SharedBuf::default();
    let err_buf = SharedBuf::default();
    let out_handle = thread::spawn({
        let buf = Arc::clone(&out_buf);
        let stdout = child.stdout.take().expect("stdout piped");
        move || drain_to_buffer(stdout, buf)
    });
    let err_handle = thread::spawn({
        let buf = Arc::clone(&err_buf);
        let stderr = child.stderr.take().expect("stderr piped");
        move || drain_to_buffer(stderr, buf)
    });
    let deadline = Instant::now() + Duration::from_secs(90);
    let exit_code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break -1;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => panic!("try_wait failed: {e}"),
        }
    };
    let _ = out_handle.join();
    let _ = err_handle.join();
    (
        exit_code,
        out_buf.lock().expect("stdout lock").clone(),
        err_buf.lock().expect("stderr lock").clone(),
    )
}

/// Process-wide serialization of compile-spawning tests inside one test
/// binary (openspec change `cli-tmpdir-footprint`). Every
/// [`ArtifactScratch`] holds this lock for its whole lifetime, so libtest's
/// default parallel threads never compile artifacts concurrently: one
/// writer at a time, and the previous scratch directory's cleanup is
/// attempted before the next writer starts. A compiled artifact embeds the
/// full `camel` binary (~290 MB) and tests deploy copies of it inside the
/// scratch — ~0.6 GiB of live temp footprint per test body — so serializing
/// the writers bounds the peak. The mutex is process-static, i.e. one slot
/// per test binary; cargo runs test binaries one after another, and
/// concurrent lane invocations are separate processes, accepted by design.
#[allow(dead_code)] // each test binary compiles its own copy of this module
pub fn scratch_mutex() -> &'static std::sync::Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Exclusive scratch workspace for one compile-spawning test: it owns a
/// temp directory tree and holds the [`scratch_mutex`] writer slot for its
/// whole lifetime, so dropping it attempts to delete the tree and then
/// frees the slot deterministically — including on assertion panic (a plain
/// `tempfile::tempdir()` leaks its ~0.6 GiB when the test process is
/// SIGKILLed, because the RAII cleanup never runs).
///
/// `dir` is declared FIRST on purpose: Rust drops struct fields in
/// declaration order, so `TempDir::drop` runs before `_guard` releases the
/// mutex. The cleanup is attempted before the next writer can start; the
/// deletion itself is best-effort, because `TempDir::drop` ignores errors.
///
/// Scope: the mutex is process-static, so there is one writer slot per test
/// binary. Exactly one scratch may be alive per thread: a second `new()` in
/// the same thread blocks on the mutex until the first drops. Multi-case
/// tests therefore scope each case. The fields stay private; `path()` and
/// `Deref<Target = Path>` are the only accessors, so a migrated test binds
/// `let dir = ArtifactScratch::new();` and its existing `dir.path()` /
/// `dir.join(...)` calls keep compiling unchanged.
#[allow(dead_code)] // each test binary compiles its own copy of this module
pub struct ArtifactScratch {
    dir: tempfile::TempDir,
    _guard: MutexGuard<'static, ()>,
}

impl ArtifactScratch {
    /// Run the once-per-process dead-PID sweep, take the writer slot, and
    /// create the scratch directory under `std::env::temp_dir()` with the
    /// `camel-cli-scratch-<pid>-XXXXXX` shape the sweep recognises.
    #[allow(dead_code)] // each test binary compiles its own copy of this module
    pub fn new() -> Self {
        sweep_dead_scratches_once();
        let guard = scratch_mutex()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::Builder::new()
            .prefix(&format!("camel-cli-scratch-{}-", std::process::id()))
            .tempdir()
            .expect("create camel-cli-scratch dir");
        Self { dir, _guard: guard }
    }

    /// Root of the scratch directory.
    #[allow(dead_code)] // each test binary compiles its own copy of this module
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

impl Deref for ArtifactScratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        self.dir.path()
    }
}

/// Run [`sweep_dead_scratches`] once per test process, before the first
/// scratch is created: the first `ArtifactScratch::new()` pays for it, the
/// rest are no-ops.
fn sweep_dead_scratches_once() {
    static SWEEP: OnceLock<()> = OnceLock::new();
    SWEEP.get_or_init(sweep_dead_scratches);
}

/// Sweep the OS temp directory for scratch directories left behind by dead
/// test processes. Production entry point; see
/// [`sweep_dead_scratches_in`] for the scan and delete rules.
fn sweep_dead_scratches() {
    sweep_dead_scratches_in(&std::env::temp_dir());
}

/// Delete the `camel-cli-scratch-<pid>-<suffix>` directories under `root`
/// whose owning test process is gone, so a SIGKILLed run does not leak its
/// ~0.6 GiB per scratch.
///
/// Only real directories are considered: `DirEntry::file_type` reads the
/// directory entry itself and does not follow symlinks, so a symlink (or a
/// plain file) is never passed to `remove_dir_all` and its target is
/// untouched. The full `camel-cli-scratch-<pid>-<suffix>` shape is
/// required: a bare `camel-cli-scratch-<pid>` is kept, because it cannot be
/// told apart from a path someone else created.
///
/// Only `ESRCH` from `kill(pid, 0)` deletes. Every other outcome keeps the
/// entry: a successful probe means the owner is alive, `EPERM` means the
/// PID exists (most likely another user's test), an unparsable name is not
/// ours, and legacy `.tmpXXXXXX` names never match the prefix. `read_dir`
/// and `file_type` errors are ignored: a sweep is an opportunistic
/// cleanup, not a test precondition. A sweep racing an orphaned compile
/// child is harmless — that output is already garbage and the space frees
/// when the child closes its files.
///
/// The root is a parameter so the structural test can drive the scan
/// against a private temp root instead of racing a sibling test's startup
/// sweep over the shared OS temp directory.
fn sweep_dead_scratches_in(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let path = entry.path();
        let file_name = entry.file_name();
        let Some(rest) = file_name
            .to_str()
            .and_then(|name| name.strip_prefix("camel-cli-scratch-"))
        else {
            continue;
        };
        // Require the full `<pid>-<suffix>` shape: the PID is the segment
        // up to the first `-`, and neither part may be empty.
        let Some((digits, suffix)) = rest.split_once('-') else {
            continue;
        };
        if digits.is_empty() || suffix.is_empty() {
            continue;
        }
        let Some(pid) = digits
            .parse::<u32>()
            .ok()
            .and_then(|pid| i32::try_from(pid).ok())
        else {
            continue;
        };
        // SAFETY: `kill` with signal 0 only probes PID existence and
        // permission; it neither reads nor writes the target's memory.
        let probe = unsafe { libc::kill(pid, 0) };
        if probe == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Structural checks for [`ArtifactScratch`] and the dead-PID sweep. They
/// assert invariants, never timing: no sleeps, no deadlines, and the
/// sequential steps inside one test function keep libtest thread
/// scheduling out of the assertions.
#[cfg(test)]
mod artifact_scratch_tests {
    use std::sync::TryLockError;

    use super::ArtifactScratch;
    use super::artifact_spawn_lock;
    use super::scratch_mutex;
    use super::sweep_dead_scratches_in;

    /// A PID that was genuinely dead and reaped: spawn `sh -c "exit 0"`,
    /// reap it, and return its PID. PID reuse between the reap and the
    /// sweep is possible in principle; the window is tiny and a reused PID
    /// only makes the sweep keep the probe, failing this structural test.
    fn dead_pid() -> u32 {
        // The probe is a fork like any other: hold the spawn lock across it
        // so no artifact write fd can be inherited (a probe child holding one
        // would make a concurrent `execve` of that artifact fail with
        // ETXTBSY). The lock ends before `wait`, matching every other fork
        // site in this module: only the spawn window needs it.
        let mut child = {
            let _guard = artifact_spawn_lock().lock().expect("artifact spawn lock");
            std::process::Command::new("sh")
                .arg("-c")
                .arg("exit 0")
                .spawn()
                .expect("spawn `sh -c 'exit 0'`")
        };
        let pid = child.id();
        let status = child.wait().expect("reap `sh -c 'exit 0'`");
        assert!(status.success(), "probe child must exit 0: {status:?}");
        pid
    }

    #[test]
    fn scratch_exclusion_then_drop_frees_dir_and_lock() {
        let path = {
            let scratch = ArtifactScratch::new();
            // Exclusion is cross-thread: probe from ANOTHER thread (a same-
            // thread `try_lock` only proves that std's `Mutex` is not
            // reentrant). The probe thread joins immediately, so no timing
            // enters the assertion: the slot is held by `scratch` for this
            // thread's whole scope.
            let blocked = std::thread::spawn(|| {
                matches!(scratch_mutex().try_lock(), Err(TryLockError::WouldBlock))
            })
            .join()
            .expect("join the exclusivity probe thread");
            assert!(
                blocked,
                "a second scratch must not take the writer slot while one is alive"
            );

            let probe = scratch.path().join("probe.txt");
            std::fs::write(&probe, b"probe").expect("write probe file");
            assert!(
                probe.exists(),
                "probe file must exist while the scratch is alive"
            );

            scratch.path().to_path_buf()
        };

        assert!(
            !path.exists(),
            "dropping the scratch must delete its directory: {}",
            path.display()
        );

        // Release is proven by a BLOCKING re-acquisition: it waits until
        // every current holder releases. Holders are RAII-scoped to test
        // bodies, so they release at test end; no time bound is asserted,
        // and unlike a non-blocking probe this cannot race a sibling
        // libtest thread.
        let guard = scratch_mutex()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(guard);
    }

    #[test]
    fn sweep_removes_dead_pid_keeps_live_and_legacy() {
        // Every fixture lives in a PRIVATE root and the scanner is driven
        // against that root, so a sibling test's startup sweep over the
        // shared OS temp directory (ArtifactScratch::new ->
        // sweep_dead_scratches_once) cannot delete the dead-PID fixture
        // before the sweep under test runs. `root` is RAII.
        let root = tempfile::tempdir().expect("create private sweep root");
        let pid = dead_pid();

        // (1) A well-formed scratch owned by a dead PID: deleted.
        let dead_dir = root.path().join(format!("camel-cli-scratch-{pid}-probe"));
        std::fs::create_dir(&dead_dir).expect("create dead-PID fixture");

        // (2) The same shape minus the `-suffix` part: kept, because it is
        // not the full scratch name the sweep creates.
        let bare_dir = root.path().join(format!("camel-cli-scratch-{pid}"));
        std::fs::create_dir(&bare_dir).expect("create bare-name fixture");

        // (3) A symlink named like a well-formed dead-PID scratch: kept,
        // and the real directory it points at survives.
        let link_target = root.path().join("link-target");
        std::fs::create_dir(&link_target).expect("create symlink target");
        let link = root
            .path()
            .join(format!("camel-cli-scratch-{pid}-probe-link"));
        std::os::unix::fs::symlink(&link_target, &link).expect("create symlink fixture");

        // (4) A live scratch of this very process: kept (the PID is alive).
        let own_dir = root
            .path()
            .join(format!("camel-cli-scratch-{}-probe", std::process::id()));
        std::fs::create_dir(&own_dir).expect("create own-PID fixture");

        // (5) A legacy `.tmpXXXXXX` entry: kept (never matches the prefix).
        let legacy_dir = root.path().join(".tmpXXXXXX-probe");
        std::fs::create_dir(&legacy_dir).expect("create legacy fixture");

        sweep_dead_scratches_in(root.path());

        assert!(
            !dead_dir.exists(),
            "sweep must delete the dead-PID scratch: {}",
            dead_dir.display()
        );
        assert!(
            bare_dir.is_dir(),
            "sweep must keep a scratch name without a `-suffix` part: {}",
            bare_dir.display()
        );
        assert!(
            link.symlink_metadata().is_ok(),
            "sweep must keep a symlink rather than follow or remove it: {}",
            link.display()
        );
        assert!(
            link_target.is_dir(),
            "the symlink target must survive the sweep: {}",
            link_target.display()
        );
        assert!(
            own_dir.is_dir(),
            "sweep must keep the live own-PID scratch: {}",
            own_dir.display()
        );
        assert!(
            legacy_dir.is_dir(),
            "sweep must keep legacy tempdir names: {}",
            legacy_dir.display()
        );
    }
}
