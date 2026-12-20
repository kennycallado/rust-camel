//! Zero-orphan regression pin for jms-bridge children (bd rc-57lfh, mission 779).
//!
//! The deterministic mechanism is `GroupGuard` (`camel-bridge/src/group.rs`, fix
//! `8aee52fb8`): a shell watchdog leads the bridge's process group and holds a
//! `pipe2(O_CLOEXEC)` liveness pipe whose write end only the parent owns. The kernel
//! closes that pipe on EVERY parent exit — normal exit, `exit()`, and SIGKILL alike —
//! so the watchdog sees EOF and `SIGKILL`s the whole bridge group. This suite pins that
//! contract as an executable test (canon: `test-determinism` "Runner pollution hygiene in
//! test execution" — a zero-orphan count is the pass condition).
//!
//! How it works: each test re-executes this binary in a child mode (env-selected) that
//! spawns the REAL `BridgeProcess::start` shared-pool shape — a stand-in ready-line
//! script bridge whose handle is `mem::forget`-ed, exactly like the static
//! `OnceCell<JmsComponent>` pools in `tests/support/jms.rs` — and then exits normally.
//! The parent census-classifies the bridge's process group afterwards:
//!
//! - state `Z` (zombie) or `X` (dead) is NOT a survivor;
//! - ANY other state (`R/S/D/T/...`) IS a survivor;
//! - ENOENT is "member gone" (list-then-read race);
//! - ANY other read error is EVIDENCE UNAVAILABLE and FAILS the census — unreadable
//!   evidence is never treated as absence.
//! - `kill(-pgid, 0)` answers group existence only and is never survivor evidence on
//!   its own; live membership is decided per-`/proc` entry.
//!
//! Negative control (a proof that cannot fail is an automatic reject): the `plain` child
//! spawns the SAME stand-in WITHOUT the guard — it inherits the isolated re-exec child's
//! process group (the child runs under `process_group(0)`, disjoint from the runner's).
//! The census MUST see it as a live survivor, after which the test cleanup-kills the
//! group so the suite never leaves orphans behind.
//!
//! Every wait is bounded; no free-port probing (the stand-in announces a fixed literal
//! port that nobody binds).
//!
//! Scope: Linux-only (the census reads `/proc/<pid>/stat`), feature-gated, opt-in via
//! `cargo test -p camel-test --features integration-tests --test jms_bridge_orphan_census_test`.
//! This fixture proves the NORMAL-exit path (the shape `jms_test` runs take); SIGKILL
//! parent death already has dedicated evidence in camel-bridge
//! (`crates/services/camel-bridge/tests/bridge_exit_path_evidence.rs:947-960`,
//! `sigkill_parent_cleans_group`).

#![cfg(all(feature = "integration-tests", target_os = "linux"))]

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use camel_bridge::process::{BridgeProcess, BridgeProcessConfig, BrokerType, Redacted};

/// Env var selecting the child mode (set only by the parent tests below).
const MODE_ENV: &str = "JMS_ORPHAN_CENSUS_CHILD";
/// Env var carrying the unique tag for the pidfile handoff.
const TAG_ENV: &str = "JMS_ORPHAN_CENSUS_TAG";
const MODE_GUARD: &str = "guard";
const MODE_PLAIN: &str = "plain";
/// Child mode that spawns a live unguarded stand-in, publishes the handoff, and
/// exits non-zero so the parent failure path is exercised on a real live fixture.
const MODE_FAIL_AFTER_SPAWN: &str = "fail-after-spawn";
/// Optional invocation-scoped marker. When set it is forwarded to every re-exec
/// child (and every fixture it spawns); when unset a unique per-process marker is
/// generated and forwarded instead.
const RUN_MARKER_ENV: &str = "JMS_ORPHAN_CENSUS_RUN_MARKER";
/// Serializes the fixture-spawning tests so the invocation-scoped marker scan in
/// the failure regression test cannot observe another test's concurrently live
/// fixture.
static FIXTURE_SERIAL: Mutex<()> = Mutex::new(());
static RUN_MARKER: OnceLock<String> = OnceLock::new();

fn run_marker() -> &'static str {
    RUN_MARKER.get_or_init(|| {
        std::env::var(RUN_MARKER_ENV).unwrap_or_else(|_| {
            format!(
                "jms-orphan-suite-{}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("system clock before UNIX_EPOCH")
                    .as_millis(),
                std::process::id()
            )
        })
    })
}

