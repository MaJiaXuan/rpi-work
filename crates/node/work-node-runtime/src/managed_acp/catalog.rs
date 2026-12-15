//! Trusted built-in ACP metadata. Remote catalog rows never supply local commands.

pub struct BackendSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub program: &'static str,
    pub install_command: Option<&'static str>,
    pub(crate) args: &'static [&'static str],
    pub(crate) entry: &'static str,
    pub(super) dependencies: &'static [&'static str],
    pub(super) login_args: &'static [&'static str],
}

pub const BACKENDS: &[BackendSpec] = &[
    BackendSpec {
        id: "claude",
        name: "Claude",
        program: "claude-agent-acp",
        args: &[],
        dependencies: &["@agentclientprotocol/claude-agent-acp@0.115.1"],
        entry: "@agentclientprotocol/claude-agent-acp/dist/index.js",
        install_command: Some("npm install -g @agentclientprotocol/claude-agent-acp"),
        login_args: &["auth", "login"],
    },
    BackendSpec {
        id: "codex",
        name: "Codex",
        program: "codex-acp",
        args: &[],
        dependencies: &["@agentclientprotocol/codex-acp@2.13.0"],
        entry: "@agentclientprotocol/codex-acp/dist/index.js",
        install_command: Some("npm install -g @agentclientprotocol/codex-acp"),
        login_args: &["login"],
    },
    BackendSpec {
        id: "opencode",
        name: "OpenCode",
        program: "opencode",
        args: &["acp"],
        dependencies: &["opencode-ai@1.19.6"],
        entry: "opencode-ai/bin/opencode.exe",
        install_command: None,
        login_args: &["auth", "login"],
    },
    BackendSpec {
        id: "pi",
        name: "Pi",
        program: "pi-acp",
        args: &[],
        dependencies: &["@earendil-works/pi-coding-agent@1.8.0", "pi-acp@0.0.35"],
        entry: "pi-acp/dist/index.js",
        install_command: Some("npm install -g @earendil-works/pi-coding-agent pi-acp"),
        login_args: &[],
    },
];

#[must_use]
pub fn backend(id: &str) -> Option<&'static BackendSpec> {
    BACKENDS.iter().find(|spec| spec.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_actions_use_the_cli_and_never_accept_unknown_commands() {
        use crate::managed_acp::terminal_command;
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        for (id, login) in [
            ("claude", vec!["claude", "auth", "login"]),
            ("codex", vec!["codex", "login"]),
            ("opencode", vec!["opencode", "auth", "login"]),
            ("pi", vec!["pi"]),
        ] {
            assert_eq!(terminal_command(&settings, id, false).unwrap(), login);
            assert_eq!(terminal_command(&settings, id, true).unwrap(), [id]);
        }
        assert!(terminal_command(&settings, "other", false).is_none());
    }

    #[test]
    fn manual_installs_and_managed_packages_agree() {
        for spec in BACKENDS {
            let Some(command) = spec.install_command else {
                continue;
            };
            let packages = spec
                .dependencies
                .iter()
                .map(|dep| dep.rsplit_once('@').unwrap().0)
                .collect::<Vec<_>>();
            assert_eq!(command, format!("npm install -g {}", packages.join(" ")));
        }
    }
}
