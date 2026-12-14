//! Paint small moving marks over cached rows without invalidating their layout.

use super::Clock;
use gpui::{
    App, Bounds, ContentMask, Entity, Hsla, Negate as _, Pixels, TransformationMatrix, Window,
    canvas, fill, prelude::*, px, radians,
};
use std::{cell::RefCell, rc::Rc, time::Instant};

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
    fn paint(&self, window: &mut Window, cx: &App) {
        let seconds = match self.mark {
            Mark::SessionSpinner => 0.9,
            Mark::ToolSpinner => 0.8,
            Mark::ProgressDot => 1.5,
        };
        let phase = (self.start.elapsed().as_secs_f64() / seconds).fract() as f32;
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
                    .use_keyed_state(id, cx, |_, _| Instant::now())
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
                clock.update(cx, |clock, cx| clock.request(None, window, cx));
                for slot in slots.iter() {
                    slot.paint(window, cx);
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