/// Bounded window for the parent-side census poll (watchdog kill measured at ~50 ms
/// locally; the window tolerates loaded machines).
const CENSUS_WINDOW: Duration = Duration::from_secs(10);
/// Bounded window for the negative-control cleanup.
const CLEANUP_WINDOW: Duration = Duration::from_secs(5);
const POLL_STEP: Duration = Duration::from_millis(50);

/// Reads `(state_char, pgrp)` from `/proc/<pid>/stat`. Tokens after the last `)` are
/// `state ppid pgrp ...`.
/// `Ok(None)` = gone (ENOENT); `Err(e)` = evidence unavailable (non-ENOENT).
fn pid_state_pgrp(pid: u32) -> io::Result<Option<(char, i32)>> {
    let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let tail = stat
        .rsplit(')')
        .next()
        .ok_or_else(|| io::Error::other(format!("unparseable /proc/{pid}/stat")))?;
    let mut tokens = tail.split_whitespace();
    let state = tokens
        .next()
        .and_then(|s| s.chars().next())
        .ok_or_else(|| io::Error::other(format!("missing state in /proc/{pid}/stat")))?;
    let _ppid = tokens
        .next()
        .ok_or_else(|| io::Error::other(format!("missing ppid in /proc/{pid}/stat")))?;
    let pgrp = tokens
        .next()
        .and_then(|p| p.parse::<i32>().ok())
        .ok_or_else(|| io::Error::other(format!("missing pgrp in /proc/{pid}/stat")))?;
    Ok(Some((state, pgrp)))
}

/// Every live (non-Z/X) member of `pgid`'s process group. Zombie/dead members are
/// ignored; a member whose stat cannot be read is EVIDENCE UNAVAILABLE (`Err`) — the
/// caller must fail rather than treat it as absence. Stale directory entries (ENOENT)
/// are skipped as gone.
fn group_survivors(pgid: i32) -> io::Result<Vec<(u32, char)>> {
    // SAFETY: negative pid addresses a process group; kill(2) with signal 0 is a
    // liveness probe only and never delivers a signal.
    if unsafe { libc::kill(-pgid, 0) } != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            return Ok(Vec::new()); // ESRCH is the ONLY signal-level proof of absence
        }
        // EPERM or anything else: the group may exist — do NOT yield zero from the
        // probe; per-member /proc evidence below decides (and read failures fail).
    }
    let mut survivors = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else {
            return Err(io::Error::other("unreadable /proc directory entry"));
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue; // non-numeric-free junk cannot be a pid entry worth failing on
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue; // /proc also holds non-pid entries (sys, net, ...)
        };
        match pid_state_pgrp(pid)? {
            None => {} // raced exit between list and read: gone
            Some((state, pgrp)) if pgrp == pgid && state != 'Z' && state != 'X' => {
                survivors.push((pid, state));
            }
            Some(_) => {}
        }
    }
    Ok(survivors)
}

/// Reads the parent pid from `/proc/<pid>/stat` (`ppid` follows `state` after the
/// last `)`). `Ok(None)` = gone (ENOENT); `Err` = evidence unavailable.
fn pid_ppid(pid: u32) -> io::Result<Option<u32>> {
    let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let tail = stat
        .rsplit(')')
        .next()
        .ok_or_else(|| io::Error::other(format!("unparseable /proc/{pid}/stat")))?;
    let mut tokens = tail.split_whitespace();
    let _state = tokens
        .next()
        .ok_or_else(|| io::Error::other(format!("missing state in /proc/{pid}/stat")))?;
    let ppid = tokens
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .ok_or_else(|| io::Error::other(format!("missing ppid in /proc/{pid}/stat")))?;
    Ok(Some(ppid))
}

/// This process and its ancestors (the invoking test runtime / cargo chain). The
/// runner itself inherits an exported `JMS_ORPHAN_CENSUS_RUN_MARKER`, so it is never
/// a fixture candidate; the post-run stray scan runs outside this process tree.
fn runner_lineage() -> io::Result<Vec<u32>> {
    let mut lineage = Vec::new();
    let mut pid = std::process::id();
    loop {
        if lineage.contains(&pid) {
            break;
        }
        lineage.push(pid);
        match pid_ppid(pid)? {
            Some(parent) if parent > 1 && parent != pid => pid = parent,
            _ => break,
        }
    }
    Ok(lineage)
}

