//! Scenario tests for bounded post-exit pipe drain.

use super::tests::{make_global, make_producer, make_profile, result_from_body, set_args};
use super::*;
use crate::config::ArgPolicy;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

fn make_producer_with_semaphore(profile: ExecProfile, semaphore: Arc<Semaphore>) -> ExecProducer {
    let mut producer = make_producer(profile);
    producer.semaphore = semaphore;
    producer
}

/// Run the producer through the mode seam with a 10 s test-hang guard.
async fn run_bounded(
    producer: &ExecProducer,
    ex: &mut Exchange,
    mode: process::ExitWatchMode,
) -> Result<(), CamelError> {
    tokio::time::timeout(Duration::from_secs(10), producer.run_with_mode(ex, mode))
        .await
        .expect("test must not hang")
}

fn decode_stdout(result: &ExecResult) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(&result.stdout)
        .expect("stdout must be valid base64")
}

fn decode_stderr(result: &ExecResult) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(&result.stderr)
        .expect("stderr must be valid base64")
}

fn parse_grandchild_pid(stdout: &[u8]) -> u32 {
    let text = String::from_utf8_lossy(stdout);
    text.split_whitespace()
        .next()
        .and_then(|tok| tok.parse::<u32>().ok())
        .unwrap_or_else(|| panic!("no grandchild pid in stdout: {text:?}"))
}

fn assert_exec_headers(
    ex: &Exchange,
    timed_out: bool,
    stdout_truncated: bool,
    stderr_truncated: bool,
) {
    let headers = &ex.input.headers;
    assert_eq!(
        headers.get(crate::headers::CAMEL_EXEC_TIMED_OUT),
        Some(&serde_json::Value::Bool(timed_out)),
        "CamelExecTimedOut header"
    );
    assert_eq!(
        headers.get(crate::headers::CAMEL_EXEC_STDOUT_TRUNCATED),
        Some(&serde_json::Value::Bool(stdout_truncated)),
        "CamelExecStdoutTruncated header"
    );
    assert_eq!(
        headers.get(crate::headers::CAMEL_EXEC_STDERR_TRUNCATED),
        Some(&serde_json::Value::Bool(stderr_truncated)),
        "CamelExecStderrTruncated header"
    );
}

#[cfg(target_os = "linux")]
fn proc_state(pid: u32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.trim_start().chars().next()
}

#[cfg(target_os = "linux")]
async fn process_stopped(pid: u32) -> bool {
    tokio::time::timeout(Duration::from_secs(5), async {
        for _ in 0..100 {
            if matches!(proc_state(pid), None | Some('Z') | Some('X')) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await; // allow-test-sleep: bounded /proc/<pid> exit poll
        }
        false
    })
    .await
    .unwrap_or(false)
}

#[cfg(unix)]
fn process_running(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        matches!(proc_state(pid), Some(c) if c != 'Z' && c != 'X')
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // SAFETY: kill(pid, 0) only probes whether the validated test pid exists.
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
}

#[cfg(unix)]
fn kill_grandchild_cleanup(pid: u32) {
    assert!(pid >= 2, "validated grandchild pid");
    assert!(
        i32::try_from(pid).is_ok(),
        "grandchild pid fits in pid_t: {pid}"
    );
    // SAFETY: pid is the grandchild launched by this test's `sh`, parsed
    // from stdout and validated (>= 2, fits i32); SIGKILL cleans up only
    // that test process.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
}

#[cfg(unix)]
struct KillOnDrop(Option<u32>);

#[cfg(unix)]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            kill_grandchild_cleanup(pid);
        }
    }
}

#[cfg(unix)]
struct FixtureGuard {
    dir: PathBuf,
    pid: Option<u32>,
}

