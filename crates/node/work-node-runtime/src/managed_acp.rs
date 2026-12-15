//! Per-user ACP installations shared by the desktop installer and its local node.

pub(crate) mod setup;
use crate::runtime::AcpClient;
use serde::{Deserialize, Serialize};
pub use setup::{Check, check_connection, pi_providers, select_pi_provider, terminal_command};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

struct Package {
    dependencies: &'static [&'static str],
    entry: &'static str,
    args: &'static [&'static str],
}

fn package(id: &str) -> Option<Package> {
    let (dependencies, entry, args): (&[&str], _, &[&str]) = match id {
        "claude" => (
            &["@agentclientprotocol/claude-agent-acp@0.115.1"],
            "@agentclientprotocol/claude-agent-acp/dist/index.js",
            &[],
        ),
        "codex" => (
            &["@agentclientprotocol/codex-acp@2.13.0"],
            "@agentclientprotocol/codex-acp/dist/index.js",
            &[],
        ),
        "opencode" => (
            &["opencode-ai@1.19.6"],
            "opencode-ai/bin/opencode.exe",
            &["acp"],
        ),
        "pi" => (
            &["@earendil-works/pi-coding-agent@1.8.0", "pi-acp@0.0.35"],
            "pi-acp/dist/index.js",
            &[],
        ),
        _ => return None,
    };
    Some(Package {
        dependencies,
        entry,
        args,
    })
}

#[derive(Deserialize, Serialize)]
struct Installed {
    directory: String,
    node: PathBuf,
}

pub(crate) struct Launch {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub path: OsString,
}

impl Installed {
    fn launch(&self, root: &Path, package: &Package) -> Option<Launch> {
        let name = self.directory.strip_prefix("install-")?;
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return None;
        }
        if !self.node.is_absolute() || !self.node.is_file() {
            return None;
        }
        let modules = root.join(&self.directory).join("node_modules");
        let entry = modules.join(package.entry);
        if !entry.is_file() {
            return None;
        }
        let path = with_path([modules.join(".bin"), self.node.parent()?.to_owned()])?;
        let (executable, mut args) = if entry.extension().is_some_and(|ext| ext == "js") {
            (self.node.clone(), vec![entry.to_str()?.to_owned()])
        } else {
            (entry, Vec::new())
        };
        args.extend(package.args.iter().map(|arg| (*arg).to_owned()));
        Some(Launch {
            executable,
            args,
            path,
        })
    }
}

fn with_path(extra: impl IntoIterator<Item = PathBuf>) -> Option<OsString> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(extra.into_iter().chain(std::env::split_paths(&path))).ok()
}

fn root(settings: &Path, id: &str) -> Option<PathBuf> {
    settings
        .parent()
        .filter(|parent| parent.is_absolute())
        .map(|parent| parent.join("agents").join(id))
}

pub(crate) fn launch(settings: &Path, id: &str) -> Option<Launch> {
    let package = package(id)?;
    let root = root(settings, id)?;
    let installed: Installed =
        serde_json::from_reader(File::open(root.join("active.json")).ok()?.take(16 * 1024)).ok()?;
    installed.launch(&root, &package)
}

#[cfg(any(windows, test))]
pub(crate) fn adapter_entry(id: &str) -> Option<&'static str> {
    let entry = package(id)?.entry;
    Path::new(entry)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
        .then_some(entry)
}

