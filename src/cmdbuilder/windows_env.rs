use super::EnvEntry;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;

pub(super) fn refresh(env: BTreeMap<OsString, EnvEntry>) -> BTreeMap<OsString, EnvEntry> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let mut system = Vec::new();
    if let Ok(sys_env) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("System\\CurrentControlSet\\Control\\Session Manager\\Environment")
    {
        for (name, value) in sys_env.enum_values().flatten() {
            if let Ok(value) = reg_value_to_env(&value) {
                system.push((name.into(), value));
            }
        }
    }

    let mut user = Vec::new();
    if let Ok(sys_env) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Environment") {
        for (name, value) in sys_env.enum_values().flatten() {
            if let Ok(value) = reg_value_to_env(&value) {
                user.push((name.into(), value));
            }
        }
    }
    merge_windows_env(env, system, user)
}

struct RegistryEnvValue {
    value: OsString,
    expandable: bool,
}

fn reg_value_to_env(value: &winreg::RegValue) -> anyhow::Result<RegistryEnvValue> {
    use std::os::windows::ffi::OsStringExt;
    use winreg::enums::RegType;
    use winreg::types::FromRegValue;

    let expandable = value.vtype == RegType::REG_EXPAND_SZ;
    let value = if expandable {
        let (units, rest) = value.bytes.as_chunks::<2>();
        anyhow::ensure!(rest.is_empty(), "invalid REG_EXPAND_SZ length");
        let mut wide: Vec<u16> = units.iter().copied().map(u16::from_le_bytes).collect();
        while wide.last() == Some(&0) {
            wide.pop();
        }
        OsString::from_wide(&wide)
    } else {
        OsString::from_reg_value(value)?
    };
    Ok(RegistryEnvValue { value, expandable })
}

fn expand_environment_value(
    value: &OsStr,
    env: &BTreeMap<OsString, EnvEntry>,
    active: &mut Vec<OsString>,
    output: &mut Vec<u16>,
    remaining: &mut usize,
) -> Option<()> {
    use std::os::windows::ffi::OsStringExt;

    const MAX_DEPTH: usize = 32;
    // Bound work as well as depth: repeated references can grow exponentially.
    *remaining = remaining.checked_sub(value.len())?;
    let wide: Vec<u16> = value.encode_wide().collect();
    let mut pos = 0;
    while pos < wide.len() {
        if wide[pos] == b'%' as u16 {
            if let Some(end) = (pos + 1..wide.len()).find(|&i| wide[i] == b'%' as u16) {
                let key = EnvEntry::map_key(OsString::from_wide(&wide[pos + 1..end]));
                if active.len() <= MAX_DEPTH && !active.contains(&key) {
                    if let Some(entry) = env.get(&key) {
                        active.push(key);
                        expand_environment_value(&entry.value, env, active, output, remaining)?;
                        active.pop();
                        pos = end + 1;
                        continue;
                    }
                }
                output.extend_from_slice(&wide[pos..=end]);
                pos = end + 1;
                continue;
            }
        }
        output.push(wide[pos]);
        pos += 1;
    }
    Some(())
}

fn merge_windows_env(
    mut env: BTreeMap<OsString, EnvEntry>,
    system: impl IntoIterator<Item = (OsString, RegistryEnvValue)>,
    user: impl IntoIterator<Item = (OsString, RegistryEnvValue)>,
) -> BTreeMap<OsString, EnvEntry> {
    let mut expandable = BTreeMap::new();

    for (name, value) in system {
        if name.eq_ignore_ascii_case("username") {
            continue;
        }
        let key = EnvEntry::map_key(name.clone());
        expandable.insert(key.clone(), value.expandable);
        env.insert(
            key,
            EnvEntry {
                is_from_base_env: true,
                preferred_key: name,
                value: value.value,
            },
        );
    }

    for (name, value) in user {
        let key = EnvEntry::map_key(name.clone());
        let mut raw_value = value.value;
        let mut needs_expansion = value.expandable;
        if key == OsStr::new("path") {
            if let Some(entry) = env.get(&key) {
                let mut combined = entry.value.clone();
                combined.push(";");
                combined.push(raw_value);
                raw_value = combined;
                needs_expansion |= expandable.get(&key).copied().unwrap_or(false);
            }
        }
        expandable.insert(key.clone(), needs_expansion);
        env.insert(
            key,
            EnvEntry {
                is_from_base_env: true,
                preferred_key: name,
                value: raw_value,
            },
        );
    }

    let raw_env = env.clone();
    for (key, entry) in &mut env {
        if expandable.get(key) == Some(&true) {
            use std::os::windows::ffi::OsStringExt;
            let mut output = Vec::new();
            let mut remaining = 1024 * 1024;
            if expand_environment_value(
                &entry.value,
                &raw_env,
                &mut vec![key.clone()],
                &mut output,
                &mut remaining,
            )
            .is_some()
            {
                entry.value = OsString::from_wide(&output);
            }
        }
    }
    env
}

