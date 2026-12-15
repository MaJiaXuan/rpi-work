//! Resolve one launch command for the node catalog, connection probe and session startup.
use super::pnpm;
use crate::{
    managed_acp::{self, BACKENDS, BackendSpec, setup},
    runtime::{AcpClient, RuntimeError},
    workspace::{WorkspaceError, unsupported},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
};
use work_node_api::api::AgentBackendOption;

struct Command {
    executable: PathBuf,
    args: Vec<String>,
    path: Option<OsString>,
    managed: bool,
}

pub(super) fn executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        // npm also installs extensionless shell wrappers. They are not directly
        // executable by CreateProcess; advertise only native .exe entry points.
        path.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

#[allow(clippy::manual_find)]
fn resolve(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    let candidates = if path.is_absolute() {
        vec![path.to_owned()]
    } else if path.components().count() == 1 {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .map(|p| p.join(path))
            .collect()
    } else {
        return None;
    };
    for candidate in candidates {
        if executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        if candidate.extension().is_none() {
            let exe = candidate.with_extension("exe");
            if executable(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesktopSettings {
    #[serde(default)]
    agent_cli_paths: HashMap<String, String>,
}

fn read_desktop_settings(path: &Path) -> Option<DesktopSettings> {
    const MAX_BYTES: usize = 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()
}

pub(super) fn desktop_settings_path() -> Option<PathBuf> {
    std::env::var_os(work_downloads::DESKTOP_SETTINGS_ENV).map(PathBuf::from)
}

pub(super) fn require_backend(id: &str) -> Result<&'static BackendSpec, WorkspaceError> {
    managed_acp::backend(id).ok_or_else(|| unsupported("unknown agent backend", id))
}

fn from_settings(spec: &BackendSpec, path: Option<&Path>) -> Result<Command, String> {
    let settings = path.and_then(read_desktop_settings).unwrap_or_default();
    resolve_command(
        spec,
        settings.agent_cli_paths.get(spec.id).map(String::as_str),
        path,
    )
}

fn resolve_command(
    spec: &BackendSpec,
    configured: Option<&str>,
    settings: Option<&Path>,
) -> Result<Command, String> {
    let prefix = format!("RPI_WORK_{}_ACP", spec.id.to_ascii_uppercase());
    let bin = std::env::var_os(format!("{prefix}_BIN"));
    let args = std::env::var_os(format!("{prefix}_ARGS"));
    let automatic = configured.is_none() && bin.is_none();
    if automatic
        && args.is_none()
        && let Some(launch) = settings.and_then(|path| managed_acp::launch(path, spec.id))
    {
        return Ok(Command {
            executable: launch.executable,
            args: launch.args,
            path: Some(launch.path),
            managed: true,
        });
    }
    let program = configured
        .or_else(|| bin.as_deref().and_then(std::ffi::OsStr::to_str))
        .unwrap_or(spec.program);
    let args = match args.and_then(|value| value.into_string().ok()) {
        Some(value) => serde_json::from_str::<Vec<String>>(&value)
            .map_err(|_| format!("{prefix}_ARGS must be a JSON string array"))?,
        None => spec.args.iter().map(|arg| (*arg).to_owned()).collect(),
    };
    let found = match configured.map(Path::new) {
        Some(path) => (path.is_absolute() && executable(path)).then(|| path.to_owned()),
        None => resolve(program),
    };
    // A child PATH alone never implies a managed installation or provider access.
    if let Some(mut launch) = pnpm::launch(spec, found.as_deref(), automatic) {
        launch.args.extend(args);
        return Ok(Command {
            executable: launch.executable,
            args: launch.args,
            path: Some(launch.path),
            managed: false,
        });
    }
    let executable = found.ok_or_else(|| if configured.is_some() {
        format!("Configured CLI path {program:?} is not an executable file")
    } else {
        format!("Executable {program:?} not found on PATH or in pnpm global bins (or not a safe native executable); set {prefix}_BIN and {prefix}_ARGS")
    })?;
    Ok(Command {
        executable,
        args,
        path: None,
        managed: false,
    })
}

fn describe(spec: &BackendSpec, command: Result<Command, String>) -> AgentBackendOption {
    AgentBackendOption {
        id: spec.id.into(),
        name: spec.name.into(),
        available: command.is_ok(),
        reason: command.err(),
    }
}

pub(super) fn backends() -> Vec<AgentBackendOption> {
    let path = desktop_settings_path();
    let settings = path
        .as_deref()
        .and_then(read_desktop_settings)
        .unwrap_or_default();
    std::iter::once(AgentBackendOption {
        id: "rpi".into(),
        name: "RPI".into(),
        available: true,
        reason: None,
    })
    .chain(BACKENDS.iter().map(|spec| {
        let configured = settings.agent_cli_paths.get(spec.id).map(String::as_str);
        describe(spec, resolve_command(spec, configured, path.as_deref()))
    }))
    .collect()
}

pub(crate) fn managed_pi(settings: &Path) -> bool {
    managed_acp::backend("pi")
        .is_some_and(|spec| from_settings(spec, Some(settings)).is_ok_and(|cmd| cmd.managed))
}

pub(super) async fn start(
    id: &str,
    cwd: &Path,
    settings: Option<&Path>,
) -> Result<AcpClient, WorkspaceError> {
    let spec = require_backend(id)?;
    let command = from_settings(spec, settings).map_err(RuntimeError::Acp)?;
    let shared = if spec.id == "pi" && command.managed {
        settings.map(setup::pi_profile).transpose()?.flatten()
    } else {
        None
    };
    let env = shared.as_ref().map(setup::PiProfile::env);
    AcpClient::spawn_configured(
        command.executable,
        &command.args,
        cwd,
        command.path.as_deref(),
        env.as_ref().map_or(&[], |v| v.as_slice()),
    )
    .await
    .map_err(WorkspaceError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn advertised_acp_backends_resolve_through_the_same_catalog() {
        let mut advertised = super::super::Manager::backends().into_iter();
        assert_eq!(advertised.next().unwrap().id, "rpi");
        let mut seen = std::collections::HashSet::new();
        for option in advertised {
            assert!(seen.insert(option.id.clone()));
            let spec = require_backend(&option.id).unwrap();
            let settings = desktop_settings_path();
            assert_eq!(
                describe(spec, from_settings(spec, settings.as_deref())),
                option
            );
        }
        assert_eq!(seen.len(), BACKENDS.len());
        assert!(require_backend("unknown-backend").is_err());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn each_backend_uses_only_its_own_configured_cli() {
        let directory = tempfile::tempdir().unwrap();
        let settings_path = directory.path().join("settings.json");
        let executable = |name: &str| {
            let path = directory.path().join(name);
            std::fs::write(&path, b"fixture").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            path
        };
        let claude = executable("Claude custom.exe");
        let codex = executable("Codex custom.exe");
        let missing = directory.path().join("Missing.exe");
        std::fs::write(
            &settings_path,
            serde_json::to_vec(&json!({
                "agentCliPaths": {"claude": claude, "codex": codex, "opencode": missing}
            }))
            .unwrap(),
        )
        .unwrap();
        let settings = read_desktop_settings(&settings_path).unwrap();
        let resolved = |id| {
            let spec = require_backend(id).unwrap();
            resolve_command(
                spec,
                settings.agent_cli_paths.get(id).map(String::as_str),
                None,
            )
        };
        assert_eq!(resolved("claude").unwrap().executable, claude);
        assert_eq!(resolved("codex").unwrap().executable, codex);
        assert!(resolved("opencode").is_err());
        assert_eq!(
            resolved("pi").ok().map(|command| command.executable),
            resolve_command(require_backend("pi").unwrap(), None, None)
                .ok()
                .map(|command| command.executable)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_executable_accepts_only_native_exe_files() {
        let fixture = tempfile::tempdir().unwrap();
        for (name, expected) in [
            ("adapter.exe", true),
            ("adapter.EXE", true),
            ("adapter.cmd", false),
            ("adapter.bat", false),
            ("adapter.ps1", false),
            ("adapter.js", false),
            ("npm", false),
        ] {
            let path = fixture.path().join(name);
            std::fs::write(&path, "npm wrapper fixture").unwrap();
            assert_eq!(executable(&path), expected, "{name}");
        }
        let directory = fixture.path().join("directory.exe");
        std::fs::create_dir(&directory).unwrap();
        assert!(!executable(&directory));
        assert!(!executable(&fixture.path().join("missing.exe")));
    }
}
