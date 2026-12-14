//! Repeat small status animations without notifying the workbench on every display frame.

use super::Shell;
use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, Entity, EntityId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Svg, Task, Transformation, Window, radians,
};
use std::time::{Duration, Instant};

// All visible indicators in a column share one wakeup. Only painting can rearm
// it, so closing a panel or scrolling the last indicator away stops the clock.
#[derive(Default)]
pub(super) struct Clock {
    tick: Option<Task<()>>,
    transcript: Option<EntityId>,
}

impl Clock {
    fn request(&mut self, transcript: EntityId, window: &Window, cx: &mut Context<Self>) {
        if window.current_view() == transcript {
            self.transcript = Some(transcript);
        }
        if self.tick.is_some() {
            return;
        }
        // Limit only animation-driven draws. Input and streaming updates can
        // still paint at any time and use the actual elapsed animation phase.
        let fps = if window.is_window_active() { 30 } else { 15 };
        let timer = cx.background_executor().timer(Duration::from_secs(1) / fps);
        self.tick = Some(cx.spawn(async move |clock, cx| {
            timer.await;
            let _ = clock.update(cx, |clock, cx| {
                clock.tick = None;
                // Shell notifications also persist drafts and invalidate the
                // transcript. Keep that cache warm for sidebar/composer ticks.
                if let Some(view) = clock.transcript.take() {
                    App::notify(cx, view);
                } else {
                    cx.notify();
                }
            });
        }));
    }
}

impl Shell {
    pub(super) fn status_spinner(
        &self,
        id: &'static str,
        period: Duration,
        ring: Svg,
    ) -> Indicator {
        self.status_animation(id, period, move |phase| {
            ring.with_transformation(Transformation::rotate(radians(
                phase * std::f32::consts::TAU,
            )))
        })
    }

    pub(super) fn status_animation<E: IntoElement + 'static>(
        &self,
        id: impl Into<ElementId>,
        period: Duration,
        render: impl FnOnce(f32) -> E + 'static,
    ) -> Indicator {
        Indicator {
            id: id.into(),
            clock: self.status_clock.clone(),
            transcript: self.transcript.view.entity_id(),
            period,
            render: Some(Box::new(move |phase| render(phase).into_any_element())),
        }
    }
}

pub(super) struct Indicator {
    id: ElementId,
    clock: Entity<Clock>,
    transcript: EntityId,
    period: Duration,
    render: Option<Box<dyn FnOnce(f32) -> AnyElement>>,
}

impl IntoElement for Indicator {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Indicator {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let start = window.with_element_state(id.unwrap(), |start, _| {
            let start = start.unwrap_or_else(Instant::now);
            (start, start)
        });
        let phase = (start.elapsed().as_secs_f64() / self.period.as_secs_f64()).fract() as f32;
        let mut element = self.render.take().unwrap()(phase);
        (element.request_layout(window, cx), element)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        element: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
        if bounds.intersects(&window.content_mask().bounds) {
            self.clock
                .update(cx, |clock, cx| clock.request(self.transcript, window, cx));
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn sidebar_ticks_leave_the_transcript_cached(cx: &mut gpui::TestAppContext) {
    use super::workbench::Workbench;
    use gpui::{AppContext as _, px, size};
    use std::{cell::Cell, rc::Rc};
    use work_core::api::SessionActivity;

    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let executor = cx.executor();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut snapshot = crate::data::Snapshot::fixture();
            snapshot.blocks.clear();
            snapshot.sessions[3].activity = Some(SessionActivity::Running);
            Shell::new(snapshot, None, window.appearance(), cx)
        });
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();

    let ticks = Rc::new(Cell::new(0));
    let invalidations = Rc::new(Cell::new(0));
    let view = cx.update(|window, cx| {
        let view = Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        let clock = view.read(cx).status_clock.clone();
        let transcript = view.read(cx).transcript.view.clone();
        let count = ticks.clone();
        cx.observe(&clock, move |_, _| count.set(count.get() + 1))
            .detach();
        let count = invalidations.clone();
        cx.observe(&transcript, move |_, _| count.set(count.get() + 1))
            .detach();
        view
    });
    for expected in 1..=3 {
        executor.advance_clock(Duration::from_millis(70));
        cx.run_until_parked();
        assert_eq!(ticks.get(), expected);
        assert_eq!(invalidations.get(), 0);
    }

    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            for session in &mut shell.snapshot.sessions {
                session.activity = Some(SessionActivity::Inactive);
            }
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(invalidations.get() > 0);
    // Allow the last already scheduled wakeup to drain.
    executor.advance_clock(Duration::from_millis(70));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).status_clock.read(cx).tick.is_none()));
}
