use super::WinChild;
use crate::cmdbuilder::CommandBuilder;
use crate::win::procthreadattr::ProcThreadAttributeList;
use anyhow::{ensure, Context as _, Error};
use filedescriptor::{FileDescriptor, OwnedHandle};
use shared_library::shared_library;
use std::io::Error as IoError;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::{mem, ptr};
use windows_sys::core::HRESULT;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, S_OK};
use windows_sys::Win32::System::Console::COORD;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

pub type HPCON = HANDLE;

pub const PSEUDOCONSOLE_INHERIT_CURSOR: u32 = 0x1;
pub const PSEUDOCONSOLE_RESIZE_QUIRK: u32 = 0x2;
pub const PSEUDOCONSOLE_WIN32_INPUT_MODE: u32 = 0x4;
#[allow(dead_code)]
pub const PSEUDOCONSOLE_PASSTHROUGH_MODE: u32 = 0x8;

shared_library!(ConPtyFuncs,
    pub fn CreatePseudoConsole(
        size: COORD,
        hInput: HANDLE,
        hOutput: HANDLE,
        flags: u32,
        hpc: *mut HPCON
    ) -> HRESULT,
    pub fn ResizePseudoConsole(hpc: HPCON, size: COORD) -> HRESULT,
    pub fn ClosePseudoConsole(hpc: HPCON),
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConptyBackend {
    Bundled,
    System,
}

#[derive(Clone, Debug, Default)]
pub struct ConptyStatus {
    pub active_bundled: usize,
    pub active_system: usize,
    pub last_used: Option<ConptyBackend>,
    pub fallback_reason: Option<String>,
}

// First use and explicit configuration compete for the same slot.
static BUNDLED_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static BUNDLED: OnceLock<Option<ConPtyFuncs>> = OnceLock::new();

/// Configure the absolute path to the application-supplied DLL before opening any PTY.
pub fn configure_bundled_conpty(path: PathBuf) -> Result<(), &'static str> {
    if !path.is_absolute() {
        return Err("bundled ConPTY path must be absolute");
    }
    BUNDLED_PATH
        .set(Some(path))
        .map_err(|_| "ConPTY already configured or initialized")
}

fn status() -> MutexGuard<'static, ConptyStatus> {
    static STATUS: OnceLock<Mutex<ConptyStatus>> = OnceLock::new();
    STATUS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Snapshot of successful creations, live consoles and any bundled backend failure.
pub fn conpty_status() -> ConptyStatus {
    status().clone()
}

impl ConptyStatus {
    fn active(&mut self, backend: ConptyBackend) -> &mut usize {
        match backend {
            ConptyBackend::Bundled => &mut self.active_bundled,
            ConptyBackend::System => &mut self.active_system,
        }
    }
}

fn bundled_conpty() -> Option<&'static ConPtyFuncs> {
    let path = BUNDLED_PATH.get_or_init(|| None).as_deref()?;
    let funcs = BUNDLED.get_or_init(|| match ConPtyFuncs::open(path) {
        Ok(funcs) => Some(funcs),
        Err(error) => {
            status().fallback_reason = Some(format!("Bundled ConPTY load failed: {error:?}"));
            None
        }
    });
    if status().fallback_reason.is_some() {
        return None;
    }
    funcs.as_ref()
}

static SYSTEM: OnceLock<ConPtyFuncs> = OnceLock::new();

fn system_conpty() -> Result<&'static ConPtyFuncs, Error> {
    if let Some(funcs) = SYSTEM.get() {
        return Ok(funcs);
    }
    let funcs = ConPtyFuncs::open(Path::new("kernel32.dll")).map_err(|error| {
        anyhow::anyhow!(
            "ConPTY is unavailable (Windows 10 October 2018 or newer required): {error:?}"
        )
    })?;
    Ok(SYSTEM.get_or_init(|| funcs))
}

pub struct PseudoCon {
    con: HPCON,
    funcs: &'static ConPtyFuncs,
    backend: ConptyBackend,
}

unsafe impl Send for PseudoCon {}
unsafe impl Sync for PseudoCon {}

impl Drop for PseudoCon {
    fn drop(&mut self) {
        unsafe { (self.funcs.ClosePseudoConsole)(self.con) };
        *status().active(self.backend) -= 1;
    }
}

impl PseudoCon {
    pub fn new(size: COORD, input: FileDescriptor, output: FileDescriptor) -> Result<Self, Error> {
        let system = system_conpty()?;
        if let Some(funcs) = bundled_conpty() {
            match Self::create(funcs, ConptyBackend::Bundled, size, &input, &output) {
                Ok(pty) => return Ok(pty),
                Err(error) => {
                    status().fallback_reason =
                        Some(format!("Bundled ConPTY creation failed: {error:#}"));
                }
            }
        }
        Self::create(system, ConptyBackend::System, size, &input, &output)
    }

