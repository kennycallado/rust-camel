//! process.rs — OS layer: spawn, capped IO drain, process-tree kill.

use bytes::Bytes;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

#[cfg(target_os = "linux")]
use std::os::fd::{FromRawFd, OwnedFd};

/// Result of a successful (possibly timed-out) execution.
pub struct RawResult {
    pub stdout: Bytes,
    pub stderr: Bytes,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
}

/// Drain a reader into Bytes, stopping storage (but continuing to drain) once
/// `cap` is reached. Sets truncated=true if the stream exceeded the cap.
pub async fn drain_with_cap<R: tokio::io::AsyncRead + Unpin>(r: R, cap: usize) -> (Bytes, bool) {
    let mut buf = Vec::with_capacity(cap.min(8192));
    let mut reader = r;
    let mut truncated = false;
    let mut tmp = [0u8; 8192];
    loop {
        match reader.read(&mut tmp).await {
            Ok(0) => break,
            Ok(n) => {
                if !truncated {
                    let space = cap - buf.len();
                    if n <= space {
                        buf.extend_from_slice(&tmp[..n]);
                    } else {
                        // Store the prefix that fits, then flip truncated.
                        // Keep draining so the child never blocks on a full pipe.
                        buf.extend_from_slice(&tmp[..space]);
                        truncated = true;
                    }
                }
            }
            Err(e) => {
                tracing::debug!(error = %e, "drain read interrupted");
                break;
            }
        }
    }
    (Bytes::from(buf), truncated)
}

/// Which output stream of a child a drain capture applies to.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DrainStream {
    Out,
    Err,
}

struct StreamState {
    buf: Vec<u8>,
    cap_truncated: bool,
    done: bool,
}

struct DrainPairState {
    frozen: bool,
    frozen_snapshot: Option<FrozenDrain>,
    out: StreamState,
    err: StreamState,
}

/// Shared stdout/stderr capture frozen at one coherent point under one lock.
pub(crate) struct DrainPair {
    state: Mutex<DrainPairState>,
}

/// Snapshot of one stream at the drain freeze point.
#[derive(Clone)]
pub(crate) struct FrozenStream {
    pub bytes: Bytes,
    pub truncated: bool,
    pub done: bool,
}

/// Snapshot of both streams at the drain freeze point.
#[derive(Clone)]
pub(crate) struct FrozenDrain {
    pub out: FrozenStream,
    pub err: FrozenStream,
}

impl DrainPair {
    pub(crate) fn new() -> Arc<Self> {
        let empty = || StreamState {
            buf: Vec::new(),
            cap_truncated: false,
            done: false,
        };
        Arc::new(Self {
            state: Mutex::new(DrainPairState {
                frozen: false,
                frozen_snapshot: None,
                out: empty(),
                err: empty(),
            }),
        })
    }

    fn stream_mut(state: &mut DrainPairState, stream: DrainStream) -> &mut StreamState {
        match stream {
            DrainStream::Out => &mut state.out,
            DrainStream::Err => &mut state.err,
        }
    }

    /// Append a chunk from `stream`, storing up to `cap` bytes in total.
    /// No-op once frozen. Keeps draining past the cap without storing more.
    pub(crate) fn append(&self, stream: DrainStream, chunk: &[u8], cap: usize) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.frozen {
            return;
        }
        let s = Self::stream_mut(&mut state, stream);
        if s.cap_truncated {
            return;
        }
        let space = cap.saturating_sub(s.buf.len());
        if chunk.len() <= space {
            s.buf.extend_from_slice(chunk);
        } else {
            s.buf.extend_from_slice(&chunk[..space]);
            s.cap_truncated = true;
        }
    }

    /// Mark `stream` as reached EOF or read error. No-op once frozen.
    pub(crate) fn finish(&self, stream: DrainStream) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.frozen {
            return;
        }
        Self::stream_mut(&mut state, stream).done = true;
    }

    /// Freeze both streams at one point in time and return their snapshots.
    pub(crate) fn freeze(&self) -> FrozenDrain {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(snapshot) = &state.frozen_snapshot {
            return snapshot.clone();
        }
        state.frozen = true;
        let snapshot = FrozenDrain {
            out: freeze_stream(&mut state.out),
            err: freeze_stream(&mut state.err),
        };
        state.frozen_snapshot = Some(snapshot.clone());
        snapshot
    }
}

fn freeze_stream(s: &mut StreamState) -> FrozenStream {
    FrozenStream {
        bytes: Bytes::from(std::mem::take(&mut s.buf)),
        truncated: s.cap_truncated || !s.done,
        done: s.done,
    }
}

/// Drain `reader` into a shared capture, storing at most `cap` bytes but
/// continuing to read until EOF or error.
pub(crate) async fn drain_with_cap_shared<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    cap: usize,
    pair: Arc<DrainPair>,
    stream: DrainStream,
) {
    let mut tmp = [0u8; 8192];
    loop {
        match reader.read(&mut tmp).await {
            Ok(0) => break,
            Ok(n) => pair.append(stream, &tmp[..n], cap),
            Err(e) => {
                tracing::debug!(error = %e, "drain read interrupted");
                break;
            }
        }
    }
    pair.finish(stream);
}

/// How the child exit is watched.
pub(crate) enum ExitWatchMode {
    Auto,
    #[cfg(all(test, unix))]
    ReapOnly,
}

