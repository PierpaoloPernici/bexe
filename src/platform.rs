use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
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

/// Keeps a child process's whole tree under control.
///
/// `Child::kill` terminates only the direct process. On Windows the child is
/// placed in a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: closing
/// the job (on drop, on kill/cancel, or when Bexe itself exits) terminates
/// every descendant as well. On Unix the guard records the process group ID
/// created by `isolate` and sends `SIGKILL` to the group via `killpg` when
/// closed or dropped, so surviving descendants cannot hold inherited pipes
/// open. A failed Windows assignment leaves the guard empty and the caller
/// falls back to terminating the direct process only.
pub struct ProcessTreeGuard {
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    pgid: Option<nix::unistd::Pid>,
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
        #[cfg(unix)]
        {
            Self {
                pgid: Some(nix::unistd::Pid::from_raw(child.id() as i32)),
            }
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = child;
            Self {}
        }
    }
}

impl ProcessTreeGuard {
    /// Terminates the whole process tree now, explicitly (closing the Job
    /// Object on Windows or sending `SIGKILL` to the process group via
    /// `killpg` on Unix). This must be called after the main process has been
    /// reaped and *before* joining the stdout/stderr reader threads: a
    /// descendant that inherited the pipes keeps them open, so the readers
    /// would wait for EOF forever and the guard would never be closed to kill
    /// that descendant. Idempotent; `Drop` delegates to it as a safety net.
    pub fn close(&mut self) {
        #[cfg(windows)]
        {
            if !self.job.is_null() {
                unsafe { windows_sys::Win32::Foundation::CloseHandle(self.job) };
                self.job = std::ptr::null_mut();
            }
        }
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid.take() {
                let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGKILL);
            }
        }
    }
}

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

fn non_empty(value: Option<&OsStr>) -> Option<&OsStr> {
    value.filter(|s| !s.is_empty())
}

fn user_config_path_for(
    windows: bool,
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    if windows {
        non_empty(appdata).map(|dir| PathBuf::from(dir).join("bexe").join("bexe.toml"))
    } else if let Some(dir) = non_empty(xdg) {
        Some(PathBuf::from(dir).join("bexe").join("bexe.toml"))
    } else {
        non_empty(home).map(|dir| {
            PathBuf::from(dir)
                .join(".config")
                .join("bexe")
                .join("bexe.toml")
        })
    }
}

/// Resolves the user configuration path from explicit environment values.
pub fn user_config_path_with(
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    user_config_path_for(cfg!(windows), xdg, home, appdata)
}

/// An environment value is only usable as a cache root when it is a
/// non-empty absolute path: a relative value would silently depend on the
/// working directory, which the launcher does not control.
fn absolute_cache_root(value: Option<&OsStr>) -> Option<&Path> {
    let path = Path::new(value?);
    path.is_absolute().then_some(path)
}

fn user_cache_dir_for(
    windows: bool,
    xdg_cache: Option<&OsStr>,
    home: Option<&OsStr>,
    local_appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    if windows {
        absolute_cache_root(local_appdata).map(|dir| dir.join("bexe"))
    } else if let Some(dir) = absolute_cache_root(xdg_cache) {
        Some(dir.join("bexe"))
    } else {
        absolute_cache_root(home).map(|dir| dir.join(".cache").join("bexe"))
    }
}

/// Resolves the user cache directory from explicit environment values.
/// Windows uses `LOCALAPPDATA` (never roaming `APPDATA`).
pub fn user_cache_dir_with(
    xdg_cache: Option<&OsStr>,
    home: Option<&OsStr>,
    local_appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    user_cache_dir_for(cfg!(windows), xdg_cache, home, local_appdata)
}

/// Returns the platform-appropriate per-user cache directory, if available.
pub fn user_cache_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA");
        user_cache_dir_with(None, None, local.as_deref())
    }
    #[cfg(not(windows))]
    {
        let xdg = std::env::var_os("XDG_CACHE_HOME");
        let home = std::env::var_os("HOME");
        user_cache_dir_with(xdg.as_deref(), home.as_deref(), None)
    }
}

