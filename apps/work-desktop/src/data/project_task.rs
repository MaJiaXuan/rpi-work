//! Fixed test commands shared by project panels and integration verification.
use serde::Deserialize;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::Stdio;
use std::{path::Path, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Suite {
    Git,
    Cargo,
    Npm,
    Python,
}
impl Suite {
    fn command(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Git => (
                "git",
                &[
                    "diff",
                    "--cached",
                    "--check",
                    "--no-ext-diff",
                    "--no-textconv",
                ],
            ),
            Self::Cargo => ("cargo", &["test", "--locked", "--offline"]),
            Self::Npm => ("npm", &["--offline", "test"]),
            Self::Python => ("python3", &["-B", "-m", "unittest", "discover", "-v"]),
        }
    }
    pub(crate) fn label(self) -> String {
        let (name, args) = self.command();
        format!("{name} {}", args.join(" "))
    }
}
async fn drain(mut reader: impl AsyncRead + Unpin) -> String {
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > 4096 {
            bytes.drain(..bytes.len() - 4096);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
pub(crate) type Outcome = (&'static str, Option<i32>, String);
pub(crate) async fn run(root: &Path, suite: Suite, deadline: Duration) -> Result<Outcome, String> {
    let manifest = match suite {
        Suite::Npm => Some("package.json"),
        Suite::Cargo => Some("Cargo.toml"),
        _ => None,
    };
    if let Some(name) = manifest
        && !root
            .join(name)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    {
        return Err(format!("项目目录缺少 {name}，未执行。"));
    }
    let (program, args) = suite.command();
    let mut process = tokio::process::Command::new(program);
    process
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("CI", "true")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NO_COLOR", "1");
    // Finder launches often omit user toolchains. Only search absolute host paths.
    #[cfg(unix)]
    {
        let mut paths = Vec::new();
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            paths.extend([home.join(".cargoc/bin"), home.join(".cargo/bin")]);
        }
        if let Some(path) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&path));
        }
        paths.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
        let path = std::env::join_paths(paths.iter().filter(|p| p.is_absolute()))
            .map_err(|_| "桌面 PATH 无效。")?;
        process.env("PATH", path);
    }
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("GIT_") && name != "GIT_TERMINAL_PROMPT"
            || name.starts_with("RPI_")
            || name.ends_with("_TOKEN")
            || name.ends_with("_API_KEY")
            || name.ends_with("_SECRET")
            || name.ends_with("_PASSWORD")
            || name == "CARGO_TARGET_DIR"
        {
            process.env_remove(key);
        }
    }
    #[cfg(unix)]
    process.process_group(0);
    let mut child = process
        .spawn()
        .map_err(|e| format!("无法启动 {program}，请检查桌面环境的 PATH。{e}"))?;
    let mut stdout = tokio::spawn(drain(child.stdout.take().unwrap()));
    let mut stderr = tokio::spawn(drain(child.stderr.take().unwrap()));
    let result = tokio::time::timeout(deadline, child.wait()).await;
    let (status, code) = match result {
        Ok(Ok(exit)) => (
            if exit.success() { "passed" } else { "failed" },
            exit.code(),
        ),
        other => {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                // SAFETY: the child heads its own process group and has not been reaped.
                unsafe {
                    libc::killpg(pid as i32, libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            (if other.is_err() { "timeout" } else { "error" }, None)
        }
    };
    let logs = tokio::time::timeout(Duration::from_secs(2), async {
        let out = (&mut stdout).await.unwrap_or_default();
        let err = (&mut stderr).await.unwrap_or_default();
        format!("{out}\n{err}")
    })
    .await
    .unwrap_or_else(|_| {
        stdout.abort();
        stderr.abort();
        "输出流未关闭，日志不可用。".into()
    });
    if matches!(suite, Suite::Python)
        && matches!(code, Some(0 | 5))
        && logs.lines().any(|line| line.starts_with("Ran 0 tests in "))
    {
        return Ok((
            "error",
            code,
            format!("{logs}\n未发现 Python 测试，请检查目录。"),
        ));
    }
    Ok((status, code, logs))
}