/// Non-Z/X processes whose `/proc/<pid>/environ` carries the EXACT line
/// `JMS_ORPHAN_CENSUS_RUN_MARKER=<marker>`. `exec` preserves the environment, so the
/// single-process fixture (`exec sleep 300`) keeps the inherited marker for its whole
/// lifetime. Unreadable environ for an own-uid fixture-eligible process is EVIDENCE
/// UNAVAILABLE (the caller must fail); ENOENT is a raced exit (gone). Foreign-uid
/// processes and the invoking runner lineage cannot be our fixture and are skipped.
fn fixture_tagged_processes(marker: &str) -> Vec<u32> {
    fixture_tagged_processes_checked(marker)
        .unwrap_or_else(|e| panic!("fixture environ evidence unavailable: {e}"))
}

fn fixture_tagged_processes_checked(marker: &str) -> io::Result<Vec<u32>> {
    let expected = format!("{RUN_MARKER_ENV}={marker}");
    let own_uid = unsafe { libc::geteuid() };
    // Every fixture is spawned without setsid, so it inherits this process's
    // session. A login-user manager or desktop daemon owned by the same uid can be
    // non-dumpable (unreadable environ) in a DIFFERENT session and can never carry
    // our marker; skipping it keeps evidence-unavailable meaningful for candidates.
    // SAFETY: getsid(0) queries our own session id.
    let own_sid = unsafe { libc::getsid(0) };
    let lineage = runner_lineage()?;
    let mut tagged = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else {
            return Err(io::Error::other("unreadable /proc directory entry"));
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if lineage.contains(&pid) {
            continue; // invoking test runtime / cargo chain, never a fixture
        }
        let state = match pid_state_pgrp(pid)? {
            None => continue, // raced exit: gone
            Some((state, _)) => state,
        };
        if state == 'Z' || state == 'X' {
            continue;
        }
        let environ = match std::fs::read(format!("/proc/{pid}/environ")) {
            Ok(environ) => environ,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                let owner = match std::fs::metadata(format!("/proc/{pid}")) {
                    Ok(meta) => Some(std::os::unix::fs::MetadataExt::uid(&meta)),
                    Err(me) if me.kind() == io::ErrorKind::NotFound => continue,
                    Err(me) => {
                        return Err(io::Error::new(
                            me.kind(),
                            format!("/proc/{pid} metadata unavailable: {me}"),
                        ));
                    }
                };
                if owner == Some(own_uid) {
                    // SAFETY: getsid(pid) only queries the process session id.
                    let sid = unsafe { libc::getsid(pid as libc::pid_t) };
                    if sid == own_sid {
                        return Err(io::Error::new(
                            e.kind(),
                            format!("unreadable environ for own-uid pid {pid}: {e}"),
                        ));
                    }
                    if sid < 0 {
                        let sid_err = io::Error::last_os_error();
                        if sid_err.kind() == io::ErrorKind::NotFound
                            || sid_err.raw_os_error() == Some(libc::ESRCH)
                        {
                            continue; // raced exit: gone
                        }
                        return Err(io::Error::new(
                            e.kind(),
                            format!("getsid for own-uid pid {pid} unavailable: {sid_err}"),
                        ));
                    }
                }
                continue; // foreign process cannot be our fixture
            }
        };
        if environ
            .split(|byte| *byte == 0)
            .any(|line| line == expected.as_bytes())
        {
            tagged.push(pid);
        }
    }
    Ok(tagged)
}

/// The runner's own process-group id (read from `/proc/self/stat`), so kill targets
/// can be verified to never be the group this test binary lives in.
fn runner_pgrp() -> i32 {
    match pid_state_pgrp(std::process::id()) {
        Ok(Some((_, pgrp))) => pgrp,
        Ok(None) => panic!("runner pid vanished from /proc/self"),
        Err(e) => panic!("runner /proc/self evidence unavailable: {e}"),
    }
}

/// Verified group kill for fixture cleanup: refuses to signal the runner's own group,
/// refuses to signal a group whose ownership cannot be verified, and skips the kill
/// when the recorded member is already gone (its group died with it). Returns whether
/// a kill was attempted on a verified group; `kill(2)`'s return is ignored (an ESRCH
/// race between the member check and the signal is possible), so callers verify by
/// census afterwards.
fn kill_group_verified(pgid: i32, member_pid: u32) -> bool {
    let own = runner_pgrp();
    assert!(
        pgid != own,
        "fixture cleanup refused: target group {pgid} is the runner's own group"
    );
    match pid_state_pgrp(member_pid) {
        Ok(None) => false, // recorded member gone: its group died with it
        Ok(Some((_, member_pgrp))) => {
            assert!(
                member_pgrp == pgid,
                "fixture cleanup refused: /proc says pid {member_pid} lives in group \
                 {member_pgrp}, not target {pgid}"
            );
            // SAFETY: negative pid addresses a process group verified via /proc to
            // contain the fixture's own spawn; group-scoped SIGKILL mirrors the
            // production teardown ordering (never a bare PID).
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
            true
        }
        Err(e) => panic!("fixture cleanup evidence unavailable for pid {member_pid}: {e}"),
    }
}

