//! A column owns its session subscription, tabs, editor and transcript. Columns on the
//! same node share the authenticated client and its runtime, never a selected session.

use super::{Shell, Workbench};
use crate::shell::draft_storage::DraftKey;
use gpui::{
    App, Context, CursorStyle, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, ScrollHandle,
    Window, div, prelude::*, px,
};

const MIN_WIDTH: f32 = 352.;

type ColumnLayout = (Vec<(Entity<Shell>, f32)>, ScrollHandle);

#[derive(Default)]
pub(super) struct Columns {
    views: Vec<Entity<Shell>>,
    sizes: Sizes,
    scroll: ScrollHandle,
    drag: Option<Drag>,
}

#[derive(Default)]
struct Sizes {
    // Shares of the space remaining after every composer has its minimum width.
    shares: Vec<f32>,
}

impl Sizes {
    fn equalize(&mut self, count: usize) {
        self.shares = vec![1. / count.max(1) as f32; count];
    }

    fn extra(&self, available: f32) -> f32 {
        (available - MIN_WIDTH * self.shares.len() as f32).max(0.)
    }

    fn widths(&self, available: f32) -> Vec<f32> {
        let extra = self.extra(available);
        self.shares
            .iter()
            .map(|share| MIN_WIDTH + extra * share)
            .collect()
    }

    fn resize(&mut self, drag: Drag, pointer: f32) {
        let [left, right] = &mut self.shares[drag.index..=drag.index + 1] else {
            return;
        };
        let pair = *left + *right;
        *left = (drag.share + (pointer - drag.start) / drag.extra).clamp(0., pair);
        *right = pair - *left;
    }
}

#[derive(Clone, Copy)]
struct Drag {
    index: usize,
    start: f32,
    share: f32,
    extra: f32,
}

impl Columns {
    pub(super) fn contains(&self, view: &Entity<Shell>) -> bool {
        self.views.contains(view)
    }

    pub(super) fn is_split(&self) -> bool {
        self.views.len() > 1
    }

    fn insert(&mut self, active: &Entity<Shell>, view: Entity<Shell>) {
        if self.views.is_empty() {
            self.views.push(active.clone());
        }
        let index = self
            .views
            .iter()
            .position(|item| item == active)
            .unwrap_or(0)
            + 1;
        self.views.insert(index, view);
        self.drag = None;
        self.sizes.equalize(self.views.len());
        self.scroll.scroll_to_item(index);
    }

    pub(super) fn remove(&mut self, removed: &[Entity<Shell>]) {
        self.views.retain(|view| !removed.contains(view));
        if self.views.len() < 2 {
            *self = Self::default();
        } else {
            self.drag = None;
            self.sizes.equalize(self.views.len());
        }
    }

    pub(super) fn replace(&mut self, previous: &Entity<Shell>, next: &Entity<Shell>) {
        if let Some(slot) = self.views.iter_mut().find(|view| *view == previous) {
            *slot = next.clone();
        }
    }
}

impl Workbench {
    pub(in crate::shell) fn all_views(&self) -> impl Iterator<Item = &Entity<Shell>> {
        self.nodes.iter().chain(
            self.columns
                .views
                .iter()
                .filter(|view| !self.nodes.contains(view)),
        )
    }

    pub(in crate::shell) fn same_node(a: &Entity<Shell>, b: &Entity<Shell>, cx: &App) -> bool {
        a == b || a.read(cx).shares_connection(b.read(cx))
    }

    pub(super) fn node_views(&self, target: &Entity<Shell>, cx: &App) -> Vec<Entity<Shell>> {
        self.all_views()
            .filter(|view| Self::same_node(view, target, cx))
            .cloned()
            .collect()
    }

    pub(super) fn select_column(&mut self, target: &Entity<Shell>, cx: &App) {
        if !self.columns.contains(target) {
            self.columns.insert(&self.active, target.clone());
        } else if let Some(index) = self.columns.views.iter().position(|view| view == target) {
            self.columns.scroll.scroll_to_item(index);
        }
        // The sidebar and node actions must still see exactly one row per connection.
        if let Some(node) = self
            .nodes
            .iter_mut()
            .find(|node| Self::same_node(node, target, cx))
        {
            *node = target.clone();
        }
    }