#[cfg(test)]
mod tests {
    use super::{merge_windows_env, reg_value_to_env, EnvEntry, RegistryEnvValue};
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};

    fn test_windows_env(
        process: &[(&str, &str)],
        system: &[(&str, &str, bool)],
        user: &[(&str, &str, bool)],
    ) -> BTreeMap<OsString, EnvEntry> {
        let process = process
            .iter()
            .map(|(name, value)| {
                (
                    EnvEntry::map_key((*name).into()),
                    EnvEntry {
                        is_from_base_env: true,
                        preferred_key: (*name).into(),
                        value: (*value).into(),
                    },
                )
            })
            .collect();
        let values = |entries: &[(&str, &str, bool)]| {
            entries
                .iter()
                .map(|(name, value, expandable)| {
                    (
                        (*name).into(),
                        RegistryEnvValue {
                            value: (*value).into(),
                            expandable: *expandable,
                        },
                    )
                })
                .collect::<Vec<_>>()
        };
        merge_windows_env(process, values(system), values(user))
    }

    fn env_value<'a>(env: &'a BTreeMap<OsString, EnvEntry>, name: &str) -> &'a OsStr {
        &env[&EnvEntry::map_key(name.into())].value
    }

    #[test]
    fn test_windows_user_overrides_system_and_process() {
        let env = test_windows_env(
            &[("JAVA_HOME", "C:\\jdk8")],
            &[("JAVA_HOME", "C:\\jdk11", false)],
            &[("JAVA_HOME", "C:\\jdk17", false)],
        );
        assert_eq!(env_value(&env, "java_home"), OsStr::new("C:\\jdk17"));
    }

    #[test]
    fn test_windows_expand_path_with_fresh_user_variable() {
        let env = test_windows_env(
            &[("JAVA_HOME", "C:\\jdk8")],
            &[("Path", "C:\\Windows\\System32", false)],
            &[
                ("JAVA_HOME", "C:\\jdk17", false),
                ("Path", "%JAVA_HOME%\\bin", true),
            ],
        );
        assert_eq!(env_value(&env, "JAVA_HOME"), OsStr::new("C:\\jdk17"));
        assert_eq!(
            env_value(&env, "PATH"),
            OsStr::new("C:\\Windows\\System32;C:\\jdk17\\bin")
        );
    }

    #[test]
    fn test_windows_expand_case_insensitive_variable_name() {
        let env = test_windows_env(
            &[],
            &[],
            &[
                ("JAVA_HOME", "C:\\jdk17", false),
                ("Path", "%java_home%\\bin", true),
            ],
        );
        assert_eq!(env_value(&env, "PATH"), OsStr::new("C:\\jdk17\\bin"));
    }

    #[test]
    fn test_windows_expand_system_path_with_fresh_user_variable() {
        let env = test_windows_env(
            &[("JAVA_HOME", "C:\\jdk8")],
            &[("Path", "C:\\Windows\\System32;%JAVA_HOME%\\bin", true)],
            &[
                ("JAVA_HOME", "C:\\jdk17", false),
                ("Path", "C:\\Tools", false),
            ],
        );
        assert_eq!(
            env_value(&env, "PATH"),
            OsStr::new("C:\\Windows\\System32;C:\\jdk17\\bin;C:\\Tools")
        );
    }

    #[test]
    fn test_windows_expand_nested_variables() {
        let env = test_windows_env(&[], &[], &[("A", "%B%", true), ("B", "C:\\foo", false)]);
        assert_eq!(env_value(&env, "A"), OsStr::new("C:\\foo"));
    }

    #[test]
    fn oversized_expansion_preserves_the_raw_value() {
        let chunk = "x".repeat(16384);
        let value = "%CHUNK%".repeat(65);
        let env = test_windows_env(
            &[],
            &[],
            &[("CHUNK", &chunk, false), ("LONG", &value, true)],
        );
        assert_eq!(env_value(&env, "LONG"), OsStr::new(&value));
    }

    #[test]
    fn test_windows_expand_cycle_keeps_reference() {
        let env = test_windows_env(&[], &[], &[("A", "%B%", true), ("B", "%A%", true)]);
        assert_eq!(env_value(&env, "A"), OsStr::new("%A%"));
        assert_eq!(env_value(&env, "B"), OsStr::new("%B%"));
    }

    #[test]
    fn test_windows_expand_unknown_keeps_reference() {
        let env = test_windows_env(&[], &[], &[("Path", "%UNKNOWN%\\bin", true)]);
        assert_eq!(env_value(&env, "PATH"), OsStr::new("%UNKNOWN%\\bin"));
    }

    #[test]
    fn test_windows_expand_with_updated_non_java_variable() {
        let env = test_windows_env(
            &[("ZZCT_ENV_TEST", "C:\\test-old")],
            &[],
            &[
                ("ZZCT_ENV_TEST", "C:\\test-new", false),
                ("Path", "%ZZCT_ENV_TEST%\\bin", true),
            ],
        );
        assert_eq!(env_value(&env, "PATH"), OsStr::new("C:\\test-new\\bin"));
    }

    #[test]
    fn registry_expansion_rejects_incomplete_utf16_units() {
        let raw = winreg::RegValue {
            bytes: vec![b'A', 0, b'B'],
            vtype: winreg::enums::RegType::REG_EXPAND_SZ,
        };
        assert!(reg_value_to_env(&raw).is_err());
    }

    #[test]
    fn test_windows_reg_expand_sz_stays_raw_until_merge() {
        use std::os::windows::ffi::OsStrExt;
        use winreg::enums::RegType;

        let mut bytes = Vec::new();
        for code_unit in OsStr::new("%ZZCT_ENV_TEST%\\bin\0").encode_wide() {
            bytes.extend(code_unit.to_le_bytes());
        }
        let value = reg_value_to_env(&winreg::RegValue {
            bytes,
            vtype: RegType::REG_EXPAND_SZ,
        })
        .unwrap();
        assert!(value.expandable);
        assert_eq!(value.value, OsStr::new("%ZZCT_ENV_TEST%\\bin"));
    }
}
