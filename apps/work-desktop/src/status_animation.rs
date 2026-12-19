//! Repeat small status animations without notifying the workbench on every display frame.

#[path = "status_animation/layer.rs"]
mod layer;
pub(super) use layer::{Layer, Mark};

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
    stream_until: Option<Instant>,
}

fn interval(active: bool, streaming: bool) -> Duration {
    if !active {
        Duration::from_millis(100)
    } else if streaming {
        Duration::from_millis(60)
    } else {
        Duration::from_secs(1) / 30
    }
}

// A conversation status can stay visible for minutes. Two cycles acknowledge
// its appearance, then the steady mark can ride on ordinary content paints.
fn animation_phase(elapsed: Duration, period: Duration, steady: Option<f32>) -> (f32, bool) {
    if let Some(phase) = steady.filter(|_| elapsed >= period * 2) {
        return (phase, false);
    }
    (
        (elapsed.as_secs_f64() / period.as_secs_f64()).fract() as f32,
        true,
    )
}

impl Clock {
    // The next text paint advances all visible marks. Cancel the old deadline
    // and let paint re-arm it once, even if several deltas arrive in one frame.
    pub(super) fn text_update(&mut self) {
        self.tick = None;
        self.transcript = None;
        self.stream_until = Some(Instant::now() + Duration::from_millis(120));
    }

    pub(super) fn request(
        &mut self,
        transcript: Option<EntityId>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.transcript = transcript.or(self.transcript);
        if self.tick.is_some() {
            return;
        }
        // Limit only animation-driven draws. Input and streaming updates can
        // still paint at any time and use the actual elapsed animation phase.
        if !crate::background::can_animate(window) {
            self.transcript = None;
            return;
        }
        let streaming = self
            .stream_until
            .is_some_and(|until| Instant::now() < until);
        let timer = cx
            .background_executor()
            .timer(interval(window.is_window_active(), streaming));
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
        id: impl Into<ElementId>,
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
            steady: None,
            animating: false,
            render: Some(Box::new(move |phase| render(phase).into_any_element())),
        }
    }
}

pub(super) struct Indicator {
    id: ElementId,
    clock: Entity<Clock>,
    transcript: EntityId,
    period: Duration,
    steady: Option<f32>,
    animating: bool,
    render: Option<Box<dyn FnOnce(f32) -> AnyElement>>,
}

impl Indicator {
    pub(super) fn settle_at(mut self, phase: f32) -> Self {
        self.steady = Some(phase);
        self
    }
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
        let now = cx.background_executor().now();
        let start = window.with_element_state(id.unwrap(), |start, _| {
            let start = start.unwrap_or(now);
            (start, start)
        });
        let (phase, animating) = animation_phase(now - start, self.period, self.steady);
        self.animating = animating;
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
        if self.animating && bounds.intersects(&window.content_mask().bounds) {
            self.clock.update(cx, |clock, cx| {
                clock.request(
                    (window.current_view() == self.transcript).then_some(self.transcript),
                    window,
                    cx,
                )
            });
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
        executor.advance_clock(Duration::from_millis(105));
        cx.run_until_parked();
        assert_eq!(ticks.get(), expected);
        assert_eq!(invalidations.get(), 0);
    }

