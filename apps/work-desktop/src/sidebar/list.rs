//! Keep session spinners moving without rebuilding the navigation tree each frame.

use super::Shell;
use crate::shell::status_animation::{Layer, Mark};
use gpui::{AnyView, Context, Entity, Render, WeakEntity, Window, div, prelude::*};

pub(in crate::shell) struct Cache {
    view: Entity<List>,
    indicators: Layer,
}

struct List {
    shell: WeakEntity<Shell>,
    #[cfg(all(test, feature = "ui-tests"))]
    renders: usize,
}

impl Cache {
    pub(in crate::shell) fn new(cx: &mut Context<Shell>) -> Self {
        let shell = cx.weak_entity();
        let view = cx.new(|_| List {
            shell,
            #[cfg(all(test, feature = "ui-tests"))]
            renders: 0,
        });
        cx.observe_self(|shell, cx| {
            gpui::App::notify(cx, shell.sidebar_cache.view.entity_id());
        })
        .detach();
        Self {
            view,
            indicators: Layer::default(),
        }
    }

    pub(in crate::shell) fn id(&self) -> gpui::EntityId {
        self.view.entity_id()
    }

    pub(super) fn spinner_slot(&self, color: gpui::Hsla) -> impl IntoElement + use<> {
        self.indicators.slot(Mark::SessionSpinner, color)
    }
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(all(test, feature = "ui-tests"))]
        {
            self.renders += 1;
        }
        let rows = self
            .shell
            .update(cx, |shell, cx| {
                shell.sidebar_cache.indicators.clear();
                shell.navigation_lists(window, cx)
            })
            .ok();
        div().size_full().flex().flex_col().children(rows)
    }
}

impl Shell {
    pub(super) fn cached_navigation(&self) -> impl IntoElement + use<> {
        let mut style = div().size_full();
        let list =
            AnyView::from(self.sidebar_cache.view.clone()).cached(std::mem::take(style.style()));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(self.sidebar_cache.indicators.overlay(&self.status_clock))
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn running_rows_reuse_layout_and_follow_scroll(cx: &mut gpui::TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, point, px, size};
    use std::time::Duration;

    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let executor = cx.executor();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut snapshot = crate::data::Snapshot::fixture();
            snapshot.blocks.clear();
            for index in 0..600 {
                let mut session = snapshot.sessions[1].clone();
                session.id = format!("session-{index}");
                snapshot.sessions.push(session);
            }
            Shell::new(snapshot, None, window.appearance(), cx)
        });
        crate::prepare_node_view(&view, window, cx, false);
        crate::Workbench::root(view, window, cx)
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();
    let shell = cx.update(|window, cx| {
        crate::Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    let positions = |cx: &gpui::App| shell.read(cx).sidebar_cache.indicators.centers();
    let (initial, renders) = cx.update(|_, cx| {
        (
            positions(cx),
            shell.read(cx).sidebar_cache.view.read(cx).renders,
        )
    });
    assert!(!initial.is_empty());
    let assert_windowed = |cx: &gpui::App| {
        let panel = &shell.read(cx).navigation;
        assert!(panel.scroll.max_offset().height > px(19000.));
        assert!(panel.scroll.bounds_for_item(60).is_none());
    };
    cx.update(|_, cx| assert_windowed(cx));
    for _ in 0..3 {
        executor.advance_clock(Duration::from_millis(105));
        cx.run_until_parked();
    }
    cx.update(|_, cx| {
        assert_eq!(shell.read(cx).sidebar_cache.view.read(cx).renders, renders);
        assert_eq!(positions(cx), initial);
    });
    let target = initial[0] - point(px(80.), px(0.));
    cx.simulate_mouse_move(target, None, Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            shell
                .read(cx)
                .navigation
                .hovered_session_row
                .map(|row| row.0),
            Some(0)
        )
    });
    let wheel = |amount| ScrollWheelEvent {
        position: target,
        delta: ScrollDelta::Pixels(point(px(0.), px(amount))),
        ..Default::default()
    };
    cx.simulate_event(wheel(-20.));
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(positions(cx)[0].y, initial[0].y - px(20.)));
    cx.simulate_event(wheel(-30000.));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(positions(cx).is_empty());
        assert_windowed(cx);
        let panel = &shell.read(cx).navigation;
        assert!(panel.scroll.offset().y < px(-19000.));
    });
    cx.simulate_mouse_move(target + point(px(1.), px(0.)), None, Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(
            shell
                .read(cx)
                .navigation
                .hovered_session_row
                .is_some_and(|(id, _)| id > 500)
        )
    });
    cx.simulate_event(wheel(30000.));
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(positions(cx), initial));

    // Move focus beyond the overscan in both directions. The list must never
    // switch to materializing the whole tree to satisfy keyboard traversal.
    cx.update(|window, cx| shell.read(cx).navigation.first.focus(window));
    cx.run_until_parked();
    let mut visited = Vec::new();
    for _ in 0..95 {
        cx.update(|window, _| window.focus_next());
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_windowed(cx);
            let panel = &shell.read(cx).navigation;
            if let Some(id) = panel.focused_row(window, cx) {
                visited.push(id.clone());
            }
        });
    }
    assert!(visited.len() > 80);
    let fixture_len = crate::data::Snapshot::fixture().sessions.len();
    let mut recent = visited
        .iter()
        .filter_map(|id| {
            (fixture_len..fixture_len + 600)
                .find(|&i| id == &gpui::ElementId::from(("session-row", i)))
        })
        .collect::<Vec<_>>();
    recent.dedup();
    assert!(recent.len() > 70);
    assert!(
        recent.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "{recent:?}"
    );
    visited.pop();
    for _ in 0..65 {
        cx.update(|window, _| window.focus_prev());
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_windowed(cx);
            assert_eq!(
                shell.read(cx).navigation.focused_row(window, cx).cloned(),
                visited.pop()
            );
        });
    }
    cx.update(|window, cx| shell.read(cx).focus_composer(window));
    cx.run_until_parked();
    cx.simulate_event(wheel(30000.));
    cx.run_until_parked();
    let next = target + point(px(0.), px(34.));
    cx.simulate_mouse_move(next, None, Default::default());
    cx.run_until_parked();
    let expected = cx.update(|_, cx| shell.read(cx).navigation.hovered_session_row.unwrap().0);
    assert_ne!(expected, 0);
    cx.simulate_click(next, Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(shell.read(cx).session, Some(expected)));
}