#[cfg(unix)]
impl FixtureGuard {
    fn cleanup(&mut self) {
        if let Some(pid) = self.pid.take()
            && pid >= 2
            && i32::try_from(pid).is_ok()
        {
            // SAFETY: pid is the grandchild launched by this test's
            // `sh`, parsed from the marker file and validated (>= 2,
            // fits i32); SIGKILL cleans up only that test process.
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
impl Drop for FixtureGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn background_grandchild_holding_pipe_returns_within_deadline() {
    tokio::time::timeout(Duration::from_secs(10), async {
        if process::open_pidfd(std::process::id()).is_none() {
            eprintln!("pidfd unavailable; skipping group-kill assertions");
            return;
        }
        let semaphore = Arc::new(Semaphore::new(1));
        let profile = make_profile("sh", ArgPolicy::Any, vec![0], 1);
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(
            &mut ex,
            vec!["-c", "sleep 30 2>/dev/null & echo $!; printf partial"],
        );

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::Auto).await;
        let elapsed = start.elapsed();
        // Budget is 1 s deadline + 500 ms grace floor; 5 s is CI tolerance,
        // far below the 30 s grandchild hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert!(res.is_ok(), "run failed: {res:?}");

        let result = result_from_body(&ex);
        assert!(result.timed_out, "timed_out must be true");
        assert_eq!(result.exit_code, None);
        let stdout = decode_stdout(&result);
        assert!(
            String::from_utf8_lossy(&stdout).contains("partial"),
            "stdout must contain partial: {stdout:?}"
        );
        let pid = parse_grandchild_pid(&stdout);
        assert!(result.stdout_truncated);
        assert!(!result.stderr_truncated);
        assert_exec_headers(&ex, true, true, false);
        assert!(
            process_stopped(pid).await,
            "grandchild {pid} must be stopped"
        );
        assert_eq!(semaphore.available_permits(), 1);
        let permit = semaphore
            .clone()
            .try_acquire_owned()
            .expect("single permit must be reacquirable");
        drop(permit);
    })
    .await
    .expect("test must not hang");
}

#[cfg(unix)]
#[tokio::test]
async fn drain_expiry_removes_stale_exit_code_header() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let semaphore = Arc::new(Semaphore::new(1));
        let profile = make_profile("sh", ArgPolicy::Any, vec![0], 1);
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(
            &mut ex,
            vec!["-c", "sleep 30 2>/dev/null & echo $!; printf partial"],
        );
        ex.input.headers.insert(
            crate::headers::CAMEL_EXEC_EXIT_CODE.to_string(),
            serde_json::Value::from(7),
        );
        ex.input.headers.insert(
            crate::headers::CAMEL_EXEC_EXIT_ACCEPTED.to_string(),
            serde_json::Value::Bool(true),
        );

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::Auto).await;
        let elapsed = start.elapsed();
        // Budget is 1 s deadline + 500 ms grace floor; 5 s is CI tolerance,
        // far below the 30 s grandchild hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert!(res.is_ok(), "run failed: {res:?}");

        let result = result_from_body(&ex);
        assert!(result.timed_out, "timed_out must be true");
        assert_eq!(result.exit_code, None);
        let stdout = decode_stdout(&result);
        assert!(
            String::from_utf8_lossy(&stdout).contains("partial"),
            "stdout must contain partial: {stdout:?}"
        );
        let pid = parse_grandchild_pid(&stdout);
        let _pid_guard = KillOnDrop(Some(pid));
        assert!(
            !ex.input
                .headers
                .contains_key(crate::headers::CAMEL_EXEC_EXIT_CODE),
            "stale CamelExecExitCode header must be removed on drain expiry"
        );
        assert_eq!(
            ex.input
                .headers
                .get(crate::headers::CAMEL_EXEC_EXIT_ACCEPTED),
            Some(&serde_json::Value::Bool(false)),
            "CamelExecExitAccepted must be false"
        );
        assert_eq!(semaphore.available_permits(), 1);
        let permit = semaphore
            .clone()
            .try_acquire_owned()
            .expect("single permit must be reacquirable");
        drop(permit);
    })
    .await
    .expect("test must not hang");
}