/// Drop-guard so a failing assertion cannot leak the negative control's survivor (and
/// so a watchdog regression in the positive test cannot leak the fixture's spawn). The
/// kill is verified and never targets the runner's own group.
struct SurvivorCleanup {
    pgid: i32,
    member_pid: u32,
}

impl Drop for SurvivorCleanup {
    fn drop(&mut self) {
        kill_group_verified(self.pgid, self.member_pid);
    }
}

/// Unique tag shared with the child via env (pid + test name + millis).
fn unique_tag(label: &str) -> String {
    format!(
        "jms-orphan-census-{}-{label}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before UNIX_EPOCH")
            .as_millis()
    )
}

fn write_stand_in_script(path: &std::path::Path) {
    std::fs::write(
        path,
        "#!/bin/sh\necho '{\"status\":\"ready\",\"port\":12345}'\nexec sleep 300\n",
    )
    .expect("write stand-in bridge script");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod stand-in bridge script");
}

/// Deadline-bounded child reap. `Ok(true)` when the child was reaped within the
/// bound, `Ok(false)` when the bound expired first; `Err` propagates the probe error.
fn wait_child_bounded(child: &mut std::process::Child, bound: Duration) -> io::Result<bool> {
    let deadline = Instant::now() + bound;
    loop {
        match child.try_wait()? {
            Some(_) => return Ok(true),
            None if Instant::now() >= deadline => return Ok(false),
            None => {
                std::thread::sleep(POLL_STEP); // allow-test-sleep: bounded reap poll
            }
        }
    }
}

/// Deadline-bounded wait until the zombie-aware census finds no live members in a
/// group. Group death is NEVER inferred from a single missing member or from a
/// `kill(0)` probe error: the full census decides, and unreadable evidence fails.
fn wait_survivors_bounded(pgid: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match group_survivors(pgid) {
            Ok(members) if members.is_empty() => return,
            Ok(_) if Instant::now() >= deadline => {
                panic!("group {pgid} survivors did not clear within 5s")
            }
            Ok(_) => {
                std::thread::sleep(POLL_STEP); // allow-test-sleep: bounded census poll
            }
            Err(e) => panic!("group {pgid} evidence unavailable: {e}"),
        }
    }
}

/// Non-reaping observation of the re-exec child's exit via
/// `waitid(P_PID, WNOWAIT | WEXITED | WNOHANG)`: `STATUS` classifies success or
/// failure WITHOUT reaping the leader, so the failure-path child-group SIGKILL is
/// delivered while the unreaped leader still pins the group ID. A probe error (for
/// example `ECHILD`) is EVIDENCE UNAVAILABLE: it never proves the group is pinned and
/// never authorizes a signal.
enum ChildExitProbe {
    Running,
    Exited { success: bool, description: String },
    EvidenceUnavailable(io::Error),
}

