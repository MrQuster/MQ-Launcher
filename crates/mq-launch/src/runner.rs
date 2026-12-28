//! Child JVM process runner with non-blocking asynchronous `stdout`/`stderr` line capture,
//! automatic secret token redaction (`[REDACTED]`), `GameLogLevel` classification, and
//! `EventBus` streaming.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use mq_core::fs_util::strip_windows_verbatim_prefix;
use mq_core::{redact_text, Event, EventBus, GameLogEntry, GameLogLevel, MqError, MqResult};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::command::BuiltLaunchCommand;

static ARGFILE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct ArgfileGuard(Option<std::path::PathBuf>);

impl Drop for ArgfileGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.0 {
            let _ = mq_core::fs_util::remove_file_with_retry(path);
        }
    }
}

/// A Tokio JoinHandle detaches on drop. Keep readers bounded to their launch:
/// otherwise an inherited stdout/stderr handle retains account secrets forever.
struct LogReaderGuard(tokio::task::JoinHandle<()>);
impl Drop for LogReaderGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}
impl LogReaderGuard {
    async fn drain(mut self, label: &str, timeout: Duration) {
        if tokio::time::timeout(timeout, &mut self.0).await.is_err() {
            tracing::debug!("{label} log drain timed out after game exit");
            self.0.abort();
            let _ = (&mut self.0).await;
        }
    }
}

fn resolve_java_major_for_command(program: &Path, args: &[String]) -> Option<u32> {
    let java_path: PathBuf = if crate::command::is_java_launcher_binary(program) {
        program.to_path_buf()
    } else {
        args.iter()
            .map(Path::new)
            .find(|p| crate::command::is_java_launcher_binary(p))?
            .to_path_buf()
    };
    let clean_java = strip_windows_verbatim_prefix(&java_path);
    crate::java::probe_java_binary(&clean_java).map(|rt| rt.major_version)
}

/// Spawns the configured Minecraft JVM (or wrapper) child process, streams `stdout` and `stderr`
/// lines asynchronously without blocking, scrubs any sensitive tokens in `secrets` using
/// [`redact_text`], classifies log severity via [`GameLogLevel::from_line`], and publishes
/// [`Event::GameLog`] entries to `event_bus`.
pub async fn spawn_and_stream_game(
    cmd: &BuiltLaunchCommand,
    instance_id: &str,
    secrets: Vec<String>,
    event_bus: Option<EventBus>,
) -> MqResult<ExitStatus> {
    spawn_and_stream_game_with_pid(cmd, instance_id, secrets, event_bus, None).await
}