    pub(in crate::shell) fn new_column(source: Entity<Shell>, window: &Window, cx: &mut App) {
        window.defer(cx, move |window, cx| {
            let Some(workbench) = Self::from_window(window, cx) else {
                return;
            };
            if workbench.read(cx).active != source {
                return;
            }
            let owner = source.read(cx);
            let Some(project) = owner
                .project
                .filter(|&index| !owner.snapshot.projects[index].removed)
            else {
                return;
            };
            let project_id = &owner.snapshot.projects[project].id;
            let existing = workbench
                .read(cx)
                .columns
                .views
                .iter()
                .find(|view| {
                    let shell = view.read(cx);
                    owner.shares_connection(shell)
                        && shell.session.is_none()
                        && shell
                            .project
                            .is_some_and(|i| shell.snapshot.projects[i].id == *project_id)
                })
                .cloned();
            if let Some(existing) = existing {
                Self::activate(&existing, window, cx);
                return;
            }
            Self::insert_column(source, None, Some(project), workbench, window, cx);
        });
    }

    pub(in crate::shell) fn split(
        source: Entity<Shell>,
        id: String,
        window: &Window,
        cx: &mut App,
    ) {
        window.defer(cx, move |window, cx| {
            let Some(workbench) = Self::from_window(window, cx) else {
                return;
            };
            let state = workbench.read(cx);
            if !state.nodes.contains(&source) {
                return;
            }
            let owner = source.read(cx);
            let Some(index) = owner
                .snapshot
                .sessions
                .iter()
                .position(|s| s.id == id && s.visible())
            else {
                return;
            };
            let current = state.active();
            let existing = state
                .columns
                .views
                .iter()
                .chain([&current])
                .find(|view| Self::same_node(view, &source, cx) && view.read(cx).owns_session(&id))
                .cloned();
            if let Some(existing) = existing {
                Self::activate(&existing, window, cx);
                existing.update(cx, |shell, cx| {
                    if let Some(index) = shell
                        .snapshot
                        .sessions
                        .iter()
                        .position(|session| session.id == id && session.visible())
                        && shell.session != Some(index)
                    {
                        shell.select_session(index, cx);
                    }
                    shell.focus_composer(window);
                });
                return;
            }
            let project = owner.snapshot.projects.iter().position(|project| {
                !project.removed && project.id == owner.snapshot.sessions[index].project_id
            });
            Self::insert_column(source, Some(index), project, workbench, window, cx);
        });
    }

    fn insert_column(
        source: Entity<Shell>,
        session: Option<usize>,
        project: Option<usize>,
        workbench: Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let state = workbench.read(cx);
        let current = state.active();
        let owner = source.read(cx);
        let Some(node) = owner.node.clone() else {
            return;
        };
        let view = if current != source
            && !state.columns.contains(&source)
            && let Some(index) = session
        {
            // A connected but hidden node already has a complete workspace.
            source.update(cx, |shell, cx| shell.select_session(index, cx));
            source
        } else {
            let snapshot = owner.snapshot.column_catalog();
            let column = crate::shell::InitialColumn {
                project,
                session,
                workbench: workbench.downgrade(),
            };
            let view = cx.new(|cx| {
                Shell::with_selection(snapshot, Some(node), Some(column), window.appearance(), cx)
            });
            crate::prepare_node_view(&view, window, cx, false);
            workbench.update(cx, |state, cx| state.observe_view(&view, cx));
            view
        };
        current.update(cx, |shell, cx| {
            shell.dismiss_drawer(window);
            shell.exit_inspector_fullscreen(window);
            shell.exit_immersive(window);
            shell.layout.overview_open = false;
            cx.notify();
        });
        workbench.update(cx, |state, cx| {
            state.columns.insert(&current, view.clone());
            cx.notify();
        });
        Self::activate(&view, window, cx);
    }

    pub(in crate::shell) fn close_column(view: Entity<Shell>, window: &mut Window, cx: &mut App) {
        let Some(workbench) = Self::from_window(window, cx) else {
            return;
        };
        let state = workbench.read(cx);
        let Some(index) = state.columns.views.iter().position(|v| v == &view) else {
            return;
        };
        let neighbor = state.columns.views[if index == 0 { 1 } else { index - 1 }].clone();
        let sibling = state
            .columns
            .views
            .iter()
            .find(|v| *v != &view && Self::same_node(v, &view, cx))
            .cloned();
        if state.active == view {
            Self::activate(&neighbor, window, cx);
        }
        view.update(cx, |shell, cx| {
            shell.persist_drafts(cx.background_executor());
            shell.save_reading_state(cx.background_executor());
            if let Some(next) = &sibling {
                shell.transfer_local_runtime(next, window, cx);
            }
        });
        workbench.update(cx, |state, cx| {
            if let Some(sibling) = sibling
                && let Some(node) = state.nodes.iter_mut().find(|node| **node == view)
            {
                *node = sibling;
            }
            state.columns.remove(&[view]);
            cx.notify();
        });
    }