#[cfg(unix)]
#[tokio::test]
async fn pidfd_unavailable_fallback_returns_bounded_without_group_signal() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let semaphore = Arc::new(Semaphore::new(1));
        let profile = make_profile("sh", ArgPolicy::Any, vec![0], 1);
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(
            &mut ex,
            vec!["-c", "sleep 30 2>/dev/null & echo $!; printf partial"],
        );

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::ReapOnly).await;
        let elapsed = start.elapsed();
        // Budget is 1 s deadline + 500 ms grace floor; 5 s is CI tolerance,
        // far below the 30 s grandchild hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert!(res.is_ok(), "run failed: {res:?}");

        let result = result_from_body(&ex);
        assert!(result.timed_out, "timed_out must be true");
        assert_eq!(result.exit_code, None);
        let stdout = decode_stdout(&result);
        assert!(
            String::from_utf8_lossy(&stdout).contains("partial"),
            "stdout must contain partial: {stdout:?}"
        );
        let pid = parse_grandchild_pid(&stdout);
        let _pid_guard = KillOnDrop(Some(pid));
        assert!(result.stdout_truncated);
        assert!(!result.stderr_truncated);
        assert_exec_headers(&ex, true, true, false);
        assert!(
            process_running(pid),
            "grandchild {pid} must still run after reap-only fallback"
        );
        assert_eq!(semaphore.available_permits(), 1);
        let permit = semaphore
            .clone()
            .try_acquire_owned()
            .expect("single permit must be reacquirable");
        drop(permit);
    })
    .await
    .expect("test must not hang");
}

#[cfg(unix)]
#[tokio::test]
async fn normal_exit_drains_stdout_and_stderr_fully() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let semaphore = Arc::new(Semaphore::new(1));
        let profile = make_profile("sh", ArgPolicy::Any, vec![0], 5);
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(&mut ex, vec!["-c", "printf out-a; printf err-b >&2"]);

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::Auto).await;
        let elapsed = start.elapsed();
        // Budget is 5 s deadline + 500 ms grace floor; 5 s is CI tolerance,
        // far below the 30 s hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert!(res.is_ok(), "run failed: {res:?}");

        let result = result_from_body(&ex);
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.timed_out);
        assert_eq!(decode_stdout(&result), b"out-a");
        assert_eq!(decode_stderr(&result), b"err-b");
        assert!(!result.stdout_truncated);
        assert!(!result.stderr_truncated);
        assert_exec_headers(&ex, false, false, false);
        assert_eq!(semaphore.available_permits(), 1);
    })
    .await
    .expect("test must not hang");
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_reports_timed_out_and_releases_permit() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let semaphore = Arc::new(Semaphore::new(1));
        let profile = make_profile("sleep", ArgPolicy::Any, vec![0], 1);
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(&mut ex, vec!["30"]);

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::Auto).await;
        let elapsed = start.elapsed();
        // Budget is 1 s deadline + 500 ms grace floor; 5 s is CI tolerance,
        // far below the 30 s hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert!(res.is_ok(), "run failed: {res:?}");

        let result = result_from_body(&ex);
        assert!(result.timed_out, "timed_out must be true");
        assert_eq!(result.exit_code, None);
        assert!(!result.stdout_truncated);
        assert!(!result.stderr_truncated);
        assert_exec_headers(&ex, true, false, false);
        assert_eq!(semaphore.available_permits(), 1);
    })
    .await
    .expect("test must not hang");
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_preserves_cap_truncation() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let semaphore = Arc::new(Semaphore::new(1));
        let mut profile = make_profile("sh", ArgPolicy::Any, vec![0], 1);
        profile.stdout_max_bytes = 1024;
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(
            &mut ex,
            vec![
                "-c",
                "i=0; while [ $i -lt 64 ]; do printf \"%064d\" 0; i=$((i+1)); done; exec sleep 30",
            ],
        );

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::Auto).await;
        let elapsed = start.elapsed();
        // Budget is 1 s deadline + 500 ms grace floor; 5 s is CI tolerance,
        // far below the 30 s hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert!(res.is_ok(), "run failed: {res:?}");

        let result = result_from_body(&ex);
        assert!(result.timed_out, "timed_out must be true");
        assert_eq!(result.exit_code, None);
        let stdout = decode_stdout(&result);
        assert_eq!(stdout.len(), 1024);
        assert!(result.stdout_truncated);
        assert!(!result.stderr_truncated);
        assert_exec_headers(&ex, true, true, false);
    })
    .await
    .expect("test must not hang");
}