/// Spawns the configured Minecraft JVM (or wrapper) child process, optionally notifies `pid_tx`
/// with the child OS PID immediately after spawn, streams `stdout` and `stderr` asynchronously,
/// scrubs sensitive tokens, and publishes [`Event::GameLog`] entries to `event_bus`.
pub async fn spawn_and_stream_game_with_pid(
    cmd: &BuiltLaunchCommand,
    instance_id: &str,
    secrets: Vec<String>,
    event_bus: Option<EventBus>,
    pid_tx: Option<tokio::sync::oneshot::Sender<u32>>,
) -> MqResult<ExitStatus> {
    let clean_program = strip_windows_verbatim_prefix(&cmd.program);
    let clean_working_dir = strip_windows_verbatim_prefix(&cmd.working_dir);

    if !clean_working_dir.as_os_str().is_empty() {
        fs::create_dir_all(&clean_working_dir)?;
    }

    #[cfg(target_os = "windows")]
    let (effective_args, _argfile_guard) = {
        use std::sync::atomic::Ordering;
        let argfile_base = if !clean_working_dir.as_os_str().is_empty() {
            clean_working_dir.clone()
        } else {
            std::env::temp_dir()
        };
        let seq = ARGFILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let argfile_path =
            argfile_base.join(format!(".mq-args-{}-{seq}.argfile", std::process::id()));
        let java_major = resolve_java_major_for_command(&clean_program, &cmd.args);
        let (rewritten, created) = crate::command::rewrite_args_for_windows_limit(
            &clean_program,
            &cmd.args,
            &clean_working_dir,
            java_major,
            &argfile_path,
        )?;
        (rewritten, ArgfileGuard(created))
    };

    #[cfg(not(target_os = "windows"))]
    let (effective_args, _argfile_guard) = {
        let total_chars: usize = clean_program.to_string_lossy().len()
            + cmd.args.iter().map(|a| a.len() + 1).sum::<usize>();
        if total_chars > 100_000 {
            use std::sync::atomic::Ordering;
            let argfile_base = if !clean_working_dir.as_os_str().is_empty() {
                clean_working_dir.clone()
            } else {
                std::env::temp_dir()
            };
            let seq = ARGFILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let argfile_path =
                argfile_base.join(format!(".mq-args-{}-{seq}.argfile", std::process::id()));
            let java_major = resolve_java_major_for_command(&clean_program, &cmd.args);
            let (rewritten, created) = crate::command::rewrite_args_for_windows_limit(
                &clean_program,
                &cmd.args,
                &clean_working_dir,
                java_major.or(Some(21)),
                &argfile_path,
            )?;
            (rewritten, ArgfileGuard(created))
        } else {
            (cmd.args.clone(), ArgfileGuard(None))
        }
    };

    let mut command = Command::new(&clean_program);
    command
        .args(&effective_args)
        .envs(&cmd.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for env_var in ["_JAVA_OPTIONS", "JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS"] {
        if !cmd.env.contains_key(env_var) {
            command.env_remove(env_var);
        }
    }

    if !clean_working_dir.as_os_str().is_empty() {
        command.current_dir(&clean_working_dir);
    }

    #[cfg(target_os = "windows")]
    {
        // 0x08000000 = CREATE_NO_WINDOW: prevent console window popup for Minecraft java.exe
        command.creation_flags(0x0800_0000);
    }

    let mut child = command.spawn().map_err(|err| {
        MqError::Process(format!(
            "failed to spawn game process '{}': {err}",
            clean_program.display()
        ))
    })?;

    // Capture a durable process identity before the PID is published to UI
    // stop/cancel paths. Holding only an integer could target a recycled PID.
    #[cfg(target_os = "linux")]
    let owned_game = child
        .id()
        .and_then(|pid| match LinuxGameRegistration::register(pid) {
            Ok(registration) => Some(registration),
            Err(error) => {
                tracing::warn!("cannot register game PID {pid} for safe termination: {error}");
                None
            }
        });
    if let (Some(tx), Some(pid)) = (pid_tx, child.id()) {
        let _ = tx.send(pid);
    }

    let shared_secrets = Arc::new(secrets);
    let instance_slug = instance_id.to_owned();

    let stdout_task = child.stdout.take().map(|stdout| {
        let reader = BufReader::new(stdout);
        let inst = instance_slug.clone();
        let sec = Arc::clone(&shared_secrets);
        let bus = event_bus.clone();
        LogReaderGuard(tokio::spawn(async move {
            stream_log_lines(reader, inst, sec, bus).await;
        }))
    });

    let stderr_task = child.stderr.take().map(|stderr| {
        let reader = BufReader::new(stderr);
        let inst = instance_slug;
        let sec = Arc::clone(&shared_secrets);
        let bus = event_bus;
        LogReaderGuard(tokio::spawn(async move {
            stream_log_lines(reader, inst, sec, bus).await;
        }))
    });

    let status = child.wait().await.map_err(|err| {
        MqError::Process(format!(
            "error waiting for game process '{}': {err}",
            clean_program.display()
        ))
    })?;

    // Once wait has reaped the game, no new stop request may select this PID.
    #[cfg(target_os = "linux")]
    drop(owned_game);

    // Bound log drain after child exit so inherited pipe handles on Windows cannot hang indefinitely.
    // Drain in parallel and explicitly abort on timeout; a dropped JoinHandle detaches.
    let stdout_drain = async {
        if let Some(handle) = stdout_task {
            handle.drain("stdout", Duration::from_secs(2)).await;
        }
    };
    let stderr_drain = async {
        if let Some(handle) = stderr_task {
            handle.drain("stderr", Duration::from_secs(2)).await;
        }
    };
    tokio::join!(stdout_drain, stderr_drain);

    Ok(status)
}

const MAX_LOG_LINE_BYTES: usize = 64 * 1024;

/// Read one newline-delimited record using bounded memory. Discard oversized
/// records completely, rather than outputting an unredacted partial secret.
async fn read_capped_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> std::io::Result<Option<bool>> {
    buf.clear();
    let mut oversized = false;
    let mut saw_input = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(saw_input.then_some(oversized));
        }
        saw_input = true;
        let newline = available.iter().position(|b| *b == b'\n');
        let consumed = newline.map_or(available.len(), |index| index + 1);
        if !oversized {
            if buf.len().saturating_add(consumed) > MAX_LOG_LINE_BYTES {
                buf.clear();
                oversized = true;
            } else {
                buf.extend_from_slice(&available[..consumed]);
            }
        }
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(Some(oversized));
        }
    }
}

