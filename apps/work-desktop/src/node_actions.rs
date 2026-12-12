//! Shortcuts for the nodes shown in the project sidebar.

use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, ElementId, Entity, FocusHandle, Pixels,
    SharedString, Task, Window, div, prelude::*, px,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
};

use super::{Shell, exit_guard, node_connection, workbench::Workbench};
use crate::{
    data::{AbortRead, ProjectItem},
    icons::remote_node_icon,
};

#[derive(Clone)]
pub(super) enum NodeAction {
    Disconnect(Entity<Shell>),
    Remove(Entity<Shell>),
    RemoveSaved {
        address: String,
        identity: Option<String>,
    },
}

impl NodeAction {
    pub(super) fn target(&self) -> Option<&Entity<Shell>> {
        match self {
            Self::Disconnect(target) | Self::Remove(target) => Some(target),
            Self::RemoveSaved { .. } => None,
        }
    }

    pub(super) fn finish(self, window: &Window, cx: &mut App) {
        let Some(workbench) = Workbench::from_window(window, cx) else {
            return;
        };
        let views = workbench.read(cx).nodes().to_vec();
        let (address, identity) = match &self {
            Self::Disconnect(target) => {
                Workbench::disconnect(target.clone(), window, cx);
                return;
            }
            Self::Remove(target) => {
                let shell = target.read(cx);
                if !views.contains(target)
                    || shell.node.as_ref().is_none_or(crate::data::Node::is_local)
                {
                    return;
                }
                (
                    shell.collaboration_address(),
                    shell.collaboration_identity().map(str::to_owned),
                )
            }
            Self::RemoveSaved { address, identity } => {
                // A newly opened node needs its own unsaved-file check.
                if views
                    .iter()
                    .any(|view| view.read(cx).is_current_node(address, identity.as_deref()))
                {
                    return;
                }
                (Some(address.clone()), identity.clone())
            }
        };
        let Ok(history) = node_connection::forget_node(address.as_deref(), identity.as_deref())
        else {
            workbench.read(cx).active().update(cx, |shell, cx| {
                shell.show_workbench_notice(
                    shell.tr(
                        "无法更新最近连接，节点未移除。",
                        "Could not update recent connections. The node was kept.",
                    ),
                    std::time::Duration::from_secs(5),
                    cx,
                );
            });
            return;
        };
        for view in views {
            view.update(cx, |shell, cx| {
                shell.node_connection.history = history.clone();
                cx.notify();
            });
        }
        if let Self::Remove(target) = self {
            Workbench::disconnect(target, window, cx);
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    name: Option<NameDialog>,
    refresh: Option<Task<()>>,
    pub(super) project_revision: u64,
}

struct NameDialog {
    key: String,
    input: Entity<InputState>,
    focus: FocusHandle,
    error: bool,
}

impl Shell {
    pub(super) fn switch_sidebar_node(
        &mut self,
        target: Entity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.layout.overlay == Some(super::Overlay::Navigation) {
            self.dismiss_drawer(window);
        }
        Workbench::switch_to(target, window, cx, |_, _, _| {});
    }

    pub(super) fn sidebar_node_menu(
        &self,
        row: Div,
        view: Entity<Self>,
        target: &Self,
        cx: &Context<Self>,
    ) -> AnyElement {
        if target.node.is_none() {
            return row.into_any_element();
        }
        let local = target
            .node
            .as_ref()
            .is_some_and(crate::data::Node::is_local);
        let owner = cx.weak_entity();
        let active = view.entity_id() == cx.entity_id();
        let switch_label = if active {
            self.tr("当前节点", "Current Node")
        } else {
            self.tr("切换为当前节点", "Set as Current Node")
        };
        let settings = [
            (
                self.tr("节点信息", "Node Information"),
                Self::open_collaboration_settings as super::workbench_search::Execute,
            ),
            (
                self.tr("模型设置", "Model Settings"),
                Self::open_provider_settings,
            ),
            (
                self.tr("资源管理", "Manage Resources"),
                Self::open_resource_catalog_settings,
            ),
        ];
        let sharing = self.tr("本机共享设置", "Local Sharing Settings");
        let refresh = self.tr("刷新项目与会话", "Refresh Projects and Conversations");
        let copy = self.tr("复制节点地址", "Copy Node Address");
        let rename = self.tr("编辑显示名称", "Edit Display Name");
        let reconnect = if target.remote_online() {
            self.tr("重新连接", "Reconnect")
        } else {
            self.tr("连接", "Connect")
        };
        let disconnect = self.tr("断开连接", "Disconnect");
        let remove = self.tr("移除节点", "Remove Node");
        self.sidebar_row_menu(
            row,
            ("node-actions", view.entity_id()),
            self.tr("节点操作", "Node Actions"),
            move |mut menu, _, _| {
                let target = view.clone();
                let source = owner.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(switch_label)
                            .checked(active)
                            .disabled(active)
                            .on_click(move |_, window, cx| {
                                let _ = source.update(cx, |shell, cx| {
                                    shell.switch_sidebar_node(target.clone(), window, cx)
                                });
                            }),
                    )
                    .separator();
                for (label, action) in settings.into_iter().chain(local.then_some((
                    sharing,
                    Self::open_local_sharing_settings as super::workbench_search::Execute,
                ))) {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        Workbench::switch_to(view.clone(), window, cx, action);
                    }));
                }
                let target = view.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(refresh)
                        .on_click(move |_, _, cx| target.update(cx, Self::refresh_node_catalog)),
                );
                let target = view.clone();
                menu = menu.item(PopupMenuItem::new(copy).on_click(move |_, _, cx| {
                    target.update(cx, Self::copy_sidebar_node_address);
                }));
                let target = view.clone();
                let source = owner.clone();
                menu = menu.item(PopupMenuItem::new(rename).on_click(move |_, window, cx| {
                    let key = target.read(cx).navigation_node_key();
                    let _ = source.update(cx, |shell, cx| shell.edit_node_name(key, window, cx));
                }));
                if !local {
                    let target = view.clone();
                    let source = owner.clone();
                    menu = menu.item(PopupMenuItem::new(reconnect).on_click(
                        move |_, window, cx| {
                            let _ = source.update(cx, |shell, cx| {
                                shell.open_node_reconnect(target.clone(), window, cx)
                            });
                        },
                    ));
                    let target = view.clone();
                    menu = menu.item(PopupMenuItem::new(disconnect).on_click(
                        move |_, window, cx| {
                            exit_guard::node_action(
                                NodeAction::Disconnect(target.clone()),
                                window,
                                cx,
                            )
                        },
                    ));
                    let target = view.clone();
                    menu = menu.separator().item(PopupMenuItem::new(remove).on_click(
                        move |_, window, cx| {
                            exit_guard::node_action(NodeAction::Remove(target.clone()), window, cx)
                        },
                    ));
                }
                menu
            },
        )
        .into_any_element()
    }

    pub(super) fn saved_node_row(
        &self,
        address: String,
        identity: Option<String>,
        inset: Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        let disconnected = self.tr("已断开", "Disconnected");
        let key = identity
            .as_ref()
            .map_or_else(|| format!("address:{address}"), |id| format!("node:{id}"));
        let label = self
            .preferences
            .navigation
            .node_names
            .get(&key)
            .unwrap_or(&address);
        let tooltip = if label == &address {
            format!("{address} · {disconnected}")
        } else {
            format!("{label} · {address} · {disconnected}")
        };
        let row_id = SharedString::from(format!("saved-node:{address}"));
        let palette = self.palette;
        let selected = self.node_connection.targets_address(&address);
        let row = self.navigation_tooltip(
            div()
                .id(row_id.clone())
                .focusable()
                .flex()
                .items_center()
                .gap_1()
                .pl(inset)
                .min_h(px(28.0))
                .rounded(px(6.0))
                .when(selected, |row| row.bg(palette.hover))
                .hover(|row| row.bg(palette.hover))
                .focus(|row| row.bg(palette.hover))
                .in_focus(|row| row.bg(palette.hover))
                .child(remote_node_icon(13.0, palette.muted, false))
                .child(
                    self.text(label.clone(), 12.0, palette.text)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(self.text(disconnected, 11.0, palette.muted).flex_none()),
            tooltip,
        );
        self.node_row_connect_action(
            row_id,
            row,
            cx,
            NodeAction::RemoveSaved {
                address: address.clone(),
                identity: identity.clone(),
            },
            move |shell, window, cx| {
                shell.connect_known_node(address.clone(), identity.clone(), window, cx);
            },
        )
    }

    pub(super) fn node_row_connect_action(
        &self,
        id: impl Into<ElementId>,
        row: gpui::Stateful<Div>,
        cx: &Context<Self>,
        removal: NodeAction,
        connect: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        let label = self.tr("连接", "Connect");
        let source = cx.weak_entity();
        let row = row.child(self.node_connect_button().on_click(cx.listener({
            let connect = connect.clone();
            move |shell, _, window, cx| connect(shell, window, cx)
        })));
        let remove = self.tr("移除节点", "Remove Node");
        let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let source = source.clone();
            let connect = connect.clone();
            let removal = removal.clone();
            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let _ = source.update(cx, |shell, cx| connect(shell, window, cx));
            }))
            .separator()
            .item(PopupMenuItem::new(remove).on_click(move |_, window, cx| {
                exit_guard::node_action(removal.clone(), window, cx);
            }))
        };
        if !self.navigation_keyboard_enabled() {
            return div()
                .id(id)
                .child(row.context_menu(menu))
                .into_any_element();
        }
        self.sidebar_row_menu(row, id, self.tr("节点操作", "Node Actions"), menu)
            .into_any_element()
    }

    fn node_connect_button(&self) -> gpui::Stateful<Div> {
        self.navigation_tooltip(
            self.navigation_control(self.icon_button("node-connect", "refresh-cw", 24.0), true),
            self.tr("重新连接", "Reconnect"),
        )
    }

    pub(super) fn sidebar_node_reconnect(
        &self,
        target: Entity<Self>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.node_connect_button()
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.open_node_reconnect(target.clone(), window, cx)
            }))
    }

    fn copy_sidebar_node_address(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref() else {
            return;
        };
        if node.is_local() {
            let read = node.local_sharing(None);
            cx.spawn(async move |this, cx| {
                let address = read.await.ok().and_then(|(sharing, error)| {
                    (error.is_none() && sharing.listening && sharing.enabled)
                        .then(|| {
                            work_viewmodel::connection::normalize_address(&sharing.public_url, true)
                                .ok()
                        })
                        .flatten()
                });
                let _ = this.update(cx, |shell, cx| shell.finish_copy_node_address(address, cx));
            })
            .detach();
        } else {
            self.finish_copy_node_address(self.collaboration_address(), cx);
        }
    }

    fn finish_copy_node_address(&mut self, address: Option<String>, cx: &mut Context<Self>) {
        let message = if let Some(address) = address {
            cx.write_to_clipboard(ClipboardItem::new_string(address));
            self.tr("已复制节点地址。", "Node address copied.")
        } else {
            self.tr(
                "请先在工作协同中开启节点共享。",
                "Enable node sharing in Collaboration first.",
            )
        };
        self.show_workbench_notice(message, std::time::Duration::from_secs(4), cx);
    }

    fn edit_node_name(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_add_dialog(window);
        let previous = self
            .preferences
            .navigation
            .node_names
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let placeholder = self.tr(
            "留空以恢复默认名称",
            "Leave blank to restore the default name",
        );
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |input, cx| {
            input.set_value(previous, window, cx);
            input.focus(window, cx);
        });
        cx.subscribe_in(&input, window, |shell, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { secondary: false }) {
                shell.save_node_name(window, cx);
            }
        })
        .detach();
        self.node_actions.name = Some(NameDialog {
            key,
            input,
            focus: cx.focus_handle(),
            error: false,
        });
        cx.notify();
    }

    pub(super) fn node_name_dialog_open(&self) -> bool {
        self.node_actions.name.is_some()
    }

    pub(super) fn close_node_name(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.node_actions.name.take().is_none() {
            return false;
        }
        self.focus_composer(window);
        cx.notify();
        true
    }

    fn save_node_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.node_actions.name else {
            return;
        };
        let value = dialog.input.read(cx).value();
        let name = value.trim();
        if name.chars().count() > 50 || name.chars().any(char::is_control) {
            dialog.error = true;
            cx.notify();
            return;
        }
        if name.is_empty() {
            self.preferences.navigation.node_names.remove(&dialog.key);
        } else {
            self.preferences
                .navigation
                .node_names
                .insert(dialog.key.clone(), name.into());
        }
        self.save_device_preferences();
        self.close_node_name(window, cx);
    }

    pub(super) fn node_name_dialog(&self, cx: &Context<Self>) -> Option<Div> {
        let dialog = self.node_actions.name.as_ref()?;
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Input::new(&dialog.input))
            .when(dialog.error, |row| {
                row.child(self.text(
                    self.tr(
                        "名称最多 50 字，且不能包含控制字符。",
                        "Use up to 50 characters with no control characters.",
                    ),
                    12.0,
                    self.palette.danger,
                ))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        self.dialog_button(
                            "cancel-node-name",
                            self.tr("取消", "Cancel"),
                            true,
                            false,
                        )
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.close_node_name(window, cx);
                        })),
                    )
                    .child(
                        self.dialog_button("save-node-name", self.tr("保存", "Save"), true, true)
                            .tab_index(0)
                            .on_click(
                                cx.listener(|shell, _, window, cx| {
                                    shell.save_node_name(window, cx)
                                }),
                            ),
                    ),
            );
        Some(self.add_dialog(
            "node-name-dialog",
            self.tr("编辑显示名称", "Edit Display Name"),
            &dialog.focus,
            content,
        ))
    }

    pub(super) fn cancel_node_catalog_refresh(&mut self) {
        self.node_actions.refresh = None;
    }

    pub(super) fn refresh_node_catalog(&mut self, cx: &mut Context<Self>) {
        if self.node_actions.refresh.is_some() {
            return;
        }
        let Some(node) = &self.node else { return };
        let revision = self.node_actions.project_revision;
        let read = node.read_install_projects(node.resource_client());
        let abort = AbortRead(read.abort_handle());
        self.node_actions.refresh = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            drop(abort);
            let _ = this.update(cx, |shell, cx| {
                shell.node_actions.refresh = None;
                match result {
                    Ok(Ok(projects)) if shell.node_actions.project_revision == revision => shell
                        .merge_node_projects(
                            projects.into_iter().map(ProjectItem::from).collect(),
                            cx,
                        ),
                    Ok(Ok(_)) => shell.refresh_node_catalog(cx),
                    _ => shell.show_workbench_notice(
                        shell.tr("无法刷新节点项目。", "Could not refresh node projects."),
                        std::time::Duration::from_secs(4),
                        cx,
                    ),
                }
                shell.request_session_catalog_refresh();
                cx.notify();
            });
        }));
    }

    pub(super) fn merge_node_projects(
        &mut self,
        projects: Vec<ProjectItem>,
        cx: &mut Context<Self>,
    ) {
        let removed: Vec<_> = self
            .snapshot
            .registered_projects()
            .filter(|(_, existing)| !projects.iter().any(|project| project.id == existing.id))
            .map(|(index, project)| (index, project.id.clone()))
            .collect();
        let selected_changed = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .is_some_and(|existing| {
                projects
                    .iter()
                    .any(|project| project.id == existing.id && project.path != existing.path)
            });
        for project in projects {
            self.upsert_project(project);
        }
        for (index, id) in removed {
            self.apply_project_removal(index, &id, cx);
        }
        if selected_changed {
            self.reset_project_files(cx);
        }
    }
}