#[cfg(unix)]
#[tokio::test]
async fn stdin_only_expiry_preserves_exit_code_and_sends_no_group_signal() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let semaphore = Arc::new(Semaphore::new(1));
        let profile = make_profile("sh", ArgPolicy::Any, vec![0], 1);
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(
            &mut ex,
            vec![
                "-c",
                "exec 3<&0; sleep 30 <&3 3<&- >/dev/null 2>/dev/null & exec 3<&-; echo $!",
            ],
        );
        ex.input.body = Body::Bytes(bytes::Bytes::from(vec![b'x'; 256 * 1024]));

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::Auto).await;
        let elapsed = start.elapsed();
        // Budget is 1 s deadline + 500 ms grace floor; 5 s is CI tolerance,
        // far below the 30 s hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        assert!(res.is_ok(), "run failed: {res:?}");

        let result = result_from_body(&ex);
        assert!(!result.timed_out, "stdin-only expiry must not time out");
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.stdout_truncated);
        assert!(!result.stderr_truncated);
        assert_exec_headers(&ex, false, false, false);
        let pid = parse_grandchild_pid(&decode_stdout(&result));
        let _pid_guard = KillOnDrop(Some(pid));
        assert!(
            process_running(pid),
            "grandchild {pid} must still run (no group signal)"
        );
        assert_eq!(semaphore.available_permits(), 1);
    })
    .await
    .expect("test must not hang");
}

#[tokio::test]
async fn shell_denied_returns_before_acquire() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let semaphore = Arc::new(Semaphore::new(1));
        let mut profile = make_profile("sh", ArgPolicy::Any, vec![0], 30);
        profile.allow_shell = false;
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let held = semaphore
            .clone()
            .try_acquire_owned()
            .expect("sole permit must be free");
        let mut ex = Exchange::default();
        set_args(&mut ex, vec!["-c", "true"]);

        let start = Instant::now();
        let res = run_bounded(&producer, &mut ex, process::ExitWatchMode::Auto).await;
        let elapsed = start.elapsed();
        // Shell denial is pre-acquire; 5 s is CI tolerance, far below the
        // 30 s hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        match res {
            Err(CamelError::ProcessorErrorWithSource(_, source)) => {
                assert!(
                    matches!(
                        source.downcast_ref::<ExecError>(),
                        Some(ExecError::ShellRejected { .. })
                    ),
                    "expected ShellRejected, got {source:?}"
                );
            }
            other => panic!("expected ProcessorErrorWithSource(ShellRejected), got {other:?}"),
        }
        assert_eq!(
            semaphore.available_permits(),
            0,
            "held permit must be unchanged"
        );
        drop(held);
        assert_eq!(semaphore.available_permits(), 1);
    })
    .await
    .expect("test must not hang");
}