    executor.advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    let settled_ticks = ticks.get();
    for _ in 0..3 {
        executor.advance_clock(Duration::from_millis(105));
        cx.run_until_parked();
    }
    cx.update(|_, cx| {
        let shell = view.read(cx);
        assert!(shell.status_clock.read(cx).tick.is_none());
        assert_eq!(
            shell.snapshot.sessions[3].activity,
            Some(SessionActivity::Running)
        );
    });
    assert_eq!(ticks.get(), settled_ticks);
    assert_eq!(invalidations.get(), 0);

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
    executor.advance_clock(Duration::from_millis(105));
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).status_clock.read(cx).tick.is_none()));
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn tool_ticks_reuse_the_transcript(cx: &mut gpui::TestAppContext) {
    use crate::{
        Workbench,
        data::{SessionFrame, Snapshot},
    };
    use gpui::{AppContext as _, px, size};
    use work_core::{MessageBlock, RunPhase, RunProjection, ToolStatus};

    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let executor = cx.executor();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Shell::new(Snapshot::fixture(), None, window.appearance(), cx));
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();
    let shell = cx.update(|window, cx| {
        Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    let history = std::sync::Arc::new(
        (0..40)
            .map(|i| {
                serde_json::json!({
                    "entryId": format!("history-{i}"),
                    "role": if i % 2 == 0 { "user" } else { "assistant" },
                    "content": format!("Message {i}")
                })
            })
            .collect::<Vec<_>>(),
    );
    let send = |running: bool, cx: &mut App| {
        shell.update(cx, |shell, cx| {
            let index = shell.session.unwrap();
            let session_id = shell.snapshot.sessions[index].id.clone();
            let mut projection = RunProjection::new(&session_id);
            projection.phase = RunPhase::Tool;
            projection.blocks.push(MessageBlock::ToolCall {
                id: "call".into(),
                name: "ls".into(),
                arguments: "{}".into(),
                output: String::new(),
                status: if running {
                    ToolStatus::Running
                } else {
                    ToolStatus::Completed
                },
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
                    dialogs: vec![],
                    pending_resume: false,
                    event: if running {
                        "tool_execution_start"
                    } else {
                        "tool_execution_end"
                    }
                    .into(),
                    tool_call_id: Some("call".into()),
                    thinking_boundary: None,
                    compaction_active: None,
                    observed_at: Instant::now() - Duration::from_secs(4),
                },
                cx,
            );
        })
    };
    cx.update(|_, cx| send(true, cx));
    cx.run_until_parked();
    let renders = |cx: &App| shell.read(cx).transcript.view.read(cx).renders;
    for expanded in [false, true] {
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.preferences.expand_tool_activity = expanded;
                cx.notify();
            })
        });
        cx.run_until_parked();
        // Allow the new card height and scroll anchor to settle before counting
        // animation-only frames.
        executor.advance_clock(Duration::from_millis(105));
        cx.run_until_parked();
        let before = cx.update(|_, cx| renders(cx));
        assert!(before > 0);
        let layer = cx.update(|_, cx| shell.read(cx).transcript.indicators.clone());
        let positions = layer.centers();
        assert_eq!(positions.len(), 1, "expanded={expanded}");
        let paints = layer.paints.get();
        for _ in 0..3 {
            executor.advance_clock(Duration::from_millis(105));
            cx.run_until_parked();
        }
        assert!(layer.paints.get() >= paints + 3);
        assert_eq!(layer.centers(), positions);
        cx.update(|_, cx| assert_eq!(renders(cx), before, "expanded={expanded}"));
    }
    let timer = |cx: &App| shell.read(cx).runtime.tool_timings.tick_pending();
    let layer = cx.update(|_, cx| shell.read(cx).transcript.indicators.clone());
    let position = cx.update(|_, cx| {
        assert!(timer(cx));
        shell.read(cx).transcript.scroll.bounds().center()
    });
    cx.simulate_mouse_move(position, None, Default::default());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(1100.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(layer.centers().is_empty());
    // A tick already scheduled before scrolling can drain, but cannot rearm.
    executor.advance_clock(Duration::from_millis(1100));
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(!timer(cx));
        shell.update(cx, |shell, cx| {
            shell.show_latest_messages();
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert_eq!(layer.centers().len(), 1);
    cx.update(|_, cx| {
        assert!(timer(cx));
        send(false, cx);
    });
    cx.run_until_parked();
    assert!(layer.centers().is_empty());
    cx.update(|_, cx| {
        assert!(!timer(cx));
        assert!(shell.read(cx).status_clock.read(cx).tick.is_some());
    });
    // The composer is still waiting for the next reply after the tool ended.
    executor.advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.reply_progress().is_some());
        assert!(shell.status_clock.read(cx).tick.is_none());
    });
}

#[test]
fn streamed_text_can_drive_status_paints_without_an_intermediate_tick() {
    assert_eq!(interval(true, false), Duration::from_secs(1) / 30);
    assert!(interval(true, true) > Duration::from_millis(33));
    assert_eq!(interval(false, true), interval(false, false));
    assert!(interval(false, false) >= Duration::from_millis(100));
}
