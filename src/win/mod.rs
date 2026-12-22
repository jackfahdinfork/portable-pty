use crate::{Child, ChildKiller, ExitStatus};
use std::io::{Error as IoError, Result as IoResult};
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessId, TerminateProcess, WaitForSingleObject, INFINITE,
};

pub mod conpty;
mod procthreadattr;
mod pseudocon;

pub use pseudocon::{configure_bundled_conpty, conpty_status, ConptyBackend, ConptyStatus};

use filedescriptor::OwnedHandle;

#[derive(Debug)]
pub struct WinChild {
    proc: Arc<OwnedHandle>,
    waiter: Option<Arc<Mutex<Waiter>>>,
}

#[derive(Debug)]
enum Waiter {
    Waiting(Waker),
    Done(IoResult<ExitStatus>),
}

impl WinChild {
    fn new(proc: OwnedHandle) -> Self {
        Self {
            proc: Arc::new(proc),
            waiter: None,
        }
    }
}

// A signaled process may itself have exited with code STILL_ACTIVE (259).
fn process_status(proc: &OwnedHandle, timeout: u32) -> IoResult<Option<ExitStatus>> {
    match unsafe { WaitForSingleObject(proc.as_raw_handle(), timeout) } {
        WAIT_TIMEOUT => Ok(None),
        WAIT_OBJECT_0 => {
            let mut code = 0;
            if unsafe { GetExitCodeProcess(proc.as_raw_handle(), &mut code) } == 0 {
                return Err(IoError::last_os_error());
            }
            Ok(Some(ExitStatus::with_exit_code(code)))
        }
        _ => Err(IoError::last_os_error()),
    }
}

fn wait_for_exit(proc: &OwnedHandle) -> IoResult<ExitStatus> {
    process_status(proc, INFINITE)?.ok_or_else(|| IoError::other("unexpected wait timeout"))
}

fn terminate_process(proc: &OwnedHandle) -> IoResult<()> {
    if process_status(proc, 0)?.is_some() {
        return Ok(());
    }
    if unsafe { TerminateProcess(proc.as_raw_handle(), 1) } == 0 {
        // The child can exit between the initial check and TerminateProcess.
        let error = IoError::last_os_error();
        if !matches!(process_status(proc, 0), Ok(Some(_))) {
            return Err(error);
        }
    }
    Ok(())
}

impl ChildKiller for WinChild {
    fn kill(&mut self) -> IoResult<()> {
        terminate_process(&self.proc)
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(WinChildKiller {
            proc: Arc::clone(&self.proc),
        })
    }
}

#[derive(Debug, Clone)]
pub struct WinChildKiller {
    proc: Arc<OwnedHandle>,
}

impl ChildKiller for WinChildKiller {
    fn kill(&mut self) -> IoResult<()> {
        terminate_process(&self.proc)
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }
}

impl Child for WinChild {
    fn try_wait(&mut self) -> IoResult<Option<ExitStatus>> {
        process_status(&self.proc, 0)
    }

    fn wait(&mut self) -> IoResult<ExitStatus> {
        wait_for_exit(&self.proc)
    }

    fn process_id(&self) -> Option<u32> {
        let id = unsafe { GetProcessId(self.proc.as_raw_handle()) };
        (id != 0).then_some(id)
    }

    fn as_raw_handle(&self) -> Option<RawHandle> {
        Some(self.proc.as_raw_handle())
    }
}

impl std::future::Future for WinChild {
    type Output = anyhow::Result<ExitStatus>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output> {
        if let Some(waiter) = &self.waiter {
            let mut state = waiter
                .lock()
                .map_err(|_| IoError::other("process waiter lock poisoned"))?;
            let previous = std::mem::replace(&mut *state, Waiter::Waiting(cx.waker().clone()));
            if let Waiter::Done(result) = previous {
                return Poll::Ready(result.map_err(Into::into));
            }
            return Poll::Pending;
        }
        if let Some(status) = self.try_wait()? {
            return Poll::Ready(Ok(status));
        }

        let proc = Arc::clone(&self.proc);
        let waiter = Arc::new(Mutex::new(Waiter::Waiting(cx.waker().clone())));
        let worker = Arc::clone(&waiter);
        std::thread::Builder::new()
            .name("pty-process-wait".into())
            .spawn(move || {
                let result = wait_for_exit(&proc);
                let previous = {
                    let mut state = worker.lock().unwrap_or_else(|e| e.into_inner());
                    std::mem::replace(&mut *state, Waiter::Done(result))
                };
                if let Waiter::Waiting(waker) = previous {
                    waker.wake();
                }
            })?;
        self.waiter = Some(waiter);
        Poll::Pending
    }
}

#[cfg(test)]
mod process_tests {
    use super::WinChild;
    use crate::{Child, ChildKiller};
    use filedescriptor::OwnedHandle;
    use std::os::windows::io::{AsHandle, FromRawHandle, IntoRawHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    #[test]
    fn wait_and_termination_failures_are_errors() {
        // This handle has neither SYNCHRONIZE nor PROCESS_TERMINATE.
        let handle =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, GetCurrentProcessId()) };
        assert!(!handle.is_null());
        let mut child = WinChild::new(unsafe { OwnedHandle::from_raw_handle(handle) });
        assert!(child.try_wait().is_err());
        assert!(child.wait().is_err());
        assert!(child.kill().is_err());
        assert!(child.clone_killer().kill().is_err());
        assert!(smol::block_on(child).is_err());
    }

    fn spawn(command: &str) -> (std::process::Child, WinChild) {
        let process = Command::new("cmd.exe")
            .args(["/d", "/c", command])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let handle = process
            .as_handle()
            .try_clone_to_owned()
            .unwrap()
            .into_raw_handle();
        let child = WinChild::new(unsafe { OwnedHandle::from_raw_handle(handle) });
        (process, child)
    }

    #[test]
    fn exit_code_259_is_not_a_running_process() {
        let (mut process, mut child) = spawn("exit 259");
        process.wait().unwrap();
        assert_eq!(child.try_wait().unwrap().unwrap().exit_code(), 259);
        assert_eq!(child.wait().unwrap().exit_code(), 259);
        assert_eq!(smol::block_on(child).unwrap().exit_code(), 259);
    }

    #[test]
    fn termination_is_idempotent_after_exit() {
        let (mut process, mut child) = spawn("set /p answer=");
        let mut killer = child.clone_killer();
        assert!(child.try_wait().unwrap().is_none());
        killer.kill().unwrap();
        assert_eq!(child.wait().unwrap().exit_code(), 1);
        child.kill().unwrap();
        killer.kill().unwrap();
        process.wait().unwrap();
    }

    #[test]
    fn repeated_polls_share_one_waiter() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Arc;
        use std::task::{Context, Waker};
        let (mut process, mut child) = spawn("set /p answer= & exit 7");
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Pin::new(&mut child).poll(&mut cx).is_pending());
        let waiter = child.waiter.clone().unwrap();
        assert!(Pin::new(&mut child).poll(&mut cx).is_pending());
        assert!(Arc::ptr_eq(&waiter, child.waiter.as_ref().unwrap()));
        drop(process.stdin.take());
        assert_eq!(smol::block_on(child).unwrap().exit_code(), 7);
        process.wait().unwrap();
    }
}