fn probe_child_exit(pid: u32) -> ChildExitProbe {
    loop {
        // SAFETY: siginfo_t is a plain C struct; all-zero is a valid initialization
        // and waitid writes it on success.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: P_PID addresses our own child; WNOWAIT observes the exit without
        // reaping it.
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if rc == 0 {
            // SAFETY: waitid populated `info`; si_pid() reads the shared pid field.
            let observed_pid = unsafe { info.si_pid() };
            if observed_pid == 0 {
                return ChildExitProbe::Running;
            }
            if observed_pid != pid as libc::pid_t {
                return ChildExitProbe::EvidenceUnavailable(io::Error::other(format!(
                    "waitid reported unexpected pid {observed_pid} for child {pid}"
                )));
            }
            // SAFETY: waitid populated `info`; si_status() reads the child status.
            let status = unsafe { info.si_status() };
            return match info.si_code {
                libc::CLD_EXITED => ChildExitProbe::Exited {
                    success: status == 0,
                    description: format!("exit status: {status}"),
                },
                libc::CLD_KILLED => ChildExitProbe::Exited {
                    success: false,
                    description: format!("killed by signal {status}"),
                },
                libc::CLD_DUMPED => ChildExitProbe::Exited {
                    success: false,
                    description: format!("dumped core after signal {status}"),
                },
                code => ChildExitProbe::EvidenceUnavailable(io::Error::other(format!(
                    "waitid status code {code} for child {pid} is unclassifiable"
                ))),
            };
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return ChildExitProbe::EvidenceUnavailable(err);
    }
}

/// Parses the `(member_pid, pgrp)` handoff pidfile if it landed and is well formed.
fn recorded_handoff(pidfile: &std::path::Path) -> Option<(u32, i32)> {
    let recorded = std::fs::read_to_string(pidfile).ok()?;
    let mut fields = recorded.split_whitespace();
    let pid = fields.next()?.parse::<u32>().ok()?;
    let pgrp = fields.next()?.parse::<i32>().ok()?;
    Some((pid, pgrp))
}

/// Re-executes this test binary in the requested child mode and returns the recorded
/// `(child_pid, pgrp, child_pgid)` handoff. Bounded 30 s on the child run.
///
/// Isolation: the re-exec child runs in its OWN process group (`process_group(0)`), so
/// every group this fixture might signal is disjoint from the runner's group — even if
/// bridge group attachment regressed and the spawn inherited the child's group instead
/// of the watchdog's.
///
/// Fallback cleanup (pidfile-independent): on a stalled or failed child, this kills the
/// child's group first — it holds the `plain`-mode stand-in, which inherits the child's
/// group by design — then, when the handoff landed, the recorded (guard-mode) bridge
/// group. `guard`-mode bridges are additionally covered by their own watchdog: the
/// child's death closes the liveness pipe either way. The child is reaped with a
/// deadline bound, never an unbounded `wait`.
fn run_child(mode: &str, tag: &str) -> (u32, i32, i32) {
    let tmp = std::env::temp_dir();
    let pidfile = tmp.join(format!("{tag}-pid.txt"));
    let exe = std::env::current_exe().expect("current_exe for census re-exec");
    let mut child = Command::new(&exe)
        .args(["--exact", "orphan_census_child_mode", "--test-threads=1"])
        .env(MODE_ENV, mode)
        .env(TAG_ENV, tag)
        .env(RUN_MARKER_ENV, run_marker())
        .env_remove("CAMEL_JMS_BRIDGE_BINARY_PATH")
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn census child-mode binary");
    let child_pid = child.id();
    let child_pgid = child_pid as i32;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut failure: Option<String> = None;
    // The leader stays UNREAPED until every failure-path kill has been delivered:
    // the waitid probe (WNOWAIT) only observes exit status, so the liveness of the
    // unreaped leader keeps `child_pgid` pinned to this fixture for the group kill.
    let mut group_pinned = true;
    loop {
        match probe_child_exit(child_pid) {
            ChildExitProbe::Running => {
                if Instant::now() >= deadline {
                    failure = Some(format!(
                        "census child-mode run ({mode}) exceeded 30s and was killed"
                    ));
                    break;
                }
                std::thread::sleep(POLL_STEP); // allow-test-sleep: bounded re-exec poll
            }
            ChildExitProbe::Exited { success: true, .. } => break,
            ChildExitProbe::Exited {
                success: false,
                description,
            } => {
                failure = Some(format!("child-mode run ({mode}) failed: {description}"));
                break;
            }
            ChildExitProbe::EvidenceUnavailable(err) => {
                // A probe error (ECHILD, ...) is evidence unavailable: it never proves
                // pinning and never authorizes a signal. Treat it as a failure.
                group_pinned = false;
                failure = Some(format!(
                    "child-mode run ({mode}) exit evidence unavailable for leader \
                     {child_pid}: {err} (no signal authorized)"
                ));
                break;
            }
        }
    }
    if let Some(mut message) = failure {
        if group_pinned {
            // Kills are delivered FIRST — while the unreaped leader still pins the
            // child group ID — and only then are the bounded waits run:
            // (1) the child's group: the child was spawned with process_group(0)
            //     (disjoint from the runner's group by construction) and its leader
            //     is still unreaped, so this group ID is pinned to the fixture (the
            //     `plain` stand-in inherits this group by design);
            // SAFETY: negative pid addresses the fixture child's own group, pinned
            // by the still-unreaped leader spawned with process_group(0).
            unsafe { libc::kill(-child_pgid, libc::SIGKILL) };
            // (2) the recorded bridge group from the pidfile, if the handoff landed.
            if let Some((pid, pgrp)) = recorded_handoff(&pidfile) {
                kill_group_verified(pgrp, pid);
            }
        } else {
            message.push_str("; probe evidence unavailable never authorizes a signal");
        }
        // Reap the leader with a BOUNDED try_wait loop only AFTER the kills.
        match wait_child_bounded(&mut child, Duration::from_secs(2)) {
            Ok(true) => {}
            Ok(false) => {
                message.push_str(&format!("; leader {child_pid} did not reap within 2s"));
            }
            Err(e) => message.push_str(&format!("; leader {child_pid} reap error: {e}")),
        }
        // Bounded census-based group-death waits run after every kill and the reap.
        wait_survivors_bounded(child_pgid);
        if let Some((_, pgrp)) = recorded_handoff(&pidfile) {
            wait_survivors_bounded(pgrp);
        }
        // The handoff pidfile is kept on failure as evidence for the regression
        // test; the caller removes it.
        panic!("{message}");
    }
    let reaped =
        wait_child_bounded(&mut child, Duration::from_secs(2)).expect("reap census child binary");
    assert!(
        reaped,
        "census child-mode leader {child_pid} was not reaped within 2s after exit"
    );
    let recorded = std::fs::read_to_string(&pidfile)
        .unwrap_or_else(|e| panic!("read census pidfile {}: {e}", pidfile.display()));
    let mut parts = recorded.split_whitespace();
    let recorded_pid: u32 = parts
        .next()
        .unwrap_or_else(|| panic!("pidfile missing child pid"))
        .parse()
        .expect("parse child pid");
    let pgrp: i32 = parts
        .next()
        .unwrap_or_else(|| panic!("pidfile missing pgrp"))
        .parse()
        .expect("parse pgrp");
    std::fs::remove_file(&pidfile).ok();
    (recorded_pid, pgrp, child_pgid)
}

#[tokio::test(flavor = "multi_thread")]
async fn orphan_census_child_mode() {
    // No-op unless re-executed by a parent test below.
    let Ok(mode) = std::env::var(MODE_ENV) else {
        return;
    };
    let tag = std::env::var(TAG_ENV).expect("census tag env");
    let tmp = std::env::temp_dir();
    let pidfile = tmp.join(format!("{tag}-pid.txt"));

    match mode.as_str() {
        MODE_GUARD => {
            let script = tmp.join(format!("{tag}-standin.sh"));
            write_stand_in_script(&script);
            // Tag-derived journal root so the parent test can clean it up after the
            // census confirms the bridge is dead (the bridge config points here).
            let journal_root = tmp.join(format!("{tag}-journal"));
            let journal_dir = journal_root.join("journal");
            camel_component_jms::config::ensure_attempt_journal_dir(&journal_dir)
                .expect("create attempt-journal dir");
            let broker_key = camel_component_jms::config::attempt_journal_broker_key(
                "jms-orphan-census",
                &BrokerType::ActiveMq,
                "tcp://127.0.0.1:1",
            );
            let config = BridgeProcessConfig::jms(
                script,
                "tcp://127.0.0.1:1".to_string(),
                BrokerType::ActiveMq,
                Some("admin".to_string()),
                Some(Redacted::new("admin".to_string())),
                10_000,
                30_000,
                30_000,
                Some(journal_dir.to_string_lossy().into_owned()),
                Some(broker_key),
                None,
            );
            let process = BridgeProcess::start(&config)
                .await
                .expect("stand-in bridge spawn (ready line expected from script)");
            let pid = process.child_pid().expect("child pid after ready line");
            let (_, pgrp) = pid_state_pgrp(pid)
                .expect("bridge child /proc evidence readable")
                .expect("bridge child must exist right after start");
            // Publish the handoff BEFORE the leak-under-test: a write failure here
            // panics while `process` is still owned, so its Drop runs the synchronous
            // guard cleanup (the reap path — not the EOF backstop this suite tests).
            std::fs::write(&pidfile, format!("{pid} {pgrp}\n"))
                .expect("write census pidfile (guard mode)");
            // THE LEAK UNDER TEST: exactly the shared-pool shape — the handle is never
            // dropped, so only the GroupGuard EOF backstop can kill this group.
            std::mem::forget(process);
            // The journal root is intentionally left on disk until the parent test
            // removes it after the census (the leak-under-test bridge references it;
            // removing the PathBuf variable here would be a trivial no-op).
            // Handoff already published above (write-before-forget discipline).
            return;
        }
        MODE_PLAIN => {
            let script = tmp.join(format!("{tag}-standin.sh"));
            write_stand_in_script(&script);
            // Unguarded spawn that INHERITS this child binary's process group (the
            // re-exec child was isolated with process_group(0), so the group is
            // disjoint from the runner's): survives the child's exit and must be seen
            // by the census (negative control). Recording the CHILD's pgid — not the
            // stand-in's own group — makes the parent's fallback cleanup independent
            // of pidfile publication: even a stall between spawn and handoff leaves
            // the stand-in killable via the child's group.
            let plain = Command::new(&script)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn unguarded stand-in");
            let pid = plain.id();
            let (_, child_pgrp) = pid_state_pgrp(std::process::id())
                .expect("child binary /proc/self evidence readable")
                .expect("child binary must exist while running");
            if let Err(e) = std::fs::write(&pidfile, format!("{pid} {child_pgrp}\n")) {
                // Fixture cleanup: the stand-in inherits this child binary's group,
                // which leads itself (process_group(0) isolation — disjoint from the
                // parent runner's group by construction), so killing it removes the
                // spawn without touching the runner.
                // SAFETY: negative pid addresses this child binary's own group,
                // isolated via process_group(0) at spawn.
                unsafe { libc::kill(-child_pgrp, libc::SIGKILL) };
                panic!("write census pidfile {}: {e}", pidfile.display());
            }
            std::mem::forget(plain);
            // Handoff already written above (write-first discipline).
            return;
        }
        MODE_FAIL_AFTER_SPAWN => {
            let script = tmp.join(format!("{tag}-standin.sh"));
            write_stand_in_script(&script);
            // The marker is forwarded explicitly into the unguarded stand-in (which
            // inherits this child binary's isolated process group, disjoint from the
            // runner's by process_group(0)); `exec sleep 300` preserves the env.
            let marker = std::env::var(RUN_MARKER_ENV)
                .expect("failure-mode child must inherit the run marker env");
            let plain = Command::new(&script)
                .env(RUN_MARKER_ENV, marker)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn unguarded stand-in");
            let pid = plain.id();
            let (_, child_pgrp) = pid_state_pgrp(std::process::id())
                .expect("failure-mode child /proc/self evidence readable")
                .expect("failure-mode child must exist while running");
            if let Err(e) = std::fs::write(&pidfile, format!("{pid} {child_pgrp}\n")) {
                // Fixture cleanup: the stand-in inherits this child binary's group.
                // SAFETY: negative pid addresses this child binary's own isolated
                // group, disjoint from the runner's by process_group(0).
                unsafe { libc::kill(-child_pgrp, libc::SIGKILL) };
                panic!("write census pidfile {}: {e}", pidfile.display());
            }
            std::mem::forget(plain);
            // Exit non-zero AFTER the live tagged stand-in exists and the handoff is
            // published, so the parent failure path must clean up a live fixture.
            std::process::exit(1);
        }
        other => panic!("unknown census child mode: {other}"),
    }
}

#[test]
fn guarded_bridge_leaves_zero_orphans() {
    let _serial = FIXTURE_SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let tag = unique_tag("guard");
    let (child_pid, pgrp, _child_pgid) = run_child(MODE_GUARD, &tag);
    // Fixture fallback: if the watchdog has regressed and the assertion below fails,
    // this verified drop-guard cleanup-kills the survivor so the suite never leaves
    // its own spawn behind (the test still fails — cleanup never hides a leak).
    let _fallback = SurvivorCleanup {
        pgid: pgrp,
        member_pid: child_pid,
    };

    // Bounded census poll: the watchdog EOF kill should land in milliseconds; the
    // window tolerates loaded machines. Unverifiable evidence fails immediately —
    // it is never downgraded to "gone".
    let start = Instant::now();
    loop {
        match group_survivors(pgrp) {
            Err(e) => panic!("census evidence unavailable for group {pgrp}: {e}"),
            Ok(survivors) if survivors.is_empty() => break, // contract holds
            Ok(survivors) => {
                assert!(
                    Instant::now() - start < CENSUS_WINDOW,
                    "LEAK: guarded bridge group {pgrp} survived parent exit; \
                     live members: {survivors:?}"
                );
                std::thread::sleep(POLL_STEP); // allow-test-sleep: bounded census poll
            }
        }
    }
    cleanup_fixture_litter(&tag);
}

/// Best-effort removal of the fixture's disk litter (stand-in script, journal root,
/// pidfile). Process hygiene is the census's job; this only cleans TMPDIR after the
/// census has confirmed every fixture process is dead.
fn cleanup_fixture_litter(tag: &str) {
    let tmp = std::env::temp_dir();
    std::fs::remove_file(tmp.join(format!("{tag}-standin.sh"))).ok();
    std::fs::remove_dir_all(tmp.join(format!("{tag}-journal"))).ok();
    std::fs::remove_file(tmp.join(format!("{tag}-pid.txt"))).ok();
}

#[test]
fn census_detects_unguarded_survivor_negative_control() {
    let _serial = FIXTURE_SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let tag = unique_tag("plain");
    let (child_pid, pgrp, _child_pgid) = run_child(MODE_PLAIN, &tag);
    // If the assertions below fail, this verified drop-guard kills the survivor group
    // so the suite never leaves the orphan it exists to detect.
    let _cleanup = SurvivorCleanup {
        pgid: pgrp,
        member_pid: child_pid,
    };

    // The census MUST see the RECORDED stand-in pid alive; a census that reports an
    // empty survivor list — or only unrelated members — here is blind and the test
    // must fail.
    let start = Instant::now();
    let seen = loop {
        match group_survivors(pgrp) {
            Err(e) => panic!("census evidence unavailable for group {pgrp}: {e}"),
            Ok(survivors) => {
                if survivors.iter().any(|(pid, _)| *pid == child_pid) {
                    break survivors;
                }
                assert!(
                    Instant::now() - start < CENSUS_WINDOW,
                    "BLIND CENSUS: recorded stand-in pid {child_pid} in group {pgrp} \
                     was not detected as a live survivor (seen: {survivors:?}) — \
                     the proof cannot fail and is invalid"
                );
                std::thread::sleep(POLL_STEP); // allow-test-sleep: bounded census poll
            }
        }
    };
    assert!(
        seen.iter()
            .any(|(pid, state)| *pid == child_pid && *state != 'Z' && *state != 'X'),
        "negative control must find the recorded stand-in pid {child_pid} live, got {seen:?}"
    );

    // Cleanup: verified group kill, then bounded verify that nothing live remains.
    kill_group_verified(pgrp, child_pid);
    let start = Instant::now();
    loop {
        match group_survivors(pgrp) {
            Err(e) => panic!("census evidence unavailable after cleanup: {e}"),
            Ok(survivors) if survivors.is_empty() => break,
            Ok(_) => {
                assert!(
                    Instant::now() - start < CLEANUP_WINDOW,
                    "negative-control group {pgrp} did not die within {CLEANUP_WINDOW:?}"
                );
                std::thread::sleep(POLL_STEP); // allow-test-sleep: bounded cleanup poll
            }
        }
    }
    cleanup_fixture_litter(&tag);
}

/// Thin catch_unwind helper: runs `run_child` and returns its panic message.
fn run_child_failure_message(mode: &str, tag: &str) -> String {
    let payload = std::panic::catch_unwind(|| {
        let _ = run_child(mode, tag);
    })
    .expect_err("run_child must panic on child failure");
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else {
        "non-string panic payload".to_string()
    }
}

#[test]
fn run_child_failure_cleans_up_fixture() {
    let _serial = FIXTURE_SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let tag = unique_tag("fail-after-spawn");
    let marker = run_marker().to_string();
    let pidfile = std::env::temp_dir().join(format!("{tag}-pid.txt"));
    let message = run_child_failure_message(MODE_FAIL_AFTER_SPAWN, &tag);

    // The failure path must reap the unreaped leader after signaling its pinned
    // group. Under process_group(0) the handoff's child pgid is the leader pid.
    let recorded = std::fs::read_to_string(&pidfile)
        .unwrap_or_else(|e| panic!("read failure-path handoff {}: {e}", pidfile.display()));
    std::fs::remove_file(&pidfile).ok();
    let mut fields = recorded.split_whitespace();
    let stand_in_pid: u32 = fields
        .next()
        .expect("failure handoff missing stand-in pid")
        .parse()
        .expect("parse failure handoff stand-in pid");
    let leader_pid: u32 = fields
        .next()
        .expect("failure handoff missing child pgid")
        .parse()
        .expect("parse failure handoff child pgid");
    // Unconditional hygiene fallback on the red path: if the failure path regressed
    // and left the tagged stand-in alive, kill its verified group now (skip-if-gone
    // is inside the helper) BEFORE the survivor assertion. The assertions still fire.
    kill_group_verified(leader_pid as i32, stand_in_pid);
    let leader_probe = pid_state_pgrp(leader_pid).expect("leader /proc evidence readable");
    assert!(
        leader_probe.is_none(),
        "re-exec child leader {leader_pid} was not reaped: still present as {leader_probe:?}"
    );

    // Group cleanup must have killed the live tagged stand-in: an empty list proves
    // no tagged survivor outlived the failure path.
    let tagged = fixture_tagged_processes(&marker);
    assert!(
        tagged.is_empty(),
        "failure path left live tagged fixture processes (marker {marker}): {tagged:?}"
    );

    assert!(
        message.contains(&format!("child-mode run ({MODE_FAIL_AFTER_SPAWN}) failed")),
        "panic message must name the failure, got: {message}"
    );
    cleanup_fixture_litter(&tag);
}
