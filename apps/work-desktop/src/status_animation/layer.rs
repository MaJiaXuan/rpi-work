//! Paint small moving marks over cached rows without invalidating their layout.

use super::{Clock, animation_phase};
use gpui::{
    App, Bounds, ContentMask, Entity, Hsla, Negate as _, Pixels, TransformationMatrix, Window,
    canvas, fill, prelude::*, px, radians,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(in crate::shell) enum Mark {
    SessionSpinner,
    ToolSpinner,
    ProgressDot,
}

impl Mark {
    pub(in crate::shell) fn pulse(phase: f32) -> f32 {
        let pulse = (1.0 - (phase * std::f32::consts::TAU).cos()) * 0.5;
        0.35 + 0.65 * pulse
    }
}

struct Slot {
    mark: Mark,
    color: Hsla,
    bounds: Bounds<Pixels>,
    clip: ContentMask<Pixels>,
    start: Instant,
}

impl Slot {
    fn paint(&self, now: Instant, window: &mut Window, cx: &App) -> bool {
        let (millis, steady) = match self.mark {
            Mark::SessionSpinner => (900, 0.0),
            Mark::ToolSpinner => (800, 0.0),
            Mark::ProgressDot => (1500, 0.5),
        };
        let (phase, animating) = animation_phase(
            now - self.start,
            Duration::from_millis(millis),
            Some(steady),
        );
        window.with_content_mask(Some(self.clip.clone()), |window| {
            if matches!(self.mark, Mark::ProgressDot) {
                window.paint_quad(
                    fill(self.bounds, self.color.opacity(Mark::pulse(phase)))
                        .corner_radii(self.bounds.size.width / 2.),
                );
            } else {
                let center = self.bounds.center().scale(window.scale_factor());
                let rotation = TransformationMatrix::unit()
                    .translate(center)
                    .rotate(radians(phase * std::f32::consts::TAU))
                    .translate(center.negate());
                let _ = window.paint_svg(self.bounds, "spinner".into(), rotation, self.color, cx);
            }
        });
        animating
    }
}

#[derive(Clone, Default)]
pub(in crate::shell) struct Layer {
    slots: Rc<RefCell<Vec<Slot>>>,
    #[cfg(all(test, feature = "ui-tests"))]
    pub(in crate::shell) paints: Rc<std::cell::Cell<usize>>,
}

impl Layer {
    // Clear only on a cache miss. A hit replays the same layout and scroll clip.
    pub(in crate::shell) fn clear(&self) {
        self.slots.borrow_mut().clear();
    }

    pub(in crate::shell) fn slot(&self, mark: Mark, color: Hsla) -> impl IntoElement + use<> {
        let (id, size) = match mark {
            Mark::SessionSpinner => ("session-spinner", 13.),
            Mark::ToolSpinner => ("tool-running-spinner", 14.),
            Mark::ProgressDot => ("activity-progress-fade", 6.),
        };
        let slots = self.slots.clone();
        canvas(
            move |bounds, window, cx| {
                let start = *window
                    .use_keyed_state(id, cx, |_, cx| cx.background_executor().now())
                    .read(cx);
                let clip = window.content_mask();
                if !clip.bounds.is_empty() && bounds.intersects(&clip.bounds) {
                    slots.borrow_mut().push(Slot {
                        mark,
                        color,
                        bounds,
                        clip,
                        start,
                    });
                }
            },
            |_, _, _, _| {},
        )
        .size(px(size))
        .flex_none()
    }

    pub(in crate::shell) fn overlay(&self, clock: &Entity<Clock>) -> impl IntoElement + use<> {
        let layer = self.clone();
        let clock = clock.clone();
        canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let slots = layer.slots.borrow();
                if slots.is_empty() {
                    return;
                }
                #[cfg(all(test, feature = "ui-tests"))]
                layer.paints.set(layer.paints.get() + 1);
                let now = cx.background_executor().now();
                let mut animating = false;
                for slot in slots.iter() {
                    animating |= slot.paint(now, window, cx);
                }
                if animating {
                    clock.update(cx, |clock, cx| clock.request(None, window, cx));
                }
            },
        )
        .absolute()
        .inset_0()
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub(in crate::shell) fn centers(&self) -> Vec<gpui::Point<Pixels>> {
        self.slots
            .borrow()
            .iter()
            .map(|slot| slot.bounds.center())
            .collect()
    }
}
