//! Help is a regular local conversation in a reusable scratch project.

use std::{path::Path, time::Duration};

use gpui::{Context, Window, prelude::*};

use super::{
    SessionCreation, Shell,
    collaboration::other_nodes,
    project_management::{Registration, ResultState},
    workbench::Workbench,
};

// Register only this child directory. Never use a project name to identify it:
// another project may have the same name, and the user can rename this one.
pub(super) fn scratch_directory(root: &Path) -> std::io::Result<String> {
    let path = root.join("scratch");
    std::fs::create_dir_all(&path)?;
    if !path.symlink_metadata()?.is_dir() {
        return Err(std::io::Error::other("Invalid scratch project directory"));
    }
    path.into_os_string().into_string().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid scratch project path",
        )
    })
}

impl Shell {
    pub(super) fn sidebar_help_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = !self.help_pending && !self.creation.in_flight();
        self.navigation_tooltip(
            self.navigation_control(
                self.icon_button("desktop-help", "circle-help", 30.0),
                enabled,
            )
            .h(gpui::px(30.0))
            .when(enabled, |button| {
                button.on_click(cx.listener(|shell, _, window, cx| shell.open_help(window, cx)))
            })
            .when(!enabled, |button| button.opacity(0.6).cursor_default()),
            format!(
                "{} · {}",
                self.tr("使用帮助", "Help"),
                self.tr(
                    "在本机临时项目中新建并保留对话",
                    "Start a saved conversation in the local scratch project",
                )
            ),
        )
    }

    fn open_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.node.as_ref().is_some_and(crate::data::Node::is_local) {
            self.start_local_help(window, cx);
        } else if let Some(local) = other_nodes(window, Some(cx.entity_id()), cx)
            .into_iter()
            .find(|node| node.local)
        {
            self.dismiss_drawer(window);
            Workbench::switch_to(local.view, window, cx, Self::start_local_help);
        } else {
            self.show_workbench_notice(
                self.tr(
                    "请先连接本机节点，再使用帮助。",
                    "Connect the local node to use Help.",
                ),
                Duration::from_secs(5),
                cx,
            );
        }
    }

    fn start_local_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.help_pending || !self.navigation_keyboard_enabled() {
            return;
        }
        if let Some(reason) = self.project_registration_blocker() {
            self.show_workbench_notice(reason, Duration::from_secs(5), cx);
            return;
        }
        let Some(node) = self
            .node
            .as_ref()
            .filter(|node| node.is_local() && !self.local_node_unavailable())
        else {
            self.show_workbench_notice(
                self.tr("本机节点不可用。", "Local node unavailable."),
                Duration::from_secs(5),
                cx,
            );
            return;
        };
        let revision = self.navigation_revision;
        let work = node.register_project(Registration::Scratch {
            name: self.tr("临时项目", "Scratch Project").into(),
        });
        self.help_pending = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |shell, window, cx| {
                shell.help_pending = false;
                cx.notify();
                let follow = Workbench::shows(cx.entity_id(), window, cx)
                    && shell.navigation_revision == revision
                    && shell.navigation_keyboard_enabled();
                let failure = match result {
                    Ok(ResultState::Registered(project)) => {
                        let index = shell.upsert_project(project.into());
                        if follow && shell.project_registration_blocker().is_none() {
                            let id = shell.snapshot.projects[index].id.clone();
                            let node = shell.navigation_node_key();
                            if shell.preferences.navigation.archived(&node, &id) {
                                shell.set_project_archived(node, &id, false, cx);
                            }
                            shell.exit_inspector_fullscreen(window);
                            shell.reveal_project_navigation(index);
                            shell.create_project_session(index, SessionCreation::Help, window, cx);
                        }
                        return;
                    }
                    Ok(ResultState::Rejected(error) | ResultState::Unverified(_, Some(error))) => {
                        error
                    }
                    Ok(ResultState::InvalidDirectory | ResultState::Unverified(_, None)) => shell
                        .tr(
                            "请检查本机目录权限和节点连接。",
                            "Check local folder permissions and the node connection.",
                        )
                        .into(),
                    Err(error) => error.to_string(),
                };
                if follow {
                    let title = shell.tr("无法打开临时项目", "Could not open the scratch project");
                    shell.show_workbench_notice(
                        format!("{title} · {failure}"),
                        Duration::from_secs(6),
                        cx,
                    );
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_reuses_its_own_project_without_clearing_files() {
        let root = tempfile::tempdir().unwrap();
        let first = scratch_directory(root.path()).unwrap();
        assert_eq!(Path::new(&first).parent(), Some(root.path()));
        let file = Path::new(&first).join("note.txt");
        std::fs::write(&file, "saved").unwrap();
        assert_eq!(scratch_directory(root.path()).unwrap(), first);
        assert_eq!(std::fs::read_to_string(file).unwrap(), "saved");
    }

    #[test]
    #[ignore = "requires a desktop-enabled RPI_WORK_SMOKE_BIN and an isolated RPI_WORK_CONFIG_DIR"]
    fn scratch_sessions_share_one_project_and_can_be_reopened() {
        use work_client::WorkspaceClient;
        let executable = std::path::PathBuf::from(std::env::var_os("RPI_WORK_SMOKE_BIN").unwrap());
        let root = tempfile::tempdir_in(std::env::var_os("RPI_WORK_CONFIG_DIR").unwrap()).unwrap();
        let data = root.path().join("node");
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let client = WorkspaceClient::local_rpc(executable.clone(), data.clone()).unwrap();
                let mut ids = Vec::new();
                for _ in 0..2 {
                    let request = Registration::Scratch {
                        name: "Scratch Project".into(),
                    };
                    let ResultState::Registered(project) = request.run(&client).await else {
                        panic!("scratch registration failed");
                    };
                    ids.push(
                        client
                            .create_session_with_backend(Some(&project.id), "rpi")
                            .await
                            .unwrap(),
                    );
                }
                assert_ne!(ids[0], ids[1]);
                drop(client);
                let reopened = WorkspaceClient::local_rpc(executable, data).unwrap();
                let projects = reopened.projects().await.unwrap();
                assert_eq!(projects.len(), 1);
                for id in ids {
                    let summary = reopened.open_session(&id).await.unwrap();
                    assert_eq!(summary.project_id.as_deref(), Some(projects[0].id.as_str()));
                    let tools = reopened.active_tools_state(&id).await.unwrap();
                    for expected in ["desktop-tools", "desktop-docs"] {
                        assert!(
                            tools.iter().any(|tool| tool == expected),
                            "missing {expected}"
                        );
                    }
                }
            });
    }

    #[cfg(unix)]
    #[test]
    fn help_does_not_register_a_redirected_folder() {
        let root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(root.path(), root.path().join("scratch")).unwrap();
        assert!(scratch_directory(root.path()).is_err());
    }
}