async fn stream_log_lines<R>(
    mut reader: R,
    instance_id: String,
    secrets: Arc<Vec<String>>,
    event_bus: Option<EventBus>,
) where
    R: AsyncBufRead + Unpin,
{
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let mut buf = Vec::with_capacity(256);

    // Lossy decoding preserves logs with invalid UTF-8 (e.g. Windows CP1251).
    while let Ok(Some(oversized)) = read_capped_line(&mut reader, &mut buf).await {
        let redacted = if oversized {
            "[Oversized JVM log line omitted]".to_owned()
        } else {
            while matches!(buf.last(), Some(b'\n' | b'\r')) {
                buf.pop();
            }
            redact_text(&String::from_utf8_lossy(&buf), &secret_refs)
        };
        let level = GameLogLevel::from_line(&redacted);
        let mut entry = GameLogEntry::from_raw_line(instance_id.clone(), redacted);
        entry.level = level;
        if let Some(ref bus) = event_bus {
            bus.publish(Event::GameLog(entry));
        }
    }
}

/// Extracts a process exit code, preserving Unix signal termination as `128 + signal`.
pub fn exit_status_code(status: &ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    -1
}

/// Reject zero, init, out-of-range/signed-overflow IDs, and our own launcher PID.
/// Unix signals must never target a process group or the launcher itself.
fn validate_game_pid(pid: u32) -> std::io::Result<()> {
    if pid <= 1 || pid > i32::MAX as u32 || pid == std::process::id() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid game process ID",
        ));
    }
    Ok(())
}

/// Request termination of a game process and its currently discovered descendants.
/// Already exited processes are benign. A failed signal or incomplete tree scan
/// is reported to the caller rather than pretending the game stopped.
pub fn kill_process_tree(pid: u32) -> std::io::Result<()> {
    validate_game_pid(pid)?;
    #[cfg(target_os = "windows")]
    {
        terminate_windows_tree(pid)
    }
    #[cfg(target_os = "linux")]
    {
        terminate_registered_linux_tree(pid)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use rustix::process::{kill_process, Pid, Signal};
        // Other Unix systems do not expose Linux pidfds or /proc. Do not
        // report a complete descendant shutdown when only the root is known.
        let target = Pid::from_raw(pid as i32).expect("validated positive PID");
        unix_termination_result(kill_process(target, Signal::KILL))?;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "root game termination requested, descendant termination not confirmed",
        ))
    }
}

#[cfg(unix)]
fn unix_termination_result(result: rustix::io::Result<()>) -> std::io::Result<()> {
    match result {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(std::io::Error::from_raw_os_error(error.raw_os_error())),
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LinuxProcIdentity {
    pid: u32,
    parent: u32,
    start_time: u64,
}

#[cfg(target_os = "linux")]
fn linux_proc_identity(pid: u32) -> std::io::Result<LinuxProcIdentity> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid process stat");
    let end_comm = stat.rfind(')').ok_or_else(invalid)?;
    // stat fields 3 (state), 4 (ppid), and 22 (starttime).
    let mut fields = stat[end_comm + 1..].split_whitespace();
    fields.next().ok_or_else(invalid)?;
    let parent = fields
        .next()
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    let start_time = fields
        .nth(17)
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    Ok(LinuxProcIdentity {
        pid,
        parent,
        start_time,
    })
}

#[cfg(target_os = "linux")]
fn current_linux_identity(identity: LinuxProcIdentity) -> std::io::Result<bool> {
    match linux_proc_identity(identity.pid) {
        Ok(actual) => Ok(actual == identity),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
struct LinuxGameIdentity {
    proc: LinuxProcIdentity,
    fd: rustix::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
type LinuxGameRegistry = std::sync::Mutex<std::collections::HashMap<u32, Arc<LinuxGameIdentity>>>;
#[cfg(target_os = "linux")]
static LINUX_GAMES: std::sync::LazyLock<LinuxGameRegistry> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(target_os = "linux")]
struct LinuxGameRegistration(Arc<LinuxGameIdentity>);

#[cfg(target_os = "linux")]
impl LinuxGameRegistration {
    fn register(pid: u32) -> std::io::Result<Self> {
        use rustix::process::{pidfd_open, Pid, PidfdFlags};
        validate_game_pid(pid)?;
        let proc = linux_proc_identity(pid)?;
        if proc.parent != std::process::id() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "game PID is not an owned child of this launcher",
            ));
        }
        let fd = pidfd_open(
            Pid::from_raw(pid as i32).expect("validated PID"),
            PidfdFlags::empty(),
        )
        .map_err(|e| std::io::Error::from_raw_os_error(e.raw_os_error()))?;
        if !current_linux_identity(proc)? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "game exited during process registration",
            ));
        }
        let identity = Arc::new(LinuxGameIdentity { proc, fd });
        LINUX_GAMES
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(pid, Arc::clone(&identity));
        Ok(Self(identity))
    }
}

