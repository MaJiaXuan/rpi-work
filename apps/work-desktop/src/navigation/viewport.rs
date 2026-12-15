//! Keep one scroll handle across mixed-height headers, projects and sessions.
//! Keep keyboard entry points and neighbours mounted across offscreen gaps.
use super::*;
use std::{cell::RefCell, collections::HashMap};

pub(super) enum Item {
    Fixed(AnyElement),
    Session {
        index: usize,
        inactive: Option<Entity<Shell>>,
        depth: usize,
        nested: bool,
        selected: bool,
        attention: bool,
    },
}

impl From<AnyElement> for Item {
    fn from(value: AnyElement) -> Self {
        Self::Fixed(value)
    }
}

pub(super) type Heights = Rc<RefCell<HashMap<ElementId, Pixels>>>;

#[derive(Default)]
pub(super) struct Measurements {
    fixed: Vec<(usize, ElementId)>,
    gaps: Vec<usize>,
}

impl Measurements {
    pub(super) fn update(&self, scroll: &ScrollHandle, heights: &Heights) -> bool {
        let mut measured = heights.borrow_mut();
        measured.clear();
        for (index, id) in &self.fixed {
            if let Some(bounds) = scroll.bounds_for_item(*index) {
                measured.insert(id.clone(), bounds.size.height);
            }
        }
        // A jump, viewport resize or filter change can clamp the offset during
        // prepaint. Rebuild the list once at its corrected position.
        let viewport = scroll.bounds();
        let offset = scroll.offset().y;
        self.gaps.iter().any(|index| {
            scroll.bounds_for_item(*index).is_some_and(|gap| {
                gap.bottom() + offset > viewport.top() && gap.top() + offset < viewport.bottom()
            })
        })
    }
}

pub(super) type Visible = Vec<(Option<ElementId>, AnyElement)>;

pub(super) fn visible(
    shell: &Shell,
    rows: Vec<(ElementId, Item)>,
    focused: Option<usize>,
    window: &Window,
    cx: &Context<Shell>,
) -> (Visible, Measurements) {
    let panel = &shell.navigation;
    let virtualize = rows.len() > 48;
    let scroll = &panel.scroll;
    let top = -scroll.offset().y;
    let height = scroll
        .bounds()
        .size
        .height
        .max(window.viewport_size().height);
    let overscan = px(240.);
    let heights = panel.heights.borrow();
    let mut y = px(0.);
    let mut gap = px(0.);
    let mut visible = Vec::new();
    let mut measurements = Measurements::default();
    let flush = |out: &mut Visible, m: &mut Measurements, gap: &mut Pixels| {
        if *gap > px(0.) {
            m.gaps.push(out.len());
            out.push((None, div().flex_none().h(*gap).into_any_element()));
            *gap = px(0.);
        }
    };
    let mut rows = rows.into_iter().enumerate().peekable();
    let mut first_in_group = true;
    while let Some((logical, (id, row))) = rows.next() {
        let element = match row {
            Item::Fixed(element) => {
                first_in_group = true;
                flush(&mut visible, &mut measurements, &mut gap);
                y += heights.get(&id).copied().unwrap_or(px(34.));
                measurements.fixed.push((visible.len(), id.clone()));
                element
            }
            Item::Session {
                index,
                inactive,
                depth,
                nested,
                selected,
                attention,
            } => {
                let extent = super::super::sidebar::session_extent(attention);
                // Keep both entry points for Tab/Shift-Tab, plus the focused
                // row and its neighbours. GPUI refreshes on each focus change,
                // so the next step exists even across a long offscreen gap.
                let last = !matches!(rows.peek(), Some((_, (_, Item::Session { .. }))));
                let keep =
                    first_in_group || last || focused.is_some_and(|at| at.abs_diff(logical) <= 1);
                first_in_group = false;
                let skip = virtualize
                    && !keep
                    && (y + extent < top - overscan || y > top + height + overscan);
                y += extent;
                if skip {
                    gap += extent;
                    continue;
                }
                flush(&mut visible, &mut measurements, &mut gap);
                let target = inactive.as_ref().map_or(shell, |view| view.read(cx));
                shell.session_row(
                    SessionRow {
                        index,
                        session: &target.snapshot.sessions[index],
                        inactive: inactive.as_ref(),
                    },
                    depth,
                    nested,
                    selected,
                    cx,
                )
            }
        };
        visible.push((Some(id), element));
    }
    flush(&mut visible, &mut measurements, &mut gap);
    (visible, measurements)
}
