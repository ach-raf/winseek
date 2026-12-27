//! Process lifecycle for helper children (llama-server, ffmpeg, probes, git):
//! - one process-wide kill-on-close job object (the app exiting or crashing closes the handle
//!   and the OS kills every assigned child), and
//! - per-command kill-on-close jobs so a timed probe can terminate its whole process tree.
//! Also timed command output for probes (a wedged helper cannot stall a worker forever).

use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Spawn `cmd` and put the child in the shared kill-on-close job (best effort: a restrictive
/// parent job can refuse assignment; Drop / explicit kill still covers the direct child).
pub fn spawn_assigned(cmd: &mut Command) -> std::io::Result<Child> {
    let child = cmd.spawn()?;
    let _ = assign(&child);
    Ok(child)
}

/// A private kill-on-close job for one command. Handles are closed on drop, which kills any
/// process still in the job (so `cmd.exe` grandchildren holding pipes die with the timeout).
pub struct KillJob {
    #[cfg(windows)]
    handle: usize,
}

impl KillJob {
    pub fn create() -> Self {
        #[cfg(windows)]
        {
            KillJob {
                handle: imp::new_job().unwrap_or(0),
            }
        }
        #[cfg(not(windows))]
        {
            KillJob {}
        }
    }

    /// Put `child` in this job. `false` when the job could not be created or assigned.
    pub fn assign(&self, child: &Child) -> bool {
        #[cfg(windows)]
        {
            if self.handle == 0 {
                return false;
            }
            imp::assign_handle(self.handle, child)
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            false
        }
    }

    /// Kill every process in this job now.
    pub fn terminate(&self) {
        #[cfg(windows)]
        {
            if self.handle != 0 {
                imp::terminate_handle(self.handle);
            }
        }
    }
}

impl Drop for KillJob {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if self.handle != 0 {
                // Closing a kill-on-close job handle terminates the job's processes.
                imp::close_handle(self.handle);
            }
        }
    }
}

/// Run `cmd` to completion (stdout + stderr captured), killing its whole process tree and
/// failing after `timeout`. Stdin is NUL. The child lives in a kill-on-close job.
pub fn output_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<Output, String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
    let job = KillJob::create();
    let _ = job.assign(&child);
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let out_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = std::io::Read::read_to_end(&mut out, &mut b);
        b
    });
    let err_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = std::io::Read::read_to_end(&mut err, &mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() >= timeout => {
                job.terminate();
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(format!("timed out after {timeout:?}"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                job.terminate();
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(format!("wait: {e}"));
            }
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Kill every child assigned to the shared job (RunEvent::Exit fallback; process exit does the
/// same when the handle closes).
pub fn terminate_all() {
    imp::terminate_all();
}

/// Put `child` in the shared job. `false` when the job could not be created / assigned.
pub fn assign(child: &Child) -> bool {
    imp::assign(child)
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimit {
        per_process_user_time: i64,
        per_job_user_time: i64,
        limit_flags: u32,
        min_ws: usize,
        max_ws: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct IoCounters([u64; 6]);
    #[repr(C)]
    #[derive(Default)]
    struct ExtLimit {
        basic: BasicLimit,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process: usize,
        peak_job: usize,
    }

    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *mut c_void,
            len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
    }

    #[cfg(windows)]
    #[link(name = "kernel32")]
    extern "system" {
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    /// A fresh kill-on-close job object; `0` when creation or configuration failed.
    pub fn new_job() -> Option<usize> {
        // SAFETY: plain Win32 calls with valid arguments.
        unsafe {
            let h = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info = ExtLimit::default();
            info.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                h,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut info as *mut _ as *mut c_void,
                std::mem::size_of::<ExtLimit>() as u32,
            );
            if ok == 0 {
                return None;
            }
            Some(h as usize)
        }
    }

    /// One process-wide job; its handle is never closed, so when the app exits
    /// (or crashes) the OS closes it and kills every assigned child.
    fn global_job() -> Option<usize> {
        static JOB: OnceLock<Option<usize>> = OnceLock::new();
        *JOB.get_or_init(new_job)
    }

    pub fn assign_handle(job: usize, child: &Child) -> bool {
        // SAFETY: valid job handle and child handle owned by `Child`.
        unsafe { AssignProcessToJobObject(job as *mut c_void, child.as_raw_handle()) != 0 }
    }

    pub fn terminate_handle(job: usize) {
        // SAFETY: valid job handle.
        unsafe {
            TerminateJobObject(job as *mut c_void, 0);
        }
    }

    pub fn close_handle(job: usize) {
        // SAFETY: handle was created by new_job and is not closed elsewhere.
        unsafe {
            CloseHandle(job as *mut c_void);
        }
    }

    pub fn assign(child: &Child) -> bool {
        let Some(j) = global_job() else { return false };
        assign_handle(j, child)
    }

    pub fn terminate_all() {
        let Some(j) = global_job() else { return };
        terminate_handle(j);
    }
}

#[cfg(not(windows))]
mod imp {
    use std::process::Child;

    pub fn assign(_: &Child) -> bool {
        false
    }

    pub fn terminate_all() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn cmd(script: &str) -> Command {
        let mut c = Command::new("cmd");
        c.args(["/C", script]);
        c.creation_flags(0x0800_0000);
        c
    }
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;

    #[cfg(windows)]
    #[test]
    fn output_with_timeout_captures_a_normal_command() {
        let out = output_with_timeout(&mut cmd("echo hello-job"), Duration::from_secs(10))
            .expect("echo runs");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello-job");
    }

    #[cfg(windows)]
    #[test]
    fn output_with_timeout_kills_a_hung_command() {
        let start = Instant::now();
        let err = output_with_timeout(
            &mut cmd("ping -n 30 127.0.0.1 > NUL"),
            Duration::from_millis(250),
        )
        .expect_err("must time out");
        assert!(err.contains("timed out"), "{err}");
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "took {:?}",
            start.elapsed()
        );
    }
}
