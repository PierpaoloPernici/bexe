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
