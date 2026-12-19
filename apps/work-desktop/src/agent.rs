//! Native launcher for sessions owned by the supervised desktop node.
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    process::Command,
};
use work_host::{DESKTOP_AGENT_LIBRARY_ENV, LaunchOverrides};

mod probes;
pub(crate) mod signaling;

pub(crate) const EXTENSION: &[u8] = include_bytes!(env!("RPI_WORK_DESKTOP_AGENT"));
pub(crate) const SYSTEM_PROMPT_ENV: &str = "RPI_RPC_DEFAULT_CLIENT_SYSTEM_PROMPT";
pub(crate) const SYSTEM_PROMPT: &str = include_str!("agent/system_prompt.md");

pub(crate) fn node_options() -> std::io::Result<LaunchOverrides> {
    let runtime_launcher = std::env::var_os(DESKTOP_AGENT_LIBRARY_ENV)
        .map(|_| std::env::current_exe())
        .transpose()?;
    let mut options = LaunchOverrides {
        runtime_launcher,
        ..LaunchOverrides::default()
    };
    #[cfg(unix)]
    if let (Some(runtime), Some(extension)) = (
        std::env::var_os("RPI_WORK_RPI_BIN").map(PathBuf::from),
        std::env::var_os(DESKTOP_AGENT_LIBRARY_ENV).map(PathBuf::from),
    ) {
        let runtime = work_host::setup::session_runtime_path(runtime, &extension);
        if let Some((socket, session_dir)) =
            crate::host_mode::ensure_shared_host(&runtime, &extension)
                .map_err(std::io::Error::other)?
        {
            options.local_host_socket = Some(socket);
            options.local_host_session_dir = Some(session_dir);
        }
    }
    options.http.strict_security_mode =
        std::env::var_os(work_host::node_client::STRICT_SECURITY_ENV)
            .is_some_and(|value| value == "1");
    if std::env::var_os("RPI_NODE_EASYTIER").is_some_and(|value| value == "1") {
        options.http.private_pairing = signaling::load().transpose();
    }
    Ok(options)
}

fn legacy_rpc(args: &[OsString]) -> bool {
    let rpc = args
        .windows(2)
        .any(|pair| pair[0] == "--mode" && pair[1] == "rpc");
    // Native exact selections describe the full resource set. The native CLI
    // rejects an explicit extension flag alongside a configuration or transition.
    rpc && !args.iter().any(|arg| {
        matches!(
            arg.as_encoded_bytes().split(|b| *b == b'=').next(),
            Some(b"--resource-config" | b"--resource-transition")
        )
    })
}

pub(crate) fn forward(extension: &OsStr) -> Result<i32, String> {
    let runtime = std::env::var_os("RPI_WORK_RPI_BIN")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("Missing native runtime for the desktop session launcher")?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let runtime = work_host::setup::session_runtime_path(runtime, std::path::Path::new(extension));
    if args
        .windows(2)
        .any(|pair| pair[0] == "--mode" && pair[1] == "rpc")
    {
        crate::host_mode::launch(&runtime, &args, std::path::Path::new(extension))?;
    }
    let mut command = Command::new(&runtime);
    command
        .args(&args)
        .env_remove(DESKTOP_AGENT_LIBRARY_ENV)
        .env_remove(SYSTEM_PROMPT_ENV)
        .env_remove(desktop_tools_protocol::ENV);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    if let Some(result) = probes::forward(&mut command, &args, std::path::Path::new(extension)) {
        return result;
    }
    if legacy_rpc(&args) {
        command.arg("--extension").arg(extension);
        command.env(SYSTEM_PROMPT_ENV, SYSTEM_PROMPT);
        if let Some(parent) = std::path::Path::new(extension).parent() {
            command.env(
                desktop_tools_protocol::ENV,
                parent.join(desktop_tools_protocol::DIRECTORY),
            );
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        Err(command.exec().to_string())
    }
    #[cfg(windows)]
    {
        command
            .status()
            .map(|status| status.code().unwrap_or(1))
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_the_extension_only_to_legacy_rpc_processes() {
        for (args, expected) in [
            (&["--mode", "rpc", "--session-id", "existing"][..], true),
            (&["--mode", "rpc", "--fork", "previous"][..], true),
            (
                &["--mode", "rpc", "--resource-config=selection.json"][..],
                false,
            ),
            (
                &["--mode", "rpc", "--resource-transition=next.json"][..],
                false,
            ),
            (
                &["--mode", "rpc", "--resource-config", "exact.json"][..],
                false,
            ),
            (
                &["--mode", "rpc", "--resource-transition", "next.json"][..],
                false,
            ),
            (&["extension", "list"][..], false),
        ] {
            assert_eq!(
                legacy_rpc(&args.iter().map(OsString::from).collect::<Vec<_>>()),
                expected,
                "{args:?}"
            );
        }
    }
}