/// Return the negative process-group target for `pgid`, or `None` when it is
/// reserved or out of range (0 is the caller's group, -1 is the broadcast target).
pub(crate) fn signal_target_for_group(pgid: u32) -> Option<i32> {
    if pgid < 2 {
        return None;
    }
    let pgid_i = i32::try_from(pgid).ok()?;
    Some(-pgid_i)
}

/// Send SIGKILL to the process group `pgid` on Unix; no-op elsewhere.
///
/// Only safe to call with a process-group id that the caller owns: an unreaped
/// child pid created with `process_group(0)`.
pub fn kill_process_group(pgid: u32) {
    let Some(target) = signal_target_for_group(pgid) else {
        return;
    };
    #[cfg(unix)]
    {
        // SAFETY: checks exclude 0, -1 (broadcast) and out-of-range targets;
        // ownership comes from the caller (unreaped child pgid from
        // process_group(0)), not from the check; no in-memory preconditions.
        unsafe {
            libc::kill(target, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = target;
    }
}

/// Open a pidfd for `pid` without reaping it.
#[cfg(target_os = "linux")]
pub(crate) fn open_pidfd(pid: u32) -> Option<OwnedFd> {
    // SAFETY: pidfd_open takes integer pid and flags arguments and returns a
    // new owned file descriptor or -1; it has no pointer arguments and no
    // in-memory preconditions.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return None;
    }
    // SAFETY: a non-negative result from pidfd_open is a freshly returned,
    // uniquely owned file descriptor; OwnedFd takes ownership and will close it.
    Some(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Register a pidfd with tokio's IO driver for async readable waiting.
#[cfg(target_os = "linux")]
pub(crate) fn register_pidfd(fd: OwnedFd) -> Option<tokio::io::unix::AsyncFd<OwnedFd>> {
    // SAFETY: `fd` is a valid open descriptor whose ownership moves into the
    // returned `AsyncFd`; that ownership keeps it open and unchanged for the
    // `AsyncFd` lifetime, and `AsRawFd` always returns the same descriptor.
    unsafe { tokio::io::unix::AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }
        .ok()
}

/// Await pidfd readability once (the child has terminated) without reaping.
#[cfg(target_os = "linux")]
pub(crate) async fn await_pidfd_readable(
    fd: &tokio::io::unix::AsyncFd<OwnedFd>,
) -> std::io::Result<()> {
    let mut guard = fd.readable().await?;
    guard.clear_ready();
    Ok(())
}

/// Spawn the child in its own process group (Unix) with given env/cwd/args.
/// `kill_on_drop(true)` is a belt-and-suspenders guard so an accidentally-dropped
/// Child never leaks a process (C-1 defense in depth).
pub fn spawn(
    exe: &std::path::Path,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
    cwd: &std::path::Path,
) -> std::io::Result<tokio::process::Child> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter())
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        // process_group(0) creates a new process group for the child.
        // This is a standard POSIX operation. The resulting Child id is
        // always non-zero after a successful spawn, so kill_tree can safely
        // use -pgid later.
        cmd.process_group(0);
    }
    cmd.spawn()
}

/// Kill the whole process group (Unix). Best-effort on Windows (post-v1: job object).
/// M-5: guard against pid 0/None (would signal the caller's own group if the child
/// already exited and `id()` returned None).
pub fn kill_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    {
        let Some(pid) = child.id() else { return };
        kill_process_group(pid);
    }
    #[cfg(not(unix))]
    {
        let _ = child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_pair_freeze_marks_unfinished_stream_truncated() {
        let pair = DrainPair::new();
        pair.append(DrainStream::Out, b"part", 1024);
        let frozen = pair.freeze();
        assert!(!frozen.out.done);
        assert!(frozen.out.truncated);
        assert_eq!(frozen.out.bytes, Bytes::from_static(b"part"));

        let pair2 = DrainPair::new();
        pair2.finish(DrainStream::Err);
        let frozen2 = pair2.freeze();
        assert!(frozen2.err.done);
        assert!(!frozen2.err.truncated);
        assert_eq!(frozen2.err.bytes, Bytes::new());
    }

    #[test]
    fn drain_pair_freeze_blocks_late_writes_and_is_single_point() {
        let pair = DrainPair::new();
        pair.append(DrainStream::Out, b"a", 1024);
        let first = pair.freeze();
        assert_eq!(first.out.bytes, Bytes::from_static(b"a"));
        pair.append(DrainStream::Out, b"zz", 1024);
        pair.finish(DrainStream::Out);
        let second = pair.freeze();
        assert_eq!(second.out.bytes, Bytes::from_static(b"a"));
        assert!(!second.out.done);
        assert!(second.out.truncated);
    }

    #[test]
    fn drain_pair_eof_preserves_cap_truncation() {
        let pair = DrainPair::new();
        pair.append(DrainStream::Out, b"0123456789", 4);
        pair.finish(DrainStream::Out);
        let frozen = pair.freeze();
        assert_eq!(frozen.out.bytes.len(), 4);
        assert!(frozen.out.truncated);
        assert!(frozen.out.done);
    }

    #[test]
    fn signal_target_for_group_rejects_reserved_and_out_of_range_values() {
        assert_eq!(signal_target_for_group(0), None);
        assert_eq!(signal_target_for_group(1), None);
        assert_eq!(signal_target_for_group(u32::MAX), None);
        assert_eq!(signal_target_for_group(i32::MAX as u32 + 1), None);
        assert_eq!(signal_target_for_group(4242), Some(-4242));
    }
}
