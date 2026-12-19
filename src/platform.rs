use std::{
    io,
    process::{Child, Command, ExitCode, ExitStatus},
};

pub fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

pub fn to_process_exit_code(code: i32) -> ExitCode {
    if code == 0 {
        return ExitCode::SUCCESS;
    }
    let byte = (code & 0xff) as u8;
    ExitCode::from(if byte == 0 { 1 } else { byte })
}

#[cfg(unix)]
pub fn isolate(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(unix)]
pub fn stop(child: &mut Child, force: bool) -> io::Result<()> {
    use nix::{
        sys::signal::{Signal, kill, killpg},
        unistd::Pid,
    };
    let pid = Pid::from_raw(child.id() as i32);
    if force {
        killpg(pid, Signal::SIGKILL)
    } else {
        kill(pid, Signal::SIGINT)
    }
    .map_err(Into::into)
}

#[cfg(windows)]
pub fn isolate(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x200); // CREATE_NEW_PROCESS_GROUP
}

#[cfg(windows)]
pub fn stop(child: &mut Child, force: bool) -> io::Result<()> {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
    if !force && unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) } != 0 {
        return Ok(());
    }
    child.kill()
}

/// Keeps a child process's whole tree under control on Windows.
///
/// `Child::kill` terminates only the direct process, so on Windows the child
/// is placed in a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`:
/// closing the job (on drop, on kill/cancel, or when Bexe itself exits)
/// terminates every descendant as well. On Unix the process group set by
/// `isolate` already covers descendants via `killpg`, so this is a no-op.
/// A failed assignment leaves the guard empty and the caller falls back to
/// terminating the direct process only.
pub struct ProcessTreeGuard {
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
}

impl ProcessTreeGuard {
    pub fn new_for(child: &Child) -> Self {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            };
            let empty = Self {
                job: std::ptr::null_mut(),
            };
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null_mut()) };
            if job.is_null() {
                return empty;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let configured = unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if configured == 0
                || unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) } == 0
            {
                unsafe { CloseHandle(job) };
                return empty;
            }
            Self { job }
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Self {}
        }
    }
}

impl ProcessTreeGuard {
    /// Terminates the whole process tree now, explicitly. This must be
    /// called after the main process has been reaped and *before* joining
    /// the stdout/stderr reader threads: a descendant that inherited the
    /// pipes keeps them open, so the readers would wait for EOF forever and
    /// the job would never be closed to kill that descendant. Idempotent;
    /// `Drop` delegates to it as a safety net.
    pub fn close(&mut self) {
        #[cfg(windows)]
        {
            if !self.job.is_null() {
                unsafe { windows_sys::Win32::Foundation::CloseHandle(self.job) };
                self.job = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessTreeGuard {
    fn drop(&mut self) {
        self.close();
    }
}

pub struct Shutdown {
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(unix)]
    ids: Vec<signal_hook::SigId>,
}

impl Shutdown {
    pub fn new() -> io::Result<Self> {
        let mut this = Self {
            flag: Default::default(),
            #[cfg(unix)]
            ids: vec![],
        };
        #[cfg(unix)]
        for signal in [
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGHUP,
        ] {
            this.ids
                .push(signal_hook::flag::register(signal, this.flag.clone())?);
        }
        Ok(this)
    }
    pub fn requested(&self) -> bool {
        self.flag.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(unix)]
impl Drop for Shutdown {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}
