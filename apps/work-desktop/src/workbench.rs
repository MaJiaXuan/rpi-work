//! One desktop window with a separate workspace state for each connected node.

use gpui::{App, Context, Entity, EntityId, Render, Window, prelude::*};
use gpui_component::Root;

use super::Shell;

pub(crate) struct Workbench {
    active: Entity<Shell>,
    nodes: Vec<Entity<Shell>>,
}

impl Workbench {
    pub(crate) fn root(view: Entity<Shell>, window: &mut Window, cx: &mut Context<Root>) -> Root {
        let workbench = cx.new(|cx| {
            let mut workbench = Self {
                active: view.clone(),
                nodes: Vec::new(),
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
        cx.observe(&node, |workbench, updated, cx| {
            if updated != workbench.active && workbench.nodes.contains(&updated) {
                App::notify(cx, workbench.active.entity_id());
            }
        })
        .detach();
        self.nodes.push(node);
        App::notify(cx, self.active.entity_id());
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
            if workbench.read(cx).active == target {
                let nodes = workbench.read(cx).nodes();
                let next = nodes
                    .iter()
                    .find(|view| {
                        *view != &target && view.read(cx).snapshot.node == "rpi-work://local"
                    })
                    .or_else(|| nodes.iter().find(|view| *view != &target))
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
                    Self::replace(target, replacement, window, cx);
                    return;
                }
            }
            workbench.update(cx, |workbench, cx| {
                workbench.nodes.retain(|view| *view != target);
                App::notify(cx, workbench.active.entity_id());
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
        if !workbench.read(cx).nodes.contains(target) {
            return false;
        }
        let (navigation_open, navigation_width) = current.update(cx, |shell, cx| {
            shell.deactivate_node_view(window, cx);
            (shell.layout.navigation_open, shell.layout.navigation_width)
        });
        workbench.update(cx, |workbench, cx| {
            workbench.active = target.clone();
            cx.notify();
        });
        target.update(cx, |shell, cx| {
            shell.layout.navigation_open = navigation_open;
            shell.layout.navigation_width = navigation_width;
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
        self.active.clone()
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
