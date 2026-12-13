//! One window, one sidebar entry per connected node, and a live shell per conversation column.

use gpui::{App, Context, Entity, EntityId, Render, RenderOnce, Window, prelude::*};
use gpui_component::Root;

use super::Shell;

#[path = "conversation_columns.rs"]
mod columns;

pub(crate) struct Workbench {
    window: gpui::AnyWindowHandle,
    active: Entity<Shell>,
    nodes: Vec<Entity<Shell>>,
    columns: columns::Columns,
}

impl Workbench {
    pub(crate) fn root(view: Entity<Shell>, window: &mut Window, cx: &mut Context<Root>) -> Root {
        let workbench = cx.new(|cx| {
            let mut workbench = Self {
                window: window.window_handle(),
                active: view.clone(),
                nodes: Vec::new(),
                columns: Default::default(),
            };
            workbench.add(view, cx);
            workbench
        });
        Root::new(workbench, window, cx)
    }

    pub(crate) fn from_window(window: &Window, cx: &App) -> Option<Entity<Self>> {
        let root = window.root::<Root>().flatten()?;
        Self::from_root(root.read(cx))
    }

    pub(crate) fn from_root(root: &Root) -> Option<Entity<Self>> {
        root.view().clone().downcast().ok()
    }

    pub(crate) fn active(&self) -> Entity<Shell> {
        self.active.clone()
    }

    pub(crate) fn nodes(&self) -> &[Entity<Shell>] {
        &self.nodes
    }

    pub(crate) fn shows(id: EntityId, window: &Window, cx: &App) -> bool {
        Self::from_window(window, cx)
            .is_some_and(|workbench| workbench.read(cx).active.entity_id() == id)
    }

    pub(super) fn add(&mut self, node: Entity<Shell>, cx: &mut Context<Self>) {
        self.observe_view(&node, cx);
        self.nodes.push(node);
        App::notify(cx, self.active.entity_id());
    }

    fn observe_view(&self, node: &Entity<Shell>, cx: &mut Context<Self>) {
        let workbench = cx.weak_entity();
        node.update(cx, |shell, _| shell.workbench = Some(workbench));
        cx.observe(node, |workbench, updated, cx| {
            if workbench.columns.contains(&updated) {
                cx.notify();
            }
            if updated != workbench.active && workbench.nodes.contains(&updated) {
                App::notify(cx, workbench.active.entity_id());
            }
        })
        .detach();
    }

    pub(super) fn replace(
        previous: Entity<Shell>,
        replacement: Entity<Shell>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(workbench) = Self::from_window(window, cx) else {
            return;
        };
        let was_active = workbench.update(cx, |workbench, cx| {
            let Some(index) = workbench.nodes.iter().position(|node| *node == previous) else {
                return false;
            };
            workbench.add(replacement.clone(), cx);
            workbench.nodes.swap_remove(index);
            workbench.columns.replace(&previous, &replacement);
            workbench.active == previous
        });
        if was_active {
            Self::activate(&replacement, window, cx);
        }
    }

    pub(super) fn disconnect(target: Entity<Shell>, window: &Window, cx: &mut App) {
        window.defer(cx, move |window, cx| {
            let Some(workbench) = Self::from_window(window, cx) else {
                return;
            };
            if !target
                .read(cx)
                .node
                .as_ref()
                .is_some_and(|node| !node.is_local())
            {
                return;
            }
            target.update(cx, |shell, cx| {
                let executor = cx.background_executor().clone();
                shell.persist_drafts(&executor);
                shell.save_reading_state(&executor);
            });
            let removed = workbench.read(cx).node_views(&target, cx);
            if removed.contains(&workbench.read(cx).active) {
                let nodes = workbench.read(cx).nodes();
                let next = nodes
                    .iter()
                    .find(|view| {
                        !removed.contains(view) && view.read(cx).snapshot.node == "rpi-work://local"
                    })
                    .or_else(|| nodes.iter().find(|view| !removed.contains(view)))
                    .cloned();
                if let Some(next) = next {
                    Self::activate(&next, window, cx);
                } else {
                    let replacement = cx.new(|cx| {
                        Shell::new(
                            crate::data::Snapshot::disconnected(),
                            None,
                            window.appearance(),
                            cx,
                        )
                    });
                    crate::prepare_node_view(&replacement, window, cx, false);
                    workbench.update(cx, |state, _| state.columns.remove(&removed));
                    let current = workbench.read(cx).active();
                    Self::replace(current, replacement, window, cx);
                    return;
                }
            }
            workbench.update(cx, |workbench, cx| {
                workbench.nodes.retain(|view| !removed.contains(view));
                workbench.columns.remove(&removed);
                App::notify(cx, workbench.active.entity_id());
                cx.notify();
            });
        });
    }

    pub(crate) fn activate(target: &Entity<Shell>, window: &mut Window, cx: &mut App) -> bool {
        let Some(workbench) = Self::from_window(window, cx) else {
            return false;
        };
        let current = workbench.read(cx).active();
        if &current == target {
            return true;
        }
        if !workbench.read(cx).nodes.contains(target)
            && !workbench.read(cx).columns.contains(target)
        {
            return false;
        }
        let split = workbench.read(cx).columns.is_split();
        let (navigation_open, navigation_width, inspector_width, overview_open) =
            current.update(cx, |shell, cx| {
                shell.deactivate_node_view(window, cx);
                (
                    shell.layout.navigation_open,
                    shell.layout.navigation_width,
                    shell.layout.inspector_width,
                    shell.desktop_inspector_open(),
                )
            });
        workbench.update(cx, |workbench, cx| {
            if split {
                workbench.select_column(target, cx);
            }
            workbench.active = target.clone();
            cx.notify();
        });
        target.update(cx, |shell, cx| {
            shell.layout.navigation_open = navigation_open;
            shell.layout.navigation_width = navigation_width;
            if split {
                shell.layout.inspector_width = inspector_width;
                shell.layout.overview_open = overview_open;
                shell.layout.auto_hide_empty_changes = false;
            }
            shell.activate_node_view(window, cx);
        });
        true
    }

    pub(super) fn switch_to(
        target: Entity<Shell>,
        window: &Window,
        cx: &mut App,
        after_switch: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
    ) {
        window.defer(cx, move |window, cx| {
            if Self::activate(&target, window, cx) {
                target.update(cx, |shell, cx| after_switch(shell, window, cx));
            }
        });
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.columns.is_split() {
            Surface(self.active.clone()).into_any_element()
        } else {
            self.active.clone().into_any_element()
        }
    }
}

// Keep the element path stable between pointer down and click when focus moves across columns.
#[derive(IntoElement)]
struct Surface(Entity<Shell>);

impl RenderOnce for Surface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.0
            .update(cx, |shell, cx| shell.render(window, cx).into_any_element())
    }
}

impl Shell {
    fn deactivate_node_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window_active = false;
        self.sync_changes_watch(false, cx);
        self.composer.inputs.stop_blink();
        self.drafts.finish_composition(self.draft_key());
        self.composer.inputs.end_drag();
        self.layout.resize = None;
        self.navigation.reopen();
        self.navigation.project_menu = None;
        self.navigation.session_menu = None;
        self.close_session_filter_menu();
        self.browser.hide_inactive(None, window, cx);
        #[cfg(target_os = "macos")]
        self.attachment_panel.hide_native();
        self.suspend_plugin_inspector();
        cx.notify();
    }

    fn activate_node_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_window_activity(window);
        self.reload_device_preferences(cx);
        self.collaboration_activated(cx);
        self.refresh_plugin_registrations(cx);
        self.focus_composer(window);
        cx.notify();
    }
}
