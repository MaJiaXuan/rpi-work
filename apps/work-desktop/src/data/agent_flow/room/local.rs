//! A private, batch-scoped Mess instance. Only the host chooses the executable,
//! state directory and listener. Invitations never enter argv or the panel.
use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
};

pub(super) struct Local {
    server: Mutex<Child>,
    dir: tempfile::TempDir,
}
impl Local {
    pub(super) fn directory(&self) -> Result<PathBuf, String> {
        let mut child = self
            .server
            .lock()
            .map_err(|_| "本机 Mess 服务状态不可用。")?;
        if !matches!(child.try_wait(), Ok(None)) {
            return Err("本机 Mess 已退出，请断开后重新创建。".into());
        }
        Ok(self.dir.path().to_owned())
    }
}
impl Drop for Local {
    fn drop(&mut self) {
        // Closing the lease pipe also stops the Unix server if the desktop exits.
        if let Ok(child) = self.server.get_mut() {
            drop(child.stdin.take());
        }
    }
}

fn executable() -> Result<PathBuf, String> {
    #[cfg(test)]
    let path = std::env::var_os("FLOW_FIXTURE_MESS").map(PathBuf::from);
    #[cfg(not(test))]
    let path = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(format!("rpi-mess{}", std::env::consts::EXE_SUFFIX)));
    path.filter(|p| p.is_absolute() && p.is_file() && !p.is_symlink())
        .ok_or_else(|| "未找到随桌面提供的 rpi-mess，可连接已有房间。".into())
}
fn command(program: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("RPI_MESS_STATE_DIR", dir)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}
async fn admin(bin: &Path, dir: &Path, args: &[&str]) -> Result<Value, String> {
    let out = command(bin, dir)
        .args(args)
        .output()
        .await
        .map_err(|_| "无法执行本机 Mess。")?;
    if !out.status.success() {
        return Err("本机 Mess 建房或邀请失败。".into());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "本机 Mess 回执格式无效。".into())
}
fn serve(bin: &Path, dir: &Path) -> Result<Child, String> {
    #[cfg(unix)]
    let mut cmd = {
        // Mess 0.1.5 has no shutdown-on-EOF flag. The fixed supervisor reads
        // only the parent's pipe. No shell source is constructed from inputs.
        let mut cmd = command(Path::new("/bin/sh"), dir);
        cmd.arg("-c")
            .arg(
                r#"
            "$1" serve --listen 127.0.0.1:0 </dev/null &
            server=$!
            trap 'exit 1' CHLD
            read -r ignored
            trap - CHLD
            kill -TERM "$server" 2>/dev/null
            wait "$server"
        "#,
            )
            .arg("flow-mess")
            .arg(bin)
            .stdin(Stdio::piped())
            .kill_on_drop(false);
        cmd
    };
    #[cfg(not(unix))]
    let mut cmd = {
        let mut cmd = command(bin, dir);
        cmd.args(["serve", "--listen", "127.0.0.1:0"]);
        cmd
    };
    cmd.spawn().map_err(|_| "无法启动本机 Mess 服务。".into())
}

pub(super) async fn create(count: usize) -> Result<(Option<Room>, Value), String> {
    let bin = executable()?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("rpi-flow-mess-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder
        .tempdir()
        .map_err(|_| "无法创建本机 Mess 临时目录。")?;
    let root = dir.path();
    let created: rpi_mess::wire::Room =
        serde_json::from_value(admin(&bin, root, &["create", "本机团队"]).await?)
            .map_err(|_| "建房回执无效。")?;
    let id = created.id.to_string();
    let mut server = serve(&bin, root)?;
    let stdout = server.stdout.take().ok_or("未收到 Mess 启动回执。")?;
    let mut line = String::new();
    BufReader::new(stdout.take(4096))
        .read_line(&mut line)
        .await
        .map_err(|_| "读取 Mess 启动回执失败。")?;
    let ready: Value = serde_json::from_str(&line).map_err(|_| "本机 Mess 启动失败。")?;
    let origin = client::parse_origin(ready["origin"].as_str().unwrap_or_default())?;
    if origin.scheme() != "http"
        || origin.host_str() != Some("127.0.0.1")
        || origin.port().is_none()
        || ready["lanDiscoveryPort"] != Value::Null
    {
        return Err("Mess 未使用本机回环地址。".into());
    }
    let api = Client::new()?;
    for n in 0..=count {
        let mut args = vec!["invite", &id, "--ttl", "60"];
        let (kind, name, dest) = if n == 0 {
            (MemberKind::Human, "本机用户".to_owned(), root.to_owned())
        } else {
            args.push("--agent");
            (
                MemberKind::Agent,
                format!("Worker {n}"),
                worker_dir(root, n - 1),
            )
        };
        let receipt = admin(&bin, root, &args).await?;
        let invite: Uuid =
            serde_json::from_value(receipt["invite"].clone()).map_err(|_| "Mess 邀请无效。")?;
        let member = api
            .join(origin.clone(), invite, name)
            .await
            .map_err(|_| "无法加入本机 Mess 房间。")?;
        if member.room.id != created.id || member.member.kind != kind {
            return Err("Mess 返回的成员不匹配。".into());
        }
        client::save(&dest, &member).map_err(|_| "保存本机临时成员失败。")?;
    }
    let local = Arc::new(Local {
        server: Mutex::new(server),
        dir,
    });
    let identity = Identity::load_in(created.id, MemberKind::Human, Some(local))?.0;
    let result = connect(identity).await?;
    if !result.0.as_ref().is_some_and(|r| r.peers.len() == count) {
        return Err("成员匹配不完整，已取消本机建房。".into());
    }
    Ok(result)
}