    pub(in crate::shell) fn column_layout(&self, available: f32) -> Option<ColumnLayout> {
        let columns = &self.columns;
        columns.is_split().then(|| {
            (
                columns
                    .views
                    .iter()
                    .cloned()
                    .zip(columns.sizes.widths(available))
                    .collect(),
                columns.scroll.clone(),
            )
        })
    }

    pub(in crate::shell) fn column_divider(
        &self,
        index: usize,
        available: f32,
        color: gpui::Hsla,
        cx: &Context<Shell>,
    ) -> impl IntoElement {
        let workbench = cx.weak_entity();
        let extra = self.columns.sizes.extra(available);
        let dragging = self.columns.drag.is_some_and(|drag| drag.index == index);
        let line = div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(1.))
            .bg(color);
        div()
            .id(("conversation-divider", index))
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(6.))
            .occlude()
            .child(line)
            .when(extra > 0., |divider| {
                divider
                    .cursor(CursorStyle::ResizeLeftRight)
                    .hover(move |style| style.bg(color))
                    .when(dragging, |divider| divider.bg(color))
                    .on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, window, cx| {
                            let Some(workbench) = Self::from_window(window, cx) else {
                                return;
                            };
                            workbench.update(cx, |state, cx| {
                                let columns = &mut state.columns;
                                if event.click_count == 2 {
                                    columns.sizes.equalize(columns.views.len());
                                    columns.drag = None;
                                } else if let Some(&share) = columns.sizes.shares.get(index) {
                                    columns.drag = Some(Drag {
                                        index,
                                        start: event.position.x.into(),
                                        share,
                                        extra,
                                    });
                                }
                                cx.notify();
                            });
                            cx.stop_propagation();
                        },
                    )
                    .when(dragging, |divider| {
                        divider.child(gpui::canvas(
                            |_, _, _| (),
                            move |_, (), window, _| {
                                window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                                window.on_mouse_event(
                                    move |event: &MouseMoveEvent, phase, window, cx| {
                                        if phase != gpui::DispatchPhase::Capture
                                            || workbench.upgrade().is_none()
                                        {
                                            return;
                                        }
                                        let Some(workbench) = Self::from_window(window, cx) else {
                                            return;
                                        };
                                        workbench.update(cx, |state, cx| {
                                            if let Some(drag) = state.columns.drag {
                                                if event.dragging() {
                                                    state
                                                        .columns
                                                        .sizes
                                                        .resize(drag, event.position.x.into());
                                                } else {
                                                    state.columns.drag = None;
                                                }
                                                cx.notify();
                                            }
                                        });
                                    },
                                );
                                window.on_mouse_event(
                                    move |event: &gpui::MouseUpEvent, phase, window, cx| {
                                        if phase == gpui::DispatchPhase::Capture
                                            && event.button == MouseButton::Left
                                            && let Some(workbench) = Self::from_window(window, cx)
                                        {
                                            workbench.update(cx, |state, cx| {
                                                state.columns.drag = None;
                                                cx.notify();
                                            });
                                        }
                                    },
                                );
                            },
                        ))
                    })
            })
    }
}

