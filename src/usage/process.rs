//! Running a console program invisibly with a hard timeout.
//!
//! * `CREATE_NO_WINDOW`: no console window ever appears (we are a GUI app).
//! * stdout/stderr are drained on helper threads (capped), so the child can
//!   never block on a full pipe.
//! * The child is placed in a Job Object with `KILL_ON_JOB_CLOSE`, so a
//!   timeout (or our own exit) also kills grandchildren – important for the
//!   npm `claude.cmd` shim, where `cmd.exe` starts `node.exe`.

use std::ffi::c_void;
use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What to run.
pub struct ProcessSpec<'a> {
    pub program: &'a Path,
    pub args: &'a [&'a str],
    /// Written to stdin, after which stdin is closed.
    pub stdin: &'a [u8],
    pub cwd: Option<&'a Path>,
    pub env: &'a [(&'a str, &'a str)],
    /// Variables removed from the inherited environment (applied before `env`).
    pub env_remove: &'a [&'a str],
    pub timeout: Duration,
    /// Maximum number of stdout bytes kept (the rest is drained and dropped).
    pub max_stdout: usize,
}

/// Result of a finished (or killed) process.
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub elapsed: Duration,
}

struct Job(HANDLE);

impl Job {
    fn kill_on_close() -> Option<Job> {
        // SAFETY: plain Win32 calls with valid pointers to local data.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                CloseHandle(handle);
                return None;
            }
            Some(Job(handle))
        }
    }

    fn assign(&self, process: HANDLE) -> bool {
        // SAFETY: both handles are valid for the duration of the call.
        unsafe { AssignProcessToJobObject(self.0, process) != 0 }
    }

    fn terminate(&self) {
        // SAFETY: valid job handle.
        unsafe {
            TerminateJobObject(self.0, 1);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: we own the handle. Closing it kills remaining processes.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn spawn_reader<R: Read + Send + 'static>(mut reader: R, cap: usize) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("pipe-reader".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut kept = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        if kept.len() < cap {
                            let take = n.min(cap - kept.len());
                            kept.extend_from_slice(&chunk[..take]);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = tx.send(kept);
        });
    rx
}

/// Runs the process and waits at most `spec.timeout`.
pub fn run_hidden(spec: &ProcessSpec<'_>) -> std::io::Result<ProcessOutput> {
    let started = Instant::now();
    let mut cmd = Command::new(spec.program);
    cmd.args(spec.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(cwd) = spec.cwd {
        cmd.current_dir(cwd);
    }
    for k in spec.env_remove {
        cmd.env_remove(k);
    }
    for (k, v) in spec.env {
        cmd.env(k, v);
    }

    let mut child = cmd.spawn()?;
    let process_handle = child.as_raw_handle() as HANDLE;
    let job = Job::kill_on_close();
    if let Some(job) = &job {
        job.assign(process_handle);
    }

    let stdout_rx = child.stdout.take().map(|s| spawn_reader(s, spec.max_stdout));
    let stderr_rx = child.stderr.take().map(|s| spawn_reader(s, 64 * 1024));

    if let Some(mut stdin) = child.stdin.take() {
        // A child that exits immediately (e.g. unknown option) closes the
        // pipe; the write error is irrelevant then.
        let _ = stdin.write_all(spec.stdin);
        let _ = stdin.flush();
        // Dropping `stdin` closes it: the CLI sees EOF.
    }

    let timeout_ms = spec.timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // SAFETY: the process handle stays valid while `child` is alive.
    let wait = unsafe { WaitForSingleObject(process_handle, timeout_ms) };
    let mut timed_out = false;
    if wait != WAIT_OBJECT_0 {
        timed_out = wait == WAIT_TIMEOUT;
        if let Some(job) = &job {
            job.terminate();
        }
        let _ = child.kill();
    }
    let exit_code = child.wait().ok().and_then(|s| s.code());
    // Kills anything the child left behind (and releases pipe handles they
    // may have inherited), so the readers below see EOF.
    drop(job);

    let grace = Duration::from_secs(2);
    let stdout = stdout_rx
        .and_then(|rx| rx.recv_timeout(grace).ok())
        .unwrap_or_default();
    let stderr = stderr_rx
        .and_then(|rx| rx.recv_timeout(grace).ok())
        .unwrap_or_default();

    Ok(ProcessOutput {
        exit_code,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        timed_out,
        elapsed: started.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd_exe() -> std::path::PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        Path::new(&root).join("System32").join("cmd.exe")
    }

    #[test]
    fn captures_output_and_exit_code() {
        let exe = cmd_exe();
        let out = run_hidden(&ProcessSpec {
            program: &exe,
            args: &["/C", "echo hello&& echo oops 1>&2&& exit 3"],
            stdin: b"",
            cwd: None,
            env: &[],
            env_remove: &[],
            timeout: Duration::from_secs(20),
            max_stdout: 1024,
        })
        .unwrap();
        assert!(!out.timed_out);
        assert_eq!(out.exit_code, Some(3));
        assert!(out.stdout.contains("hello"));
        assert!(out.stderr.contains("oops"));
    }

    #[test]
    fn kills_on_timeout() {
        let exe = cmd_exe();
        // `ping -n 30` runs for ~29 s, far longer than the timeout.
        let out = run_hidden(&ProcessSpec {
            program: &exe,
            args: &["/C", "ping -n 30 127.0.0.1 >NUL"],
            stdin: b"",
            cwd: None,
            env: &[],
            env_remove: &[],
            timeout: Duration::from_millis(500),
            max_stdout: 1024,
        })
        .unwrap();
        assert!(out.timed_out);
        assert!(out.elapsed < Duration::from_secs(10));
    }

    #[test]
    fn removes_inherited_variables() {
        // COMPUTERNAME is always set on Windows; cmd prints `[%COMPUTERNAME%]`
        // verbatim when the variable is undefined.
        assert!(std::env::var_os("COMPUTERNAME").is_some());
        let exe = cmd_exe();
        let out = run_hidden(&ProcessSpec {
            program: &exe,
            args: &["/C", "echo [%COMPUTERNAME%]"],
            stdin: b"",
            cwd: None,
            env: &[],
            env_remove: &["COMPUTERNAME"],
            timeout: Duration::from_secs(20),
            max_stdout: 1024,
        })
        .unwrap();
        assert_eq!(out.stdout.trim(), "[%COMPUTERNAME%]");
    }

    #[test]
    fn missing_program_is_io_error() {
        let err = run_hidden(&ProcessSpec {
            program: Path::new(r"Z:\no\such\program.exe"),
            args: &[],
            stdin: b"",
            cwd: None,
            env: &[],
            env_remove: &[],
            timeout: Duration::from_secs(1),
            max_stdout: 16,
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }
}