#[tokio::test]
async fn spawn_failure_after_permit_releases_permit() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let start = Instant::now();
        let semaphore = Arc::new(Semaphore::new(1));
        let mut profile = make_profile("echo", ArgPolicy::Any, vec![0], 30);
        profile.canonical_executable = Some(PathBuf::from(
            "/nonexistent/exec-bounded-pipe-drain-no-such-bin",
        ));
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let held = semaphore
            .clone()
            .try_acquire_owned()
            .expect("sole permit must be free");
        let mut handle = tokio::spawn(async move {
            let mut ex = Exchange::default();
            producer.run(&mut ex).await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(200), &mut handle)
                .await
                .is_err(),
            "run must stay pending while the sole permit is held"
        );
        drop(held);
        let joined = tokio::time::timeout(Duration::from_secs(10), &mut handle)
            .await // allow-test-wait: bounded by 10s tokio::time::timeout
            .expect("run task must finish after permit release")
            .expect("spawned run task must not be cancelled");
        let elapsed = start.elapsed();
        // 200 ms permit-held probe + spawn failure; 5 s is CI tolerance,
        // far below the 30 s hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
        match joined {
            Err(CamelError::ProcessorErrorWithSource(_, source)) => {
                match source.downcast_ref::<ExecError>() {
                    Some(ExecError::Spawn(e)) => {
                        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
                    }
                    other => panic!("expected Spawn(NotFound), got {other:?}"),
                }
            }
            other => panic!("expected ProcessorErrorWithSource(Spawn), got {other:?}"),
        }
        assert_eq!(semaphore.available_permits(), 1);
    })
    .await
    .expect("test must not hang");
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_mid_drain_releases_permit_and_aborts_tasks() {
    tokio::time::timeout(Duration::from_secs(10), async {
        use std::os::unix::fs::DirBuilderExt;
        let start = Instant::now();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("exec-cancel-{}-{}", std::process::id(), nanos));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .expect("fresh private fixture dir");
        let root = make_global()
            .canonical_workspace_root
            .clone()
            .expect("canonical workspace root");
        let canonical_dir = dir.canonicalize().expect("canonical fixture dir");
        let relative_dir = canonical_dir
            .strip_prefix(&root)
            .expect("fixture dir under canonical temp root")
            .to_path_buf();
        let mut guard = FixtureGuard {
            dir: canonical_dir,
            pid: None,
        };

        let semaphore = Arc::new(Semaphore::new(1));
        let mut profile = make_profile("sh", ArgPolicy::Any, vec![0], 30);
        profile.working_dir = relative_dir
            .to_str()
            .expect("fixture path is UTF-8")
            .to_string();
        let producer = make_producer_with_semaphore(profile, Arc::clone(&semaphore));
        let mut ex = Exchange::default();
        set_args(
            &mut ex,
            vec![
                "-c",
                "sleep 10 & echo $! > \"$1\"; printf partial",
                "sh",
                "marker.pid",
            ],
        );

        let baseline = tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks();
        let mut handle = tokio::spawn(async move { producer.run(&mut ex).await });

        let marker_path = guard.dir.join("marker.pid");
        let mut ready = false;
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..500 {
                let marker_ready = std::fs::read_to_string(&marker_path)
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .filter(|pid| *pid >= 2 && i32::try_from(*pid).is_ok());
                if let Some(pid) = marker_ready {
                    guard.pid = Some(pid);
                    let alive = tokio::runtime::Handle::current()
                        .metrics()
                        .num_alive_tasks();
                    if alive >= baseline + 3 && !handle.is_finished() {
                        ready = true;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await; // allow-test-sleep: bounded wait for drain readiness
            }
        })
        .await
        .expect("drain readiness poll must not hang");
        assert!(
            ready,
            "marker pid, baseline+3 alive tasks, and pending run task before abort"
        );

        handle.abort();
        let join_res = tokio::time::timeout(Duration::from_secs(10), &mut handle)
            .await // allow-test-wait: bounded by 10s tokio::time::timeout
            .expect("cancelled run task must resolve");
        let join_err = join_res.expect_err("cancelled run task must yield JoinError");
        assert!(join_err.is_cancelled(), "expected cancelled JoinError");

        let post_abort_quiesced = tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..300 {
                if tokio::runtime::Handle::current()
                    .metrics()
                    .num_alive_tasks()
                    <= baseline
                {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await; // allow-test-sleep: bounded wait for aborted task cleanup
            }
            false
        })
        .await
        .expect("post-abort task-count poll must not hang");

        guard.cleanup();
        assert!(
            post_abort_quiesced,
            "aborted run must abort its drain tasks (alive tasks <= baseline)"
        );
        assert_eq!(semaphore.available_permits(), 1);
        let elapsed = start.elapsed();
        // Readiness and abort drive path; 5 s is CI tolerance, far below the
        // 10 s grandchild lifetime and 30 s hang.
        assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
    })
    .await
    .expect("test must not hang");
}