pub(crate) fn node_bin_dirs() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut roots: Vec<_> = std::env::split_paths(&path).collect();
    #[cfg(target_os = "macos")]
    roots.extend(
        [
            "/opt/homebrew/bin",
            "/opt/homebrew/opt/node/bin",
            "/opt/homebrew/opt/node@22/bin",
            "/usr/local/bin",
            "/usr/local/opt/node/bin",
            "/usr/local/opt/node@22/bin",
        ]
        .map(PathBuf::from),
    );
    #[cfg(all(unix, not(target_os = "macos")))]
    roots.extend(["/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    #[cfg(windows)]
    roots.extend(std::env::var_os("ProgramFiles").map(|dir| PathBuf::from(dir).join("nodejs")));
    roots.retain(|dir| dir.is_absolute());
    roots
}

fn node_installations() -> impl Iterator<Item = (PathBuf, PathBuf)> {
    node_bin_dirs().into_iter().filter_map(|root| {
        let node = root.join(format!("node{}", std::env::consts::EXE_SUFFIX));
        if !node.is_file() {
            return None;
        }
        let resolved = node.canonicalize().ok()?;
        let bin = resolved.parent()?;
        let npm = [
            root.join("node_modules/npm/bin/npm-cli.js"),
            bin.join("../lib/node_modules/npm/bin/npm-cli.js"),
            root.join("npm").canonicalize().unwrap_or_default(),
        ]
        .into_iter()
        .find(|path| path.file_name().is_some_and(|name| name == "npm-cli.js") && path.is_file())?;
        Some((node, npm))
    })
}

async fn node_and_npm() -> Option<(PathBuf, PathBuf)> {
    let mut seen = std::collections::HashSet::new();
    for (node, npm) in node_installations() {
        if !seen.insert(node.clone()) {
            continue;
        }
        let output = tokio::time::timeout(
            Duration::from_secs(3),
            rpi_extcore::process::background_command(&node)
                .arg("--version")
                .kill_on_drop(true)
                .output(),
        )
        .await;
        if let Ok(Ok(output)) = output
            && output.status.success()
            && std::str::from_utf8(&output.stdout)
                .ok()
                .and_then(|text| semver::Version::parse(text.trim().strip_prefix('v')?).ok())
                .is_some_and(|version| version >= semver::Version::new(22, 19, 0))
        {
            return Some((node, npm));
        }
    }
    None
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("Unknown Agent")]
    Unknown,
    #[error("Cannot locate WorkrPi settings directory")]
    Settings,
    #[error("Node.js 22.19 or later with npm is required")]
    Node,
    #[error("This Agent is already being installed")]
    Busy,
    #[error("npm installation timed out")]
    Timeout,
    #[error("npm installation failed ({0})")]
    Npm(std::process::ExitStatus),
    #[error("Invalid npm source: {0}")]
    Registry(String),
    #[error("ACP initialization failed: {0}")]
    Handshake(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Installs a built-in Agent for the current user and publishes it after its ACP handshake.
pub async fn install(settings: &Path, id: &str) -> Result<(), InstallError> {
    let package = package(id).ok_or(InstallError::Unknown)?;
    let root = root(settings, id).ok_or(InstallError::Settings)?;
    fs::create_dir_all(&root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("install.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock).map_err(|error| {
        if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
            InstallError::Busy
        } else {
            error.into()
        }
    })?;
    if launch(settings, id).is_some() {
        return Ok(());
    }
    let (node, npm) = node_and_npm().await.ok_or(InstallError::Node)?;
    let staging =
        install_npm_dependencies(settings, &root, &node, &npm, package.dependencies).await?;
    let installed = Installed {
        directory: staging
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(InstallError::Settings)?
            .to_owned(),
        node,
    };
    let launch = installed
        .launch(&root, &package)
        .ok_or_else(|| InstallError::Handshake("Missing Agent entry point".into()))?;
    let client = tokio::time::timeout(
        Duration::from_secs(35),
        AcpClient::spawn_with_path(
            &launch.executable,
            &launch.args,
            staging.path(),
            Some(&launch.path),
        ),
    )
    .await
    .map_err(|_| InstallError::Handshake("Connection timed out".into()))?
    .map_err(|error| InstallError::Handshake(error.to_string()))?;
    let _ = client.stop().await;
    let mut marker = tempfile::NamedTempFile::new_in(&root)?;
    serde_json::to_writer(&mut marker, &installed).map_err(std::io::Error::other)?;
    marker.flush()?;
    marker.as_file().sync_all()?;
    marker
        .persist(root.join("active.json"))
        .map_err(|error| error.error)?;
    let _ = staging.keep();
    Ok(())
}

async fn install_npm_dependencies(
    settings: &Path,
    root: &Path,
    node: &Path,
    npm: &Path,
    dependencies: &[&str],
) -> Result<tempfile::TempDir, InstallError> {
    let network = work_downloads::NetworkSettings::read_desktop(settings);
    let configured = network
        .url("RPI_WORK_NPM_REGISTRY_URL")
        .map_err(InstallError::Registry)?;
    let mut registries = Vec::new();
    if let Some(url) = configured {
        registries.push(url.to_string());
    }
    registries.push("https://registry.npmmirror.com/".to_owned());
    registries.push("https://registry.npmjs.org/".to_owned());
    let mut installed_stage = None;
    let mut failure = InstallError::Timeout;
    for (index, registry) in registries.iter().enumerate() {
        if registries[..index].contains(registry) {
            continue;
        }
        let staging = tempfile::Builder::new()
            .prefix("install-")
            .tempdir_in(root)?;
        let attempt = tokio::time::timeout(
            Duration::from_secs(300),
            rpi_extcore::process::background_command(node)
                .arg(npm)
                .args([
                    "install",
                    "--no-save",
                    "--no-audit",
                    "--no-fund",
                    "--engine-strict",
                    "--fetch-retries=1",
                    "--registry",
                ])
                .arg(registry)
                .arg("--prefix")
                .arg(staging.path())
                .args(dependencies)
                .current_dir(staging.path())
                .envs(network.command_env())
                .env(
                    "PATH",
                    with_path(node.parent().map(Path::to_path_buf)).ok_or(InstallError::Node)?,
                )
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await;
        match attempt {
            Ok(Ok(status)) if status.success() => {
                installed_stage = Some(staging);
                break;
            }
            Ok(Ok(status)) => failure = InstallError::Npm(status),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => failure = InstallError::Timeout,
        }
    }
    installed_stage.ok_or(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_published_installations_supply_launch_commands() {
        let fixture = tempfile::tempdir().unwrap();
        let settings = fixture.path().join("settings.json");
        let node = fixture.path().join("node.exe");
        fs::write(&node, []).unwrap();
        for id in ["codex", "opencode"] {
            let root = root(&settings, id).unwrap();
            let entry = root
                .join("install-test/node_modules")
                .join(package(id).unwrap().entry);
            fs::create_dir_all(entry.parent().unwrap()).unwrap();
            fs::write(&entry, []).unwrap();
            assert!(launch(&settings, id).is_none());
            let installed = Installed {
                directory: "install-test".into(),
                node: node.clone(),
            };
            serde_json::to_writer(File::create(root.join("active.json")).unwrap(), &installed)
                .unwrap();
            let launch = launch(&settings, id).unwrap();
            if id == "opencode" {
                assert_eq!(launch.executable, entry);
                assert_eq!(launch.args, ["acp"]);
            } else {
                assert_eq!(launch.executable, node);
                assert_eq!(launch.args, [entry.to_str().unwrap()]);
            }
        }
    }
}
