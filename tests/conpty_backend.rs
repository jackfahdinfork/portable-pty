#![cfg(windows)]

use portable_pty::win::{configure_bundled_conpty, conpty_status, ConptyBackend};
use portable_pty::{native_pty_system, PtySize};
use std::path::PathBuf;

const CASE_ENV: &str = "ZZCLAWTERM_CONPTY_TEST_CASE";

fn bundled_dll() -> PathBuf {
    PathBuf::from(
        std::env::var_os("ZZCLAWTERM_CONPTY_TEST_DLL")
            .expect("set ZZCLAWTERM_CONPTY_TEST_DLL to the prepared conpty.dll path"),
    )
}

#[test]
fn system_and_fallback_cases() {
    run_cases(
        "system_and_fallback_cases",
        &["system", "missing_dll", "corrupt_dll"],
    );
}

#[test]
#[ignore = "requires a prepared ConPTY package; set ZZCLAWTERM_CONPTY_TEST_DLL"]
fn conpty_backend_cases() {
    assert!(bundled_dll().is_file(), "prepare the ConPTY package first");
    run_cases(
        "conpty_backend_cases",
        &[
            "bundled",
            "missing_host",
            "only_native_host",
            "only_other_host",
        ],
    );
}

// Each process configures ConPTY exactly once. Remove fixtures after the child
// exits, when Windows has released its DLL handles.
fn run_cases(test: &str, cases: &[&str]) {
    const DIR_ENV: &str = "ZZCLAWTERM_CONPTY_TEST_DIR";
    if let Ok(case) = std::env::var(CASE_ENV) {
        assert!(cases.contains(&case.as_str()));
        run_case(&case, PathBuf::from(std::env::var_os(DIR_ENV).unwrap()));
        return;
    }

    for case in cases {
        let temp =
            std::env::temp_dir().join(format!("zzclawterm-conpty-{}-{}", std::process::id(), case));
        std::fs::create_dir(&temp).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--include-ignored", "--nocapture"])
            .env(CASE_ENV, case)
            .env(DIR_ENV, &temp)
            .output()
            .unwrap();
        std::fs::remove_dir_all(temp).unwrap();
        assert!(
            output.status.success(),
            "{} failed:\n{}\n{}",
            case,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn run_case(case: &str, temp: PathBuf) {
    let path = temp.join("conpty.dll");
    let native = native_host_arch();
    match case {
        "system" | "bundled" => {}
        "corrupt_dll" | "missing_dll" => {
            let dir = temp.join(native);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("OpenConsole.exe"), b"host fixture").unwrap();
            if case == "corrupt_dll" {
                std::fs::write(&path, b"not a DLL").unwrap();
            }
        }
        "missing_host" | "only_native_host" | "only_other_host" => {
            std::fs::copy(bundled_dll(), &path).unwrap();
            if case == "only_native_host" {
                let dir = temp.join(native);
                std::fs::create_dir(&dir).unwrap();
                std::fs::copy(
                    bundled_dll()
                        .parent()
                        .unwrap()
                        .join(native)
                        .join("OpenConsole.exe"),
                    dir.join("OpenConsole.exe"),
                )
                .unwrap();
            } else if case == "only_other_host" {
                let dir = temp.join(if native == "arm64" { "x64" } else { "arm64" });
                std::fs::create_dir(&dir).unwrap();
                std::fs::write(dir.join("OpenConsole.exe"), b"non-native host").unwrap();
            }
        }
        other => panic!("unknown ConPTY test case: {}", other),
    }
    if case != "system" {
        configure_bundled_conpty(if case == "bundled" {
            bundled_dll()
        } else {
            path.clone()
        })
        .unwrap();
    }
    assert!(conpty_status().last_used.is_none());

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    pair.master
        .resize(PtySize {
            rows: 25,
            cols: 81,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();

    let status = conpty_status();
    let expected = if matches!(case, "bundled" | "only_native_host") {
        ConptyBackend::Bundled
    } else {
        ConptyBackend::System
    };
    assert_eq!(status.last_used, Some(expected));
    assert_eq!(
        status.active_bundled,
        usize::from(expected == ConptyBackend::Bundled)
    );
    assert_eq!(
        status.active_system,
        usize::from(expected == ConptyBackend::System)
    );
    assert!(configure_bundled_conpty(path).is_err());
    match case {
        "corrupt_dll" | "missing_dll" => {
            assert!(status.fallback_reason.unwrap().contains("load failed"))
        }
        "missing_host" | "only_other_host" => {
            assert!(status.fallback_reason.unwrap().contains("host is missing"))
        }
        _ => assert!(status.fallback_reason.is_none()),
    }

    drop(pair);
    let status = conpty_status();
    assert_eq!(status.active_bundled, 0);
    assert_eq!(status.active_system, 0);
    assert_eq!(status.last_used, Some(expected));
}

fn native_host_arch() -> &'static str {
    use windows_sys::Win32::System::SystemInformation::{
        IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
    let mut process_machine = 0;
    let mut native_machine = 0;
    assert_ne!(
        unsafe {
            IsWow64Process2(
                GetCurrentProcess(),
                &mut process_machine,
                &mut native_machine,
            )
        },
        0
    );
    match native_machine {
        IMAGE_FILE_MACHINE_AMD64 => "x64",
        IMAGE_FILE_MACHINE_ARM64 => "arm64",
        IMAGE_FILE_MACHINE_I386 => "x86",
        other => panic!("unsupported native machine: {:#06x}", other),
    }
}