    fn create(
        funcs: &'static ConPtyFuncs,
        backend: ConptyBackend,
        size: COORD,
        input: &FileDescriptor,
        output: &FileDescriptor,
    ) -> Result<Self, Error> {
        let mut con: HPCON = INVALID_HANDLE_VALUE;
        let result = unsafe {
            (funcs.CreatePseudoConsole)(
                size,
                input.as_raw_handle(),
                output.as_raw_handle(),
                PSEUDOCONSOLE_INHERIT_CURSOR
                    | PSEUDOCONSOLE_RESIZE_QUIRK
                    | PSEUDOCONSOLE_WIN32_INPUT_MODE,
                &mut con,
            )
        };
        ensure!(
            result == S_OK,
            "failed to create pseudo console: HRESULT {}",
            result
        );
        let mut status = status();
        *status.active(backend) += 1;
        status.last_used = Some(backend);
        Ok(Self {
            con,
            funcs,
            backend,
        })
    }

    pub fn resize(&self, size: COORD) -> Result<(), Error> {
        let result = unsafe { (self.funcs.ResizePseudoConsole)(self.con, size) };
        ensure!(
            result == S_OK,
            "failed to resize console to {}x{}: HRESULT: {}",
            size.X,
            size.Y,
            result
        );
        Ok(())
    }

    pub fn spawn_command(&self, cmd: CommandBuilder) -> anyhow::Result<WinChild> {
        let mut si: STARTUPINFOEXW = unsafe { mem::zeroed() };
        si.StartupInfo.cb = mem::size_of::<STARTUPINFOEXW>() as u32;
        // Explicitly set the stdio handles as invalid handles otherwise
        // we can end up with a weird state where the spawned process can
        // inherit the explicitly redirected output handles from its parent.
        // For example, when daemonizing wezterm-mux-server, the stdio handles
        // are redirected to a log file and the spawned process would end up
        // writing its output there instead of to the pty we just created.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;

        let mut attrs = ProcThreadAttributeList::with_capacity(1)?;
        attrs.set_pty(self.con)?;
        si.lpAttributeList = attrs.as_mut_ptr();

        let mut pi: PROCESS_INFORMATION = unsafe { mem::zeroed() };

        let (mut exe, mut cmdline) = cmd.cmdline()?;

        let cwd = cmd.current_directory();

        let res = unsafe {
            CreateProcessW(
                exe.as_mut_slice().as_mut_ptr(),
                cmdline.as_mut_slice().as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                cmd.environment_block().as_mut_slice().as_mut_ptr() as *mut _,
                cwd.as_ref()
                    .map(|c| c.as_slice().as_ptr())
                    .unwrap_or(ptr::null()),
                &si.StartupInfo,
                &mut pi,
            )
        };
        if res == 0 {
            return Err(IoError::last_os_error()).context("CreateProcessW failed");
        }

        // Make sure we close out the thread handle so we don't leak it;
        // we do this simply by making it owned
        let _main_thread = unsafe { OwnedHandle::from_raw_handle(pi.hThread as _) };
        let proc = unsafe { OwnedHandle::from_raw_handle(pi.hProcess as _) };

        Ok(WinChild::new(proc))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        configure_bundled_conpty, conpty_status, ConPtyFuncs, ConptyBackend, PseudoCon, BUNDLED,
        HPCON,
    };
    use filedescriptor::Pipe;
    use std::path::Path;
    use windows_sys::core::HRESULT;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::COORD;

    unsafe extern "C" fn fail_create(
        _size: COORD,
        _input: HANDLE,
        _output: HANDLE,
        _flags: u32,
        _hpc: *mut HPCON,
    ) -> HRESULT {
        0x8000_4005_u32 as HRESULT
    }

    #[test]
    fn bundled_creation_failure_uses_system_functions() {
        let path = std::env::current_exe()
            .unwrap()
            .with_file_name("conpty.dll");
        assert!(configure_bundled_conpty("conpty.dll".into()).is_err());
        configure_bundled_conpty(path.clone()).unwrap();
        assert!(configure_bundled_conpty(path).is_err());
        let mut bundled = ConPtyFuncs::open(Path::new("kernel32.dll")).unwrap();
        bundled.CreatePseudoConsole = fail_create;
        assert!(BUNDLED.set(Some(bundled)).is_ok());

        let input = Pipe::new().unwrap();
        let output = Pipe::new().unwrap();
        let pty = PseudoCon::new(COORD { X: 80, Y: 24 }, input.read, output.write).unwrap();
        let status = conpty_status();
        assert_eq!(status.last_used, Some(ConptyBackend::System));
        assert_eq!(status.active_system, 1);
        assert!(status.fallback_reason.unwrap().contains("creation failed"));
        drop(pty);
        assert_eq!(conpty_status().active_system, 0);
    }
}