/// Returns the platform-appropriate per-user `bexe.toml` path, if available.
pub fn user_config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let appdata = std::env::var_os("APPDATA");
        user_config_path_with(None, None, appdata.as_deref())
    }
    #[cfg(not(windows))]
    {
        let xdg = std::env::var_os("XDG_CONFIG_HOME");
        let home = std::env::var_os("HOME");
        user_config_path_with(xdg.as_deref(), home.as_deref(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const TEST_XDG_CACHE: &str = r"C:\xdg-cache";
    #[cfg(not(windows))]
    const TEST_XDG_CACHE: &str = "/xdg-cache";
    #[cfg(windows)]
    const TEST_HOME: &str = r"C:\home\alice";
    #[cfg(not(windows))]
    const TEST_HOME: &str = "/home/alice";
    #[cfg(windows)]
    const TEST_LOCAL_APPDATA: &str = r"C:\Users\Alice\AppData\Local";
    #[cfg(not(windows))]
    const TEST_LOCAL_APPDATA: &str = "/Users/Alice/AppData/Local";

    #[test]
    fn user_config_path_unix_precedence_and_fallbacks() {
        assert_eq!(
            user_config_path_for(
                false,
                Some(OsStr::new("/xdg")),
                Some(OsStr::new("/home/alice")),
                Some(OsStr::new("C:\\AppData")),
            ),
            Some(PathBuf::from("/xdg").join("bexe").join("bexe.toml"))
        );
        assert_eq!(
            user_config_path_for(false, None, Some(OsStr::new("/home/alice")), None),
            Some(
                PathBuf::from("/home/alice")
                    .join(".config")
                    .join("bexe")
                    .join("bexe.toml")
            )
        );
        assert_eq!(
            user_config_path_for(
                false,
                Some(OsStr::new("")),
                Some(OsStr::new("/home/alice")),
                None,
            ),
            Some(
                PathBuf::from("/home/alice")
                    .join(".config")
                    .join("bexe")
                    .join("bexe.toml")
            )
        );
        assert_eq!(user_config_path_for(false, None, None, None), None);
        assert_eq!(
            user_config_path_for(false, Some(OsStr::new("")), Some(OsStr::new("")), None),
            None
        );
    }

    #[test]
    fn user_config_path_windows_appdata_behavior() {
        assert_eq!(
            user_config_path_for(
                true,
                Some(OsStr::new("/xdg")),
                Some(OsStr::new("/home/alice")),
                Some(OsStr::new("C:\\Users\\Alice\\AppData\\Roaming")),
            ),
            Some(
                PathBuf::from("C:\\Users\\Alice\\AppData\\Roaming")
                    .join("bexe")
                    .join("bexe.toml")
            )
        );
        assert_eq!(
            user_config_path_for(true, None, Some(OsStr::new("/home/alice")), None),
            None
        );
        assert_eq!(
            user_config_path_for(true, None, None, Some(OsStr::new(""))),
            None
        );
    }

    #[test]
    fn user_cache_dir_unix_precedence_and_fallbacks() {
        assert_eq!(
            user_cache_dir_for(
                false,
                Some(OsStr::new(TEST_XDG_CACHE)),
                Some(OsStr::new(TEST_HOME)),
                Some(OsStr::new(TEST_LOCAL_APPDATA)),
            ),
            Some(PathBuf::from(TEST_XDG_CACHE).join("bexe"))
        );
        assert_eq!(
            user_cache_dir_for(false, None, Some(OsStr::new(TEST_HOME)), None),
            Some(PathBuf::from(TEST_HOME).join(".cache").join("bexe"))
        );
        assert_eq!(
            user_cache_dir_for(
                false,
                Some(OsStr::new("")),
                Some(OsStr::new(TEST_HOME)),
                None,
            ),
            Some(PathBuf::from(TEST_HOME).join(".cache").join("bexe"))
        );
        assert_eq!(user_cache_dir_for(false, None, None, None), None);
    }

    #[test]
    fn user_cache_dir_windows_uses_local_appdata_only() {
        assert_eq!(
            user_cache_dir_for(
                true,
                Some(OsStr::new(TEST_XDG_CACHE)),
                Some(OsStr::new(TEST_HOME)),
                Some(OsStr::new(TEST_LOCAL_APPDATA)),
            ),
            Some(PathBuf::from(TEST_LOCAL_APPDATA).join("bexe"))
        );
        assert_eq!(
            user_cache_dir_for(true, None, Some(OsStr::new(TEST_HOME)), None),
            None
        );
        assert_eq!(
            user_cache_dir_for(true, None, None, Some(OsStr::new(""))),
            None
        );
    }

    #[test]
    fn user_config_path_with_matches_current_platform() {
        #[cfg(not(windows))]
        {
            assert_eq!(
                user_config_path_with(
                    Some(OsStr::new("/custom-xdg")),
                    Some(OsStr::new("/home/alice")),
                    None,
                ),
                Some(PathBuf::from("/custom-xdg").join("bexe").join("bexe.toml"))
            );
            assert_eq!(
                user_config_path_with(None, Some(OsStr::new("/home/alice")), None),
                Some(
                    PathBuf::from("/home/alice")
                        .join(".config")
                        .join("bexe")
                        .join("bexe.toml")
                )
            );
            assert_eq!(user_config_path_with(None, None, None), None);
        }
        #[cfg(windows)]
        {
            assert_eq!(
                user_config_path_with(None, None, Some(OsStr::new("C:\\AppData"))),
                Some(PathBuf::from("C:\\AppData").join("bexe").join("bexe.toml"))
            );
            assert_eq!(user_config_path_with(None, None, None), None);
        }
    }

    #[test]
    fn user_cache_dir_rejects_relative_roots_with_fallbacks() {
        // A relative XDG_CACHE_HOME is unusable: fall back to an absolute
        // HOME when present.
        assert_eq!(
            user_cache_dir_for(
                false,
                Some(OsStr::new("relative-cache")),
                Some(OsStr::new(TEST_HOME)),
                None,
            ),
            Some(PathBuf::from(TEST_HOME).join(".cache").join("bexe"))
        );
        // Without a usable fallback the whole cache root is unavailable.
        assert_eq!(
            user_cache_dir_for(false, Some(OsStr::new("relative-cache")), None, None),
            None
        );
        assert_eq!(
            user_cache_dir_for(
                false,
                Some(OsStr::new("relative-cache")),
                Some(OsStr::new("relhome")),
                None
            ),
            None
        );
        // A relative HOME alone is rejected as well.
        assert_eq!(
            user_cache_dir_for(false, None, Some(OsStr::new("relhome")), None),
            None
        );
        // Windows: only an absolute LOCALAPPDATA is accepted.
        assert_eq!(
            user_cache_dir_for(true, None, None, Some(OsStr::new("relative-appdata"))),
            None
        );
    }
}
