use super::ConPtyFuncs;
use anyhow::{bail, ensure, Context as _, Error};
use std::io::Error as IoError;
use std::mem;
use std::path::Path;
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

fn host_arch_for_machine(machine: u16) -> Result<&'static str, Error> {
    match machine {
        IMAGE_FILE_MACHINE_AMD64 => Ok("x64"),
        IMAGE_FILE_MACHINE_ARM64 => Ok("arm64"),
        IMAGE_FILE_MACHINE_I386 => Ok("x86"),
        other => bail!("unsupported native Windows machine: {other:#06x}"),
    }
}

fn native_host_arch() -> Result<&'static str, Error> {
    type IsWow64Process2 = unsafe extern "system" fn(HANDLE, *mut u16, *mut u16) -> BOOL;
    // Resolve dynamically so unavailable APIs still allow system ConPTY fallback.
    let module_name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
    let module = unsafe { GetModuleHandleW(module_name.as_ptr()) };
    ensure!(
        !module.is_null(),
        "cannot find kernel32.dll: {}",
        IoError::last_os_error()
    );
    let procedure = unsafe { GetProcAddress(module, b"IsWow64Process2\0".as_ptr()) }
        .context("IsWow64Process2 is unavailable")?;
    let query: IsWow64Process2 = unsafe { mem::transmute(procedure) };
    let mut process_machine = 0;
    let mut native_machine = 0;
    let result = unsafe {
        query(
            GetCurrentProcess(),
            &mut process_machine,
            &mut native_machine,
        )
    };
    ensure!(
        result != 0,
        "IsWow64Process2 failed: {}",
        IoError::last_os_error()
    );
    // OpenConsole must match Windows, even when this process runs under emulation.
    host_arch_for_machine(native_machine)
}

fn validate_bundled_host(path: &Path, arch: &str) -> Result<(), Error> {
    let directory = path.parent().context("bundled ConPTY path has no parent")?;
    let host = directory.join(arch).join("OpenConsole.exe");
    ensure!(host.is_file(), "Bundled ConPTY host is missing for {arch}");
    Ok(())
}

pub(super) fn load_bundled(path: &Path) -> Result<ConPtyFuncs, String> {
    load_bundled_conpty(path, native_host_arch())
}

fn load_bundled_conpty(path: &Path, arch: Result<&str, Error>) -> Result<ConPtyFuncs, String> {
    arch.and_then(|arch| validate_bundled_host(path, arch))
        .map_err(|error| format!("Bundled ConPTY host validation failed: {error:#}"))?;
    ConPtyFuncs::open(path).map_err(|error| format!("Bundled ConPTY load failed: {error:?}"))
}

#[cfg(test)]
mod tests {
    use super::{
        host_arch_for_machine, load_bundled_conpty, native_host_arch, validate_bundled_host,
    };
    use std::path::Path;
    #[test]
    fn native_machine_selects_host_independently_of_process_architecture() {
        use windows_sys::Win32::System::SystemInformation::{
            IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
        };
        assert_eq!(
            host_arch_for_machine(IMAGE_FILE_MACHINE_AMD64).unwrap(),
            "x64"
        );
        assert_eq!(
            host_arch_for_machine(IMAGE_FILE_MACHINE_ARM64).unwrap(),
            "arm64"
        );
        assert_eq!(
            host_arch_for_machine(IMAGE_FILE_MACHINE_I386).unwrap(),
            "x86"
        );
        assert!(host_arch_for_machine(0)
            .unwrap_err()
            .to_string()
            .contains("unsupported native Windows machine"));
        assert!(host_arch_for_machine(0xffff).is_err());
    }

    #[test]
    fn failed_or_unsupported_native_detection_preserves_fallback_diagnostics() {
        for arch in [
            Err(anyhow::anyhow!("IsWow64Process2 failed: injected")),
            host_arch_for_machine(0xffff),
        ] {
            let result = load_bundled_conpty(Path::new("unused/conpty.dll"), arch);
            assert!(result
                .err()
                .unwrap()
                .starts_with("Bundled ConPTY host validation failed:"));
        }
    }

    #[test]
    fn detects_native_windows_host_architecture() {
        assert!(["x64", "arm64", "x86"].contains(&native_host_arch().unwrap()));
    }

    #[test]
    fn only_native_host_is_required() {
        let temp = std::env::temp_dir().join(format!(
            "zzclawterm-conpty-host-unit-{}",
            std::process::id()
        ));
        std::fs::create_dir(&temp).unwrap();
        let dll = temp.join("conpty.dll");
        for arch in ["x64", "arm64", "x86"] {
            let dir = temp.join(arch);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("OpenConsole.exe"), b"host fixture").unwrap();
            for native in ["x64", "arm64", "x86"] {
                let result = validate_bundled_host(&dll, native);
                assert_eq!(result.is_ok(), arch == native);
                if let Err(error) = result {
                    assert!(error.to_string().contains("host is missing"));
                }
            }
            std::fs::remove_file(dir.join("OpenConsole.exe")).unwrap();
            std::fs::remove_dir(dir).unwrap();
        }
        std::fs::remove_dir(temp).unwrap();
    }
}