#[cfg(target_os = "linux")]
impl Drop for LinuxGameRegistration {
    fn drop(&mut self) {
        let mut games = LINUX_GAMES.lock().unwrap_or_else(|err| err.into_inner());
        // Don't remove a newer registration if a PID was recycled.
        if games
            .get(&self.0.proc.pid)
            .is_some_and(|current| Arc::ptr_eq(current, &self.0))
        {
            games.remove(&self.0.proc.pid);
        }
    }
}

#[cfg(target_os = "linux")]
fn terminate_registered_linux_tree(pid: u32) -> std::io::Result<()> {
    use rustix::io::Errno;
    use rustix::process::{
        pidfd_open, pidfd_send_signal, test_kill_process, Pid, PidfdFlags, Signal,
    };
    let game = LINUX_GAMES
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get(&pid)
        .cloned();
    let Some(game) = game else {
        // No current owned-game registration means no signal is ever sent.
        // Probe existence only, so a stale PID for an already exited game is benign.
        return match test_kill_process(Pid::from_raw(pid as i32).expect("validated PID")) {
            Err(Errno::SRCH) => Ok(()),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "PID is not a registered running game of this launcher",
            )),
        };
    };
    if !current_linux_identity(game.proc)? {
        return Ok(());
    }

    let (descendants, mut first_error) = match collect_descendant_pids(pid) {
        Ok(descendants) => (descendants, None),
        Err(error) => (
            Vec::new(),
            Some(std::io::Error::new(
                error.kind(),
                format!("could not enumerate game descendants: {error}"),
            )),
        ),
    };
    // The numeric root might have been recycled during the /proc snapshot.
    // Do not signal any discovered descendants unless the original root remains.
    if !current_linux_identity(game.proc)? {
        return Ok(());
    }
    if descendants
        .iter()
        .any(|child| validate_game_pid(child.pid).is_err())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid or launcher-owned process in game process tree",
        ));
    }

    for child in descendants {
        // Open a durable handle and re-check snapshot parent and start time before
        // signalling. A recycled or reparented PID is never targeted blindly.
        let result = (|| -> std::io::Result<()> {
            let fd = match pidfd_open(
                Pid::from_raw(child.pid as i32).expect("validated PID"),
                PidfdFlags::empty(),
            ) {
                Ok(fd) => fd,
                Err(Errno::SRCH) => return Ok(()),
                Err(error) => return Err(std::io::Error::from_raw_os_error(error.raw_os_error())),
            };
            match linux_proc_identity(child.pid) {
                Ok(current) if current == child => {
                    unix_termination_result(pidfd_send_signal(&fd, Signal::KILL))
                }
                Ok(current) if current.start_time != child.start_time => Ok(()), // old child already exited
                Ok(_) => Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "game descendant changed parent; not signalled",
                )),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            }
        })();
        if let Err(error) = result {
            if first_error.is_none() {
                first_error = Some(std::io::Error::new(
                    error.kind(),
                    format!("failed to terminate game PID {}: {error}", child.pid),
                ));
            }
        }
    }
    // Root is always targeted through its original pidfd, never by number.
    if let Err(error) = unix_termination_result(pidfd_send_signal(&game.fd, Signal::KILL)) {
        if first_error.is_none() {
            first_error = Some(std::io::Error::new(
                error.kind(),
                format!("failed to terminate game PID {pid}: {error}"),
            ));
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(target_os = "windows")]
fn terminate_windows_tree(pid: u32) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    type Handle = *mut std::ffi::c_void;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    const ERROR_INVALID_PARAMETER: i32 = 87;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn TerminateProcess(process: Handle, exit_code: u32) -> i32;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn CloseHandle(object: Handle) -> i32;
    }

    // Keep a handle open for the entire operation, so the Windows process ID
    // cannot be recycled while taskkill/fallback is targeting the game.
    // SAFETY: OpenProcess receives a validated PID and defined Win32 flags.
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        let error = std::io::Error::last_os_error();
        // A positive, previously validated PID that no longer names a process.
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
            Ok(())
        } else {
            Err(error)
        };
    }
    struct ProcessHandle(Handle);
    impl Drop for ProcessHandle {
        fn drop(&mut self) {
            // SAFETY: This guard owns the non-null process handle exactly once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    let handle = ProcessHandle(handle);
    let exited = || -> std::io::Result<bool> {
        // SAFETY: The guard retains a valid SYNCHRONIZE process handle.
        match unsafe { WaitForSingleObject(handle.0, 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(std::io::Error::last_os_error()),
        }
    };
    if exited()? {
        return Ok(());
    }

    let taskkill_error = match std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
    {
        Ok(status) if status.success() => return Ok(()),
        Ok(status) => std::io::Error::other(format!("taskkill failed: {status}")),
        Err(error) => error,
    };
    // If taskkill attempted and failed, we cannot claim that descendants were
    // terminated. A concurrent root exit may still be reported as partial.
    if exited()? {
        return Err(std::io::Error::other(format!(
            "{taskkill_error}; root game has exited, descendant termination not confirmed"
        )));
    }
    // SAFETY: The guard owns a valid PROCESS_TERMINATE handle.
    if unsafe { TerminateProcess(handle.0, 1) } != 0 {
        return Err(std::io::Error::other(format!(
            "{taskkill_error}; root game termination requested, descendant termination not confirmed"
        )));
    }
    let error = std::io::Error::last_os_error();
    if exited()? {
        Err(std::io::Error::other(format!(
            "{taskkill_error}; root game has exited, descendant termination not confirmed"
        )))
    } else {
        Err(std::io::Error::new(
            error.kind(),
            format!("{taskkill_error}; direct game termination failed: {error}"),
        ))
    }
}

#[cfg(target_os = "linux")]
fn collect_descendant_pids(root_pid: u32) -> std::io::Result<Vec<LinuxProcIdentity>> {
    let mut children_map: std::collections::HashMap<u32, Vec<LinuxProcIdentity>> =
        std::collections::HashMap::new();
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else {
            continue;
        };
        let Ok(child_pid) = pid_str.parse::<u32>() else {
            continue;
        };
        // Unrelated processes may disappear or be hidden by /proc permissions.
        if let Ok(child) = linux_proc_identity(child_pid) {
            children_map.entry(child.parent).or_default().push(child);
        }
    }
    let mut result = Vec::new();
    let mut visited = std::collections::HashSet::from([root_pid]);
    let mut stack = vec![root_pid];
    while let Some(curr) = stack.pop() {
        if let Some(kids) = children_map.get(&curr) {
            for &kid in kids {
                if visited.insert(kid.pid) {
                    result.push(kid);
                    stack.push(kid.pid);
                }
            }
        }
    }
    // Signal deepest descendants first; root is signalled separately.
    result.reverse();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_invalid_process_ids_before_any_signal() {
        for pid in [0, 1, std::process::id(), i32::MAX as u32 + 1, u32::MAX] {
            assert_eq!(
                kill_process_tree(pid).unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_unregistered_live_pid_without_signalling_it() {
        let mut unrelated = std::process::Command::new("sleep")
            .arg("10")
            .spawn()
            .unwrap();
        let result = kill_process_tree(unrelated.id());
        let remained_running = unrelated.try_wait().unwrap().is_none();
        // This test owns the subprocess and cleans it up through its Child handle.
        let _ = unrelated.kill();
        let _ = unrelated.wait();
        assert!(remained_running);
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn unix_signal_result_only_treats_no_such_process_as_benign() {
        use rustix::io::Errno;
        assert!(unix_termination_result(Ok(())).is_ok());
        assert!(unix_termination_result(Err(Errno::SRCH)).is_ok());
        let denied = unix_termination_result(Err(Errno::PERM)).unwrap_err();
        assert_eq!(denied.raw_os_error(), Some(Errno::PERM.raw_os_error()));
        assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[tokio::test]
    async fn stream_log_lines_handles_windows_crlf_and_non_utf8_cp1251_without_stopping() {
        let bus = EventBus::with_capacity(16);
        // Line 1: valid UTF-8 with CRLF
        // Line 2: raw CP1251 bytes ("Ошибка" in CP1251) + secret token with CRLF
        // Line 3: valid UTF-8 line after invalid UTF-8 without trailing newline
        let mut payload = Vec::new();
        payload.extend_from_slice(b"[INFO] First line\r\n");
        payload.extend_from_slice(&[0xCE, 0xF8, 0xE8, 0xE1, 0xEA, 0xE0]);
        payload.extend_from_slice(b" token=secret_win_tok\r\n");
        payload.extend_from_slice(b"[WARN] Third line survives");

        let reader = BufReader::new(std::io::Cursor::new(payload));
        stream_log_lines(
            reader,
            "win-inst".to_owned(),
            Arc::new(vec!["secret_win_tok".to_owned()]),
            Some(bus.clone()),
        )
        .await;

        let events = bus.drain_all();
        assert_eq!(
            events.len(),
            3,
            "stream_log_lines must not stop on non-UTF-8 Windows console bytes"
        );
        let lines: Vec<String> = events
            .into_iter()
            .filter_map(|e| match e {
                Event::GameLog(entry) => Some(entry.line),
                _ => None,
            })
            .collect();
        assert_eq!(lines[0], "[INFO] First line");
        assert!(!lines[1].contains("secret_win_tok"));
        assert!(lines[1].contains("[REDACTED]"));
        assert!(!lines[1].ends_with('\r'));
        assert_eq!(lines[2], "[WARN] Third line survives");
    }

    #[tokio::test]
    async fn oversized_line_is_discarded_and_next_line_redacted() {
        let bus = EventBus::with_capacity(16);
        let mut payload = vec![b'x'; MAX_LOG_LINE_BYTES - 5];
        payload.extend_from_slice(b"private_test_secret");
        payload.extend_from_slice(&vec![b'x'; MAX_LOG_LINE_BYTES * 4]);
        payload.extend_from_slice(b"\n[INFO] following private_test_secret\n");
        stream_log_lines(
            BufReader::with_capacity(37, std::io::Cursor::new(payload)),
            "test".into(),
            Arc::new(vec!["private_test_secret".into()]),
            Some(bus.clone()),
        )
        .await;
        let lines: Vec<String> = bus
            .drain_all()
            .into_iter()
            .filter_map(|e| match e {
                Event::GameLog(entry) => Some(entry.line),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            vec![
                "[Oversized JVM log line omitted]",
                "[INFO] following [REDACTED]"
            ]
        );
    }

    #[tokio::test]
    async fn log_drain_timeout_aborts_detached_reader() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        struct NotifyOnDrop(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for NotifyOnDrop {
            fn drop(&mut self) {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(());
                }
            }
        }
        let guard = LogReaderGuard(tokio::spawn(async move {
            let _notify = NotifyOnDrop(Some(dropped_tx));
            let _ = started_tx.send(());
            std::future::pending::<()>().await;
        }));
        started_rx.await.unwrap();
        guard.drain("test", Duration::from_millis(10)).await;
        assert!(tokio::time::timeout(Duration::from_secs(1), dropped_rx)
            .await
            .unwrap()
            .is_ok());
    }

    #[test]
    fn resolve_java_major_for_wrapped_java8_prevents_argfile() {
        let tmp = tempfile::tempdir().unwrap();
        let java_home = tmp.path().join("jre8");
        let bin_dir = java_home.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let java_bin = bin_dir.join(if cfg!(windows) { "java.exe" } else { "java" });
        fs::write(&java_bin, b"dummy").unwrap();
        fs::write(java_home.join("release"), "JAVA_VERSION=\"1.8.0_412\"\n").unwrap();

        let wrapper = Path::new("gamemoderun");
        let huge_cp = (0..450)
            .map(|i| format!("/opt/mq/libraries/org/example/modlib-{i:03}/1.0/modlib-{i:03}.jar"))
            .collect::<Vec<_>>()
            .join(":");
        let args = vec![
            java_bin.to_string_lossy().into_owned(),
            "-cp".to_owned(),
            huge_cp,
            "net.minecraft.launchwrapper.Launch".to_owned(),
        ];

        let major = resolve_java_major_for_command(wrapper, &args);
        assert_eq!(major, Some(8));

        let argfile_path = tmp.path().join(".mq-args-wrapped-java8.argfile");
        let (rewritten, created) = crate::command::rewrite_args_for_windows_limit(
            wrapper,
            &args,
            tmp.path(),
            major,
            &argfile_path,
        )
        .unwrap();
        assert!(created.is_none());
        assert!(!argfile_path.exists());
        assert!(!rewritten.iter().any(|a| a.starts_with('@')));
    }
}
