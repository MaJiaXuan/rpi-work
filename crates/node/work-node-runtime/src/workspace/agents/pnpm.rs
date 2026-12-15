//! Desktop launchers may not inherit the shell's pnpm and Node paths.
use super::discovery::executable;
use crate::managed_acp::{BackendSpec, Launch, node_bin_dirs};
use std::{
    env,
    path::{Path, PathBuf},
};

fn pnpm_home() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if let Some(dir) = absolute("PNPM_HOME") {
        return Some(dir);
    }
    #[cfg(windows)]
    let data = absolute("LOCALAPPDATA");
    #[cfg(target_os = "macos")]
    let data = absolute("HOME").map(|dir| dir.join("Library"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let data =
        absolute("XDG_DATA_HOME").or_else(|| absolute("HOME").map(|dir| dir.join(".local/share")));
    data.map(|dir| dir.join("pnpm"))
}

pub(super) fn launch(spec: &BackendSpec, found: Option<&Path>, automatic: bool) -> Option<Launch> {
    let home = pnpm_home()?;
    // pnpm 11+ uses a bin subdirectory. Older installations put shims in PNPM_HOME.
    let bins = [home.join("bin"), home.clone()];
    match found {
        Some(path) if !bins.iter().any(|dir| path.parent() == Some(dir.as_path())) => return None,
        None if !automatic => return None,
        _ => {}
    }
    let mut dirs = node_bin_dirs();
    dirs.extend(bins.iter().filter(|dir| dir.is_dir()).cloned());
    let path = env::join_paths(&dirs).ok()?;
    if let Some(entry) = found {
        return Some(Launch {
            executable: entry.to_owned(),
            args: vec![],
            path,
        });
    }
    for bin in &bins {
        let entry = bin.join(format!("{}{}", spec.program, env::consts::EXE_SUFFIX));
        if executable(&entry) {
            return Some(Launch {
                executable: entry,
                args: vec![],
                path,
            });
        }
        #[cfg(windows)]
        if let Some(script) = windows_entry(&home, bin, spec) {
            let node = dirs
                .iter()
                .map(|dir| dir.join("node.exe"))
                .find(|p| executable(p))?;
            return Some(Launch {
                executable: node,
                args: vec![script.to_str()?.to_owned()],
                path,
            });
        }
    }
    None
}

// Never pass a .cmd wrapper to cmd.exe. Accept only a known adapter entry
// referenced by the pnpm shim and invoke it directly with node.exe.
#[cfg(any(windows, test))]
fn windows_entry(home: &Path, bin: &Path, spec: &BackendSpec) -> Option<PathBuf> {
    use std::io::Read;
    let suffix = spec.entry;
    if !Path::new(suffix).extension()?.eq_ignore_ascii_case("js") {
        return None;
    }
    let cmd = bin.join(format!("{}.cmd", spec.program));
    if !cmd.is_file() {
        return None;
    }
    for shim in [cmd, bin.join(spec.program)] {
        let Ok(file) = std::fs::File::open(shim) else {
            continue;
        };
        let mut text = String::new();
        if file.take(32 * 1024).read_to_string(&mut text).is_err() {
            continue;
        }
        let text = text.replace('\\', "/");
        for part in text.lines().flat_map(|line| line.split('"')) {
            let target = part.strip_prefix("# cmd-shim-target=").unwrap_or(part);
            let Some((_, relative)) = target.rsplit_once("/global/") else {
                continue;
            };
            let Some((version, entry)) = relative.split_once("/node_modules/") else {
                continue;
            };
            if entry.trim_end() != suffix
                || !version.split('/').all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                })
            {
                continue;
            }
            let file = home
                .join("global")
                .join(version)
                .join("node_modules")
                .join(suffix);
            if file.is_file() {
                return Some(file);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_acp::backend;
    use std::fs;

    #[test]
    fn windows_shim_selects_only_the_matching_installed_adapter() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let spec = backend("claude").unwrap();
        let suffix = "@agentclientprotocol/claude-agent-acp/dist/index.js";
        for (bin, version, prefix) in [
            (home.to_owned(), "5", r"%~dp0\"),
            (home.join("bin"), "v11/abc123", r"%~dp0\..\"),
        ] {
            fs::create_dir_all(&bin).unwrap();
            let cmd = bin.join("claude-agent-acp.cmd");
            let entry = home
                .join("global")
                .join(version)
                .join("node_modules")
                .join(suffix);
            fs::create_dir_all(entry.parent().unwrap()).unwrap();
            fs::write(&entry, "fixture").unwrap();
            fs::write(&cmd, "@echo off\r\nnode.exe other.js %*").unwrap();
            assert!(windows_entry(home, &bin, spec).is_none());
            let relative = format!("global/{version}/node_modules/{suffix}").replace('/', "\\");
            fs::write(&cmd, format!(r#"@node.exe "{prefix}{relative}" %*"#)).unwrap();
            assert_eq!(windows_entry(home, &bin, spec), Some(entry.clone()));
            fs::remove_file(entry).unwrap();
            assert!(windows_entry(home, &bin, spec).is_none());
        }
    }
}