impl Shell {
    pub(crate) fn observe_column_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_focus_in(&self.column_focus, window, |_, window, cx| {
            if Workbench::shows(cx.entity_id(), window, cx) {
                return;
            }
            let view = cx.entity();
            window.defer(cx, move |window, cx| {
                if view.read(cx).column_focus.contains_focused(window, cx) {
                    let focus = window.focused(cx);
                    if Workbench::activate(&view, window, cx)
                        && let Some(focus) = focus
                    {
                        focus.focus(window);
                    }
                }
            });
        })
        .detach();
    }

    fn shares_connection(&self, other: &Self) -> bool {
        self.node
            .as_ref()
            .zip(other.node.as_ref())
            .is_some_and(|(a, b)| a.same_connection(b))
    }

    fn owns_session(&self, id: &str) -> bool {
        self.snapshot
            .sessions
            .iter()
            .position(|session| session.id == id && session.visible())
            .is_some_and(|index| self.session == Some(index) || self.has_column_work(index))
    }

    fn has_column_work(&self, index: usize) -> bool {
        let key = DraftKey::Session(index);
        self.queue.has_deferred(index)
            || self.queue.operation_pending(index)
            || self.runtime.actions.contains_key(&index)
            || self.drafts.loading_attachments(key)
            || self.delivery.checking(index)
            || self.composer.config.has_pending_choices(Some(index))
            || self
                .drafts
                .get(&key)
                .is_some_and(|draft| draft.delivery_unconfirmed())
    }

    fn other_columns(&self, cx: &Context<Self>) -> Vec<Entity<Self>> {
        let Some(workbench) = self.workbench.as_ref().and_then(|view| view.upgrade()) else {
            return vec![];
        };
        let state = workbench.read(cx);
        let views = if state.columns.is_split() {
            state.columns.views.as_slice()
        } else if !state.nodes.contains(&cx.entity()) {
            // The first split takes ownership of any cached draft before being mounted.
            std::slice::from_ref(&state.active)
        } else {
            return vec![];
        };
        views
            .iter()
            .filter(|view| {
                view.entity_id() != cx.entity_id() && self.shares_connection(view.read(cx))
            })
            .cloned()
            .collect()
    }

    pub(in crate::shell) fn project_column(
        &self,
        project: usize,
        cx: &Context<Self>,
    ) -> Option<Entity<Self>> {
        let id = &self.snapshot.projects[project].id;
        self.other_columns(cx).into_iter().find(|view| {
            let peer = view.read(cx);
            peer.session.is_none()
                && peer
                    .project
                    .is_some_and(|index| peer.snapshot.projects[index].id == *id)
        })
    }

    pub(in crate::shell) fn session_column(
        &self,
        id: &str,
        cx: &Context<Self>,
    ) -> Option<Entity<Self>> {
        self.other_columns(cx)
            .into_iter()
            .find(|view| view.read(cx).owns_session(id))
    }

    pub(in crate::shell) fn focus_session_column(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = &self.snapshot.sessions[index].id;
        let Some(target) = self.session_column(id, cx) else {
            return false;
        };
        let Some(workbench) = self.workbench.as_ref().and_then(|view| view.upgrade()) else {
            return false;
        };
        let window = workbench.read(cx).window;
        let id = id.clone();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                if Workbench::activate(&target, window, cx) {
                    target.update(cx, |shell, cx| {
                        if let Some(index) = shell
                            .snapshot
                            .sessions
                            .iter()
                            .position(|s| s.id == id && s.visible())
                            && shell.session != Some(index)
                        {
                            shell.select_session(index, cx);
                        }
                        shell.focus_composer(window);
                    });
                }
            });
        });
        true
    }

    // Move the checkpoint writer along with the draft. Loading it from disk here could
    // race the previous column's debounce, and catalog indices can differ across panes.
    pub(in crate::shell) fn take_column_session(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = &self.snapshot.sessions[index].id;
        for view in self.other_columns(cx) {
            let Some(previous) = view
                .read(cx)
                .snapshot
                .sessions
                .iter()
                .position(|s| s.id == *id)
            else {
                continue;
            };
            view.update(cx, |peer, cx| {
                if peer.session != Some(previous) && !peer.has_column_work(previous) {
                    peer.session_tabs.remove(id);
                    peer.drafts.transfer(
                        DraftKey::Session(previous),
                        &mut self.drafts,
                        DraftKey::Session(index),
                    );
                    peer.transcript
                        .reading
                        .transfer(previous, &mut self.transcript.reading, index);
                    cx.notify();
                }
            });
        }
    }

    pub(in crate::shell) fn take_column_welcome_draft(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project else { return };
        let id = &self.snapshot.projects[project].id;
        for view in self.other_columns(cx) {
            let Some(previous) = view
                .read(cx)
                .snapshot
                .projects
                .iter()
                .position(|p| p.id == *id)
            else {
                continue;
            };
            view.update(cx, |peer, _| {
                let key = DraftKey::NewConversation(Some(previous));
                if (peer.session.is_some() || peer.project != Some(previous))
                    && !peer.creation.in_flight()
                    && !peer.drafts.loading_attachments(key)
                {
                    peer.drafts.transfer(
                        key,
                        &mut self.drafts,
                        DraftKey::NewConversation(Some(project)),
                    );
                }
            });
        }
    }

    pub(in crate::shell) fn represents_node(&self, cx: &Context<Self>) -> bool {
        self.workbench
            .as_ref()
            .and_then(|view| view.upgrade())
            .is_none_or(|view| view.read(cx).nodes.contains(&cx.entity()))
    }

    pub(in crate::shell) fn replace_column_connection(
        &mut self,
        node: crate::data::Node,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = self.node.replace(node.clone()) else {
            return;
        };
        let Some(workbench) = self.workbench.as_ref().and_then(|view| view.upgrade()) else {
            return;
        };
        let views = workbench.read(cx).columns.views.clone();
        // Reconnection can originate in another column's settings dialog.
        cx.defer(move |cx| {
            for view in views {
                if view
                    .read(cx)
                    .node
                    .as_ref()
                    .is_some_and(|connection| connection.same_connection(&previous))
                {
                    view.update(cx, |peer, cx| {
                        peer.node = Some(node.clone());
                        peer.start_remote_health(cx);
                        peer.start_session_catalog(cx);
                        peer.rebind_session(cx);
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn three_columns_route_input_replies_and_focus_independently(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                Shell::new(
                    crate::data::Snapshot::fixture().column_catalog(),
                    Some(crate::data::Node::column_test_node()),
                    window.appearance(),
                    cx,
                )
            });
            crate::prepare_node_view(&view, window, cx, false);
            Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1600.), px(900.)));
        cx.run_until_parked();
        let bench = cx.update(|window, cx| Workbench::from_window(window, cx).unwrap());
        let first = cx.update(|_, cx| bench.read(cx).active());
        for id in ["architecture", "mobile"] {
            cx.update(|window, cx| {
                Workbench::split(bench.read(cx).active(), id.to_string(), window, cx)
            });
            cx.run_until_parked();
        }
        let views = cx.update(|_, cx| bench.read(cx).columns.views.clone());
        assert_eq!(views.len(), 3);
        assert_eq!(views[0], first);
        cx.update(|_, cx| {
            assert_eq!(bench.read(cx).nodes().len(), 1);
            for (i, view) in views.iter().enumerate() {
                assert_eq!(view.read(cx).session, Some(i));
            }
        });
        for (index, view) in views.iter().enumerate() {
            let bounds = cx.update(|_, cx| view.read(cx).test_composer_bounds());
            cx.simulate_click(bounds.center(), Default::default());
            cx.run_until_parked();
            cx.update(|_, cx| assert_eq!(bench.read(cx).active(), *view));
            cx.update(|window, cx| {
                assert!(
                    view.read(cx).composer.inputs.focus.is_focused(window),
                    "composer {index} not focused"
                )
            });
            cx.simulate_input(&format!("column{index}"));
        }
        cx.update(|window, cx| {
            views[2].update(cx, |shell, cx| shell.open_session_in_tab(3, window, cx));
            assert_eq!(first.read(cx).session, Some(0));
            assert_eq!(views[1].read(cx).session, Some(1));
            assert_eq!(views[2].read(cx).session, Some(3));
            views[2].update(cx, |shell, cx| shell.select_session(2, cx));
        });
        // Deliver updates out of order while focus stays on the last composer.
        for i in [2, 0, 1] {
            cx.update(|_, cx| {
                views[i].update(cx, |shell, cx| {
                    // Detach the offline fixture's watcher before injecting simulated frames.
                    shell.runtime = Default::default();
                    let id = shell.snapshot.sessions[i].id.clone();
                    let mut projection = work_core::RunProjection::new(&id);
                    projection.phase = work_core::RunPhase::Text;
                    projection.blocks.push(work_core::MessageBlock::Text {
                        id: format!("reply-{i}"),
                        text: format!("response {i}"),
                    });
                    shell.apply_frame(
                        i,
                        crate::data::SessionFrame {
                            session_id: id,
                            history: Default::default(),
                            message_page: Default::default(),
                            projection,
                            settlement: None,
                            access: None,
                            dialogs: Vec::new(),
                            pending_resume: false,
                            event: "message_update".into(),
                            tool_call_id: None,
                            thinking_boundary: None,
                            compaction_active: None,
                            observed_at: std::time::Instant::now(),
                        },
                        cx,
                    );
                    cx.notify();
                })
            });
        }
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(bench.read(cx).active(), views[2]);
            for (i, view) in views.iter().enumerate() {
                let shell = view.read(cx);
                let draft = shell.drafts.get(&shell.draft_key()).unwrap();
                assert_eq!(draft.input.text, format!("column{i}"));
                assert!(matches!(
                    shell.transcript.rows.as_slice(),
                    [crate::shell::Row::Assistant {source, ..}] if *source == format!("response {i}")
                ));
            }
        });
        cx.update(|window, cx| {
            Workbench::split(views[2].clone(), "architecture".into(), window, cx)
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(bench.read(cx).columns.views.len(), 3);
            assert_eq!(bench.read(cx).active(), views[1]);
        });
        cx.update(|_, cx| views[2].update(cx, |shell, cx| shell.select_session(0, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(bench.read(cx).active(), first));
        // Start all three submissions before dispatching any transport completion.
        cx.update(|window, cx| {
            for (i, view) in views.iter().enumerate() {
                view.update(cx, |shell, cx| {
                    let frame = shell.runtime.frame.as_mut().unwrap();
                    frame.projection.connection = work_core::ConnectionState::Online;
                    frame.projection.phase = work_core::RunPhase::Ready;
                    frame.access = Some(work_client::SessionAccess {
                        descriptor: shell.node.as_ref().unwrap().resource_client().descriptor(),
                        supported_commands: vec!["prompt".into()],
                        snapshot_limit: false,
                        dialog_reply: false,
                        prompt_content: None,
                    });
                    assert!(shell.session_controls().send);
                    shell.send(window, cx);
                    assert!(shell.pending_for(Some(i)).submitting);
                    assert!(!shell.pending_for(Some((i + 1) % 3)).submitting);
                });
            }
        });
        cx.update(|window, cx| Workbench::close_column(views[1].clone(), window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| Workbench::close_column(first.clone(), window, cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(bench.read(cx).active(), views[2]);
            assert!(!bench.read(cx).columns.is_split());
            assert_eq!(bench.read(cx).nodes(), &views[2..]);
        });
        cx.update(|window, cx| Workbench::new_column(views[2].clone(), window, cx));
        cx.run_until_parked();
        let blank = cx.update(|_, cx| bench.read(cx).active());
        cx.update(|_, cx| {
            assert!(blank.read(cx).session.is_none());
            assert_eq!(blank.read(cx).project, views[2].read(cx).project);
        });
        cx.simulate_resize(gpui::size(px(630.), px(720.)));
        cx.run_until_parked();
        let other = cx.update(|window, cx| {
            let mut snapshot = crate::data::Snapshot::fixture().column_catalog();
            snapshot.node = "fixture-peer".into();
            let other = cx.new(|cx| {
                Shell::new(
                    snapshot,
                    Some(crate::data::Node::column_test_node()),
                    window.appearance(),
                    cx,
                )
            });
            crate::prepare_node_view(&other, window, cx, false);
            bench.update(cx, |bench, cx| bench.add(other.clone(), cx));
            Workbench::split(other.clone(), "mobile".into(), window, cx);
            other
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(bench.read(cx).active(), other);
            assert_eq!(bench.read(cx).columns.views.len(), 3);
            assert_eq!(bench.read(cx).nodes.len(), 2);
            assert_eq!(other.read(cx).session, views[2].read(cx).session);
            assert!(bench.read(cx).columns.scroll.offset().x < px(0.));
        });
        cx.update(|window, cx| Workbench::disconnect(other, window, cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(bench.read(cx).columns.views.len(), 2);
            assert_eq!(bench.read(cx).nodes.len(), 1);
        });
    }

    #[test]
    fn resizing_moves_only_the_shared_edge_and_preserves_minimum_widths() {
        let mut sizes = Sizes::default();
        sizes.equalize(3);
        let available = 3. * MIN_WIDTH + 300.;
        let initial = sizes.widths(available);
        let drag = Drag {
            index: 0,
            start: 100.,
            share: sizes.shares[0],
            extra: sizes.extra(available),
        };
        sizes.resize(drag, 150.);
        let widths = sizes.widths(available);
        assert_eq!(widths, [initial[0] + 50., initial[1] - 50., initial[2]]);
        sizes.resize(drag, 1200.);
        let widths = sizes.widths(available);
        assert_eq!(widths[1], MIN_WIDTH);
        assert_eq!(widths.iter().sum::<f32>(), available);
        assert_eq!(sizes.widths(500.), [MIN_WIDTH; 3]);
    }
}
