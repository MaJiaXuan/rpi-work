//! Reuse the fixed-width tree during unrelated transcript and animation redraws.
use super::Shell;
use gpui::{AnyElement, AnyView, Context, Render, WeakEntity, Window, div, prelude::*, px};

pub(super) struct View {
    shell: WeakEntity<Shell>,
    width: f32,
    #[cfg(all(test, feature = "ui-tests"))]
    renders: usize,
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(all(test, feature = "ui-tests"))]
        {
            self.renders += 1;
        }
        let tree = self
            .shell
            .update(cx, |shell, cx| {
                shell.file_tree(Some(self.width), 0., cx).into_any_element()
            })
            .ok();
        div().size_full().flex().flex_col().children(tree)
    }
}

impl Shell {
    pub(in crate::shell::project_files) fn file_tree_element(
        &self,
        width: Option<f32>,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The stacked layout needs intrinsic height. Keep scroll-to-file,
        // loading animations and interactive forms in the normal layout pass.
        let tree = &self.files.tree;
        let Some(width) = width.filter(|_| {
            tree.reveal.is_none()
                && tree.context_menu.is_none()
                && !tree.operations.active()
                && !tree.directories.values().any(|dir| dir.pending.is_some())
        }) else {
            return self.file_tree(width, height, cx).into_any_element();
        };
        let view = tree.view.get_or_init(|| {
            let owner = cx.entity();
            cx.new(|cx| {
                cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                View {
                    shell: owner.downgrade(),
                    width,
                    #[cfg(all(test, feature = "ui-tests"))]
                    renders: 0,
                }
            })
        });
        if view.read(cx).width != width {
            view.update(cx, |view, cx| {
                view.width = width;
                cx.notify();
            });
        }
        let mut bounds = div().flex_none().min_w_0().w(px(width)).h_full();
        AnyView::from(view.clone())
            .cached(std::mem::take(bounds.style()))
            .into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn streamed_text_reuses_tree_until_control_event(cx: &mut gpui::TestAppContext) {
    use super::{Directory, FileEntry, FileListing};
    use crate::{
        Workbench,
        data::{SessionFrame, Snapshot},
    };
    use std::{cell::Cell, rc::Rc, time::Instant};
    use work_core::{MessageBlock, RunPhase, RunProjection};

    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Shell::new(Snapshot::fixture(), None, window.appearance(), cx));
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1800.), px(900.)));
    cx.run_until_parked();
    let shell = cx.update(|window, cx| {
        let view = Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        view.update(cx, |shell, cx| {
            shell.runtime = Default::default();
            shell.node = Some(crate::data::Node::column_test_node());
            shell.project = Some(0);
            shell.files.tree.project = Some(shell.snapshot.projects[0].id.clone());
            shell.files.tab = crate::shell::project_files::Tab::Files;
            shell.layout.inspector_width = Some(700.);
            shell.reveal_inspector(window);
            let entries = (0..100)
                .map(|i| FileEntry {
                    name: format!("{i}.rs"),
                    path: format!("{i}.rs"),
                    kind: "file".into(),
                    size: 10,
                })
                .collect();
            shell.files.tree.directories.insert(
                String::new(),
                Directory {
                    expanded: true,
                    listing: Some(FileListing {
                        path: String::new(),
                        entries,
                        pagination: None,
                    }),
                    ..Default::default()
                },
            );
            cx.notify();
        });
        view
    });
    cx.run_until_parked();
    let history = std::sync::Arc::new(Vec::new());
    let send = |event: &str, text: &str, cx: &mut gpui::App| {
        shell.update(cx, |shell, cx| {
            let index = shell.session.unwrap();
            let session_id = shell.snapshot.sessions[index].id.clone();
            let mut projection = RunProjection::new(&session_id);
            projection.phase = RunPhase::Text;
            projection.blocks.push(MessageBlock::Text {
                id: "reply".into(),
                text: text.into(),
            });
            shell.apply_frame(
                index,
                SessionFrame {
                    session_id,
                    history: history.clone(),
                    message_page: Default::default(),
                    projection,
                    settlement: None,
                    access: None,
                    dialogs: Vec::new(),
                    pending_resume: false,
                    event: event.into(),
                    tool_call_id: None,
                    thinking_boundary: None,
                    compaction_active: None,
                    observed_at: Instant::now(),
                },
                cx,
            );
        });
    };
    cx.update(|_, cx| send("message_update", "a", cx));
    cx.run_until_parked();
    let redraws = Rc::new(Cell::new(0));
    let renders = |cx: &gpui::App| {
        shell
            .read(cx)
            .files
            .tree
            .view
            .get()
            .unwrap()
            .read(cx)
            .renders
    };
    let initial = cx.update(|_, cx| {
        let count = redraws.clone();
        cx.observe(&shell.read(cx).transcript.view.clone(), move |_, _| {
            count.set(count.get() + 1)
        })
        .detach();
        renders(cx)
    });
    assert!(initial > 0);
    for text in ["ab", "abc", "abcd"] {
        cx.update(|_, cx| send("message_update", text, cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(renders(cx), initial);
            assert!(matches!(shell.read(cx).transcript.rows.as_slice(),
                [crate::shell::Row::Assistant { source, .. }] if source == text));
        });
    }
    assert_eq!(redraws.get(), 3);
    cx.update(|_, cx| send("message_end", "abcd", cx));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(renders(cx) > initial));
    let scroll = cx.update(|_, cx| shell.read(cx).files.tree.scroll.clone());
    let position = scroll.bounds().center();
    cx.simulate_mouse_move(position, None, Default::default());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-80.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(scroll.offset().y < px(0.));
    cx.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            let project = shell.snapshot.projects[0].id.clone();
            shell.reveal_source_tree_path(&project, "0.rs", cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(shell.read(cx).files.tree.reveal.is_none()));
    assert!(scroll.offset().y > px(-80.));
}
