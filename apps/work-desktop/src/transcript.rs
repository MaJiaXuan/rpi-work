//! Reading position and tool expansion for the native transcript.

use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{Arc, Weak as WeakHistory},
    time::Duration,
};

use super::transcript_rows::MessageMarkdown;
use gpui::{
    App, AsyncApp, BackgroundExecutor, Bounds, Context, Div, IntoElement, Pixels, Point, Render,
    ScrollHandle, Size, Task, WeakEntity, Window, div, point, prelude::*, px,
};
use gpui_component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarShow};
use serde_json::{Value, json};

use super::{Shell, session_storage};

use super::{Row, present_rows, transcript_history, transcript_search, user_history};
use crate::data::{SessionFrame, Snapshot};
use work_viewmodel::{session_controls::PendingRequests, transcript::TranscriptOrder};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RowChange {
    None,
    StreamingTail,
    All,
}

/// Rows and their history, geometry and focus must follow the same session.
pub(super) struct State {
    pub(super) rows: Vec<Row>,
    pub(super) history: Arc<Vec<Value>>,
    pub(super) earlier: transcript_history::History,
    pub(super) session: Option<usize>,
    pub(super) scroll: ScrollHandle,
    pub(super) focus: gpui::FocusHandle,
    pub(super) search: transcript_search::Find,
    pub(super) user_history: user_history::History,
    pub(super) reading_keyboard_focus: bool,
    pub(super) reading: Reading,
    pub(super) view: gpui::Entity<View>,
    pub(super) indicators: super::status_animation::Layer,
    order: TranscriptOrder,
    pub(super) rows_revision: u64,
}

impl State {
    pub(super) fn new(
        snapshot: &Snapshot,
        session: Option<usize>,
        cx: &mut Context<Shell>,
    ) -> Self {
        let mut order = TranscriptOrder::default();
        let rows = present_rows(
            &mut order,
            "fixture",
            &snapshot.history,
            &snapshot.blocks,
            None,
            PendingRequests::default(),
            &[],
        );
        let shell = cx.weak_entity();
        Self {
            rows,
            history: snapshot.history.clone(),
            earlier: Default::default(),
            session,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            search: transcript_search::Find::new(cx),
            user_history: user_history::History::new(cx),
            reading_keyboard_focus: false,
            reading: Reading::default(),
            indicators: Default::default(),
            view: cx.new(|_| View {
                shell,
                geometry: (0.0, 0.0),
                #[cfg(all(test, feature = "ui-tests"))]
                renders: 0,
            }),
            order,
            rows_revision: 0,
        }
    }

    pub(super) fn reset_search(&mut self) {
        self.search.reset();
        self.earlier = Default::default();
        self.user_history.reset();
    }

    pub(super) fn switch(&mut self, previous: Option<usize>, next: Option<usize>, live: bool) {
        self.reading.switch(previous, next, &self.scroll, live);
        self.scroll = ScrollHandle::new();
        if live {
            self.session = None;
            self.rows = Vec::new();
            self.rows_revision = self.rows_revision.wrapping_add(1);
            // TranscriptOrder keeps keys monotonic across sessions. Its next
            // update discards the old anchors without recycling element IDs.
            self.history = Arc::default();
        }
    }

    /// Never seed live ordering, command state or pagination from a disk preview.
    #[cfg(unix)]
    pub(super) fn preview(&mut self, index: usize, id: &str, messages: Vec<Value>) {
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            id,
            &messages,
            &[],
            None,
            PendingRequests::default(),
            &[],
        );
        if !rows.is_empty() {
            self.history = Arc::new(messages);
            self.rows = rows;
            self.rows_revision = self.rows_revision.wrapping_add(1);
            self.session = Some(index);
        }
    }

    /// New frames and older pages must use exactly the same ordering and row identity rules.
    pub(super) fn refresh(
        &mut self,
        frame: &SessionFrame,
        pending: PendingRequests,
        previous_stream: Option<&SessionFrame>,
    ) -> RowChange {
        let history = self.earlier.merge(frame, &self.history);
        // The merged Arc changes on pagination as well as live history replacement.
        // Only an unchanged prefix can keep its display order and search matches.
        if let Some(previous) = previous_stream
            && Arc::ptr_eq(&self.history, &history)
            && let Some(tail) = self.rows.last_mut()
            && tail.append_streaming_text(&previous.projection.blocks, &frame.projection.blocks)
        {
            return RowChange::StreamingTail;
        }
        let rows = present_rows(
            &mut self.order,
            &frame.session_id,
            &history,
            &frame.projection.blocks,
            Some(&frame.projection),
            pending,
            &self.rows,
        );
        // A new projection can change the contents of a group under the same
        // key. Appending the live tail alone leaves historical groups intact.
        if !Arc::ptr_eq(&self.history, &history)
            || self
                .rows
                .iter()
                .zip(&rows)
                .any(|(old, new)| old.activity_changed(new))
        {
            self.reading.invalidate_activity();
        }
        self.history = history;
        self.rows = rows;
        self.rows_revision = self.rows_revision.wrapping_add(1);
        RowChange::All
    }
}

pub(super) struct View {
    pub(super) shell: WeakEntity<Shell>,
    pub(super) geometry: (f32, f32),
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) renders: usize,
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(all(test, feature = "ui-tests"))]
        {
            self.renders += 1;
        }
        let (inset, width) = self.geometry;
        let content = self
            .shell
            .update(cx, |shell, cx| {
                shell.transcript.indicators.clear();
                shell
                    .transcript(inset, width, window, cx)
                    .into_any_element()
            })
            .ok();
        div().size_full().flex().flex_col().children(content)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Position {
    Bottom,
    Offset(Pixels),
    Anchor {
        key: String,
        durable: bool,
        within_row: Pixels,
        offset: Pixels,
    },
}

impl Position {
    fn value(&self) -> Value {
        match self {
            Self::Bottom => json!({ "bottom": true }),
            Self::Offset(offset)
            | Self::Anchor {
                offset,
                durable: false,
                ..
            } => {
                json!({ "offset": f32::from(*offset) })
            }
            Self::Anchor {
                key,
                durable: true,
                within_row,
                offset,
            } => json!({
                "key": key,
                "withinRow": f32::from(*within_row),
                "offset": f32::from(*offset),
            }),
        }
    }

    fn from_value(value: &Value) -> Option<Self> {
        if value["bottom"].as_bool() == Some(true) {
            return Some(Self::Bottom);
        }
        let pixels = |name: &str| {
            let value = value[name].as_f64()? as f32;
            value.is_finite().then(|| px(value))
        };
        let offset = pixels("offset")?;
        match (value["key"].as_str(), pixels("withinRow")) {
            (Some(key), Some(within_row)) => Some(Self::Anchor {
                key: key.into(),
                durable: true,
                within_row,
                offset,
            }),
            _ => Some(Self::Offset(offset)),
        }
    }
}

#[derive(Default, PartialEq)]
struct Geometry {
    rows: Vec<(String, bool, Pixels)>,
    max: Pixels,
}

impl Geometry {
    fn has_later_content(&self, offset: Pixels) -> bool {
        self.max > px(0.0) && offset > -self.max
    }

    fn position(&self, offset: Pixels) -> Position {
        if !self.has_later_content(offset) {
            return Position::Bottom;
        }
        self.anchor(offset)
    }

    fn anchor(&self, offset: Pixels) -> Position {
        let offset = offset.min(px(0.0));
        let index = self.rows.partition_point(|(_, _, top)| *top <= -offset);
        self.rows.get(index.saturating_sub(1)).map_or(
            Position::Offset(offset),
            |(key, durable, top)| Position::Anchor {
                key: key.clone(),
                durable: *durable,
                within_row: *top + offset,
                offset,
            },
        )
    }

    fn user_at(&self, offset: Pixels, height: Pixels) -> Option<String> {
        let edge = -offset + (height * 0.15).min(px(96.0));
        let index = self.rows.partition_point(|(_, _, top)| *top <= edge);
        self.rows[..index]
            .iter()
            .rev()
            .chain(self.rows[index..].iter())
            .find(|(key, _, _)| key.starts_with("user/"))
            .map(|(key, _, _)| key.clone())
    }

    fn offset(&self, position: Position) -> Pixels {
        let offset = match position {
            Position::Bottom => -self.max,
            Position::Offset(offset) => offset,
            Position::Anchor {
                key,
                durable,
                within_row,
                offset,
            } => self
                .rows
                .iter()
                .find(|(candidate, stable, _)| candidate == &key && (!durable || *stable))
                .map_or(offset, |(_, _, top)| within_row - *top),
        };
        offset.clamp(-self.max, px(0.0))
    }
}

#[derive(Default)]
struct Viewport {
    geometry: Option<Geometry>,
    measured_rows: Option<MeasuredRows>,
    restore: Option<Position>,
    last_layout_offset: Option<Pixels>,
    later_content: bool,
    active_user: Option<String>,
    jumped_user: Option<String>,
    revision: u64,
    disclosure_changed: bool,
}

#[derive(Clone)]
struct ReadingScrollbar {
    scroll: ScrollHandle,
    viewport: Weak<RefCell<Viewport>>,
    shell: WeakEntity<Shell>,
    app: AsyncApp,
}

impl ScrollbarHandle for ReadingScrollbar {
    fn offset(&self) -> Point<Pixels> {
        self.scroll.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        if self.scroll.offset() == offset {
            return;
        }
        self.scroll.set_offset(offset);
        let viewport = self.viewport.clone();
        let shell = self.shell.clone();
        let scroll = self.scroll.clone();
        // Track clicks also use this path. Refresh and check pagination outside input dispatch.
        self.app
            .spawn(async move |cx| {
                let _ = shell.update(cx, |shell, cx| {
                    if viewport.ptr_eq(&Rc::downgrade(&shell.transcript.reading.viewport)) {
                        shell.load_earlier_near_top(scroll.offset().y, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
    }

    fn content_size(&self) -> Size<Pixels> {
        self.scroll.max_offset() + self.scroll.bounds().size
    }
}

#[derive(PartialEq)]
pub(super) struct RowStyle {
    pub width: f32,
    pub font_size: f32,
    pub code_size: f32,
    pub activity_size: f32,
    pub line_height: f32,
    pub classic: bool,
    pub compact: bool,
    pub code_numbers: bool,
    pub wrap_code: bool,
    pub avatars: [bool; 2],
    pub fork_messages: bool,
    pub edit_messages: bool,
}

pub(super) enum StableRow {
    User(Weak<MessageMarkdown>),
    Activity {
        revision: u64,
        expanded: bool,
    },
    Assistant {
        view: Weak<MessageMarkdown>,
        progress: bool,
        actions: bool,
    },
}

impl StableRow {
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::User(view), Self::User(next)) => Weak::ptr_eq(view, next),
            (
                Self::Activity { revision, expanded },
                Self::Activity {
                    revision: next,
                    expanded: next_expanded,
                },
            ) => revision == next && expanded == next_expanded,
            (
                Self::Assistant {
                    view,
                    progress,
                    actions,
                },
                Self::Assistant {
                    view: next_view,
                    progress: next_progress,
                    actions: next_actions,
                },
            ) => {
                Weak::ptr_eq(view, next_view)
                    && progress == next_progress
                    && actions == next_actions
            }
            _ => false,
        }
    }
}

/// A summary has a fixed-height header, one fixed-height row per visible
/// file, and an optional row for the reply actions moved below it.
#[derive(PartialEq)]
pub(super) struct SummaryLayout {
    pub(super) visible_files: usize,
    pub(super) reply_actions: bool,
}

pub(super) struct RowMeasurement {
    pub(super) first: usize,
    pub(super) search_jump: Option<usize>,
    pub(super) summaries: HashMap<usize, SummaryLayout>,
    history: WeakHistory<Vec<Value>>,
    style: RowStyle,
    stable: Vec<Option<StableRow>>,
}

impl RowMeasurement {
    pub(super) fn new(
        history: &Arc<Vec<Value>>,
        style: RowStyle,
        stable: Vec<Option<StableRow>>,
    ) -> Self {
        Self {
            first: 0,
            search_jump: None,
            summaries: HashMap::new(),
            history: Arc::downgrade(history),
            style,
            stable,
        }
    }
}

struct MeasuredRows {
    input: Rc<RowMeasurement>,
    heights: Vec<Pixels>,
}

impl MeasuredRows {
    fn reusable_heights(
        &self,
        geometry: &Geometry,
        input: &RowMeasurement,
        keys: &[(String, bool)],
        visible: [std::ops::Range<Pixels>; 2],
    ) -> Vec<Option<Pixels>> {
        if self.input.style != input.style {
            return Vec::new();
        }
        // Loading earlier messages replaces the history Arc. Align the old
        // suffix only if every key still matches. Text rows also require the
        // exact Markdown instance retained by RowBuilder for unchanged source.
        let added = if WeakHistory::ptr_eq(&self.input.history, &input.history) {
            0
        } else {
            let added = input.stable.len().saturating_sub(self.input.stable.len());
            if added == 0
                || self.input.first != 0
                || !keys
                    .iter()
                    .skip(added)
                    .zip(&geometry.rows)
                    .all(|((key, _), (old, _, _))| key == old)
            {
                return Vec::new();
            }
            added
        };
        keys.iter()
            .zip(&input.stable)
            .enumerate()
            .map(|(index, ((key, _), row))| {
                // The previous layout may only contain the latest rows.
                let previous = index.checked_sub(added)?;
                let local = previous.checked_sub(self.input.first)?;
                let (previous_key, _, top) = geometry.rows.get(local)?;
                let height = *self.heights.get(local)?;
                let previous_row = self.input.stable.get(previous)?.as_ref()?;
                if added != 0 && matches!(previous_row, StableRow::Activity { .. }) {
                    return None;
                }
                (previous_key == key
                    && self.input.summaries.get(&previous) == input.summaries.get(&index)
                    && visible.iter().all(|area| {
                        area.is_empty() || *top + height <= area.start || *top >= area.end
                    })
                    && row.as_ref()?.matches(previous_row))
                .then_some(height)
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Reading {
    viewport: Rc<RefCell<Viewport>>,
    positions: HashMap<usize, Position>,
    open: HashMap<usize, HashMap<String, bool>>,
    activity_revision: u64,
    checkpoints: HashMap<usize, Checkpoint>,
    save_task: Option<Task<()>>,
}

type ReadingWriter = session_storage::CheckpointWriter<Value>;

struct Checkpoint {
    writer: ReadingWriter,
    requested: Value,
}

impl Reading {
    pub(super) fn transfer(&mut self, from: usize, destination: &mut Self, to: usize) {
        if let Some(position) = self.positions.remove(&from) {
            destination.positions.insert(to, position);
        }
        if let Some(open) = self.open.remove(&from) {
            destination.open.insert(to, open);
            destination.invalidate_activity();
        }
        if let Some(checkpoint) = self.checkpoints.remove(&from) {
            destination.checkpoints.insert(to, checkpoint);
        }
    }

    pub(super) fn start_at_top() -> Self {
        Self {
            viewport: Rc::new(RefCell::new(Viewport {
                restore: Some(Position::Offset(px(0.0))),
                ..Viewport::default()
            })),
            ..Self::default()
        }
    }

    fn position(&self, scroll: &ScrollHandle) -> Option<Position> {
        let viewport = self.viewport.borrow();
        viewport.restore.clone().or_else(|| {
            viewport
                .geometry
                .as_ref()
                .map(|geometry| geometry.position(scroll.offset().y))
        })
    }

    pub(super) fn load(&mut self, session: usize, path: PathBuf) {
        if self.checkpoints.contains_key(&session) {
            return;
        }
        let saved = match session_storage::read(&path) {
            Ok(value) => value.unwrap_or_default(),
            Err(error) => {
                eprintln!("Could not restore conversation reading state: {error}");
                Value::Null
            }
        };
        if let Some(position) = Position::from_value(&saved["position"]) {
            self.positions.insert(session, position);
        }
        if let Some(open) = saved.get("open").and_then(Value::as_object) {
            self.invalidate_activity();
            self.open.insert(
                session,
                open.iter()
                    .filter_map(|(key, value)| Some((key.clone(), value.as_bool()?)))
                    .collect(),
            );
        }
        self.checkpoints.insert(
            session,
            Checkpoint {
                writer: ReadingWriter::new(
                    path,
                    session_storage::write,
                    "conversation reading state",
                ),
                requested: saved,
            },
        );
    }

    pub(super) fn writers(&self) -> impl Iterator<Item = ReadingWriter> + '_ {
        self.checkpoints
            .values()
            .map(|checkpoint| checkpoint.writer.clone())
    }

    fn checkpoint(
        &mut self,
        session: Option<usize>,
        scroll: &ScrollHandle,
    ) -> Option<(&ReadingWriter, Value)> {
        let (session, position) = session.zip(self.position(scroll))?;
        let checkpoint = self.checkpoints.get_mut(&session)?;
        let open = self.open.get(&session);
        if checkpoint.requested.is_null()
            && position == Position::Bottom
            && open.is_none_or(HashMap::is_empty)
        {
            return None;
        }
        let record = json!({
            "position": position.value(),
            "open": open.map_or_else(|| json!({}), |open| json!(open)),
        });
        if checkpoint.requested == record && !checkpoint.writer.failed() {
            return None;
        }
        checkpoint.requested = record.clone();
        Some((&checkpoint.writer, record))
    }

    pub(super) fn switch(
        &mut self,
        previous: Option<usize>,
        next: Option<usize>,
        scroll: &ScrollHandle,
        start_at_bottom: bool,
    ) {
        self.save_task.take();
        if let Some((previous, position)) = previous.zip(self.position(scroll)) {
            self.positions.insert(previous, position);
        }
        self.viewport = Rc::new(RefCell::new(Viewport {
            restore: next.map(|session| {
                self.positions
                    .get(&session)
                    .cloned()
                    .unwrap_or(if start_at_bottom {
                        Position::Bottom
                    } else {
                        Position::Offset(px(0.0))
                    })
            }),
            ..Viewport::default()
        }));
    }

    pub(super) fn is_open(&self, session: Option<usize>, key: &str, default: bool) -> bool {
        session
            .and_then(|session| self.open.get(&session))
            .and_then(|open| open.get(key))
            .copied()
            .unwrap_or(default)
    }

    pub(super) fn set_open(&mut self, session: Option<usize>, key: String, open: bool) {
        if let Some(session) = session {
            self.open.entry(session).or_default().insert(key, open);
            self.invalidate_activity();
            self.viewport.borrow_mut().disclosure_changed = true;
        }
    }

    pub(super) fn disclosure_changed(&self) -> bool {
        self.viewport.borrow().disclosure_changed
    }

    fn invalidate_activity(&mut self) {
        self.activity_revision = self.activity_revision.wrapping_add(1);
    }

    pub(super) fn activity_measurement(&self, expanded: bool) -> StableRow {
        StableRow::Activity {
            revision: self.activity_revision,
            expanded,
        }
    }

    pub(super) fn later_content(&self) -> bool {
        self.viewport.borrow().later_content
    }

    pub(super) fn scrollbar(&self, scroll: &ScrollHandle, cx: &Context<Shell>) -> Div {
        let handle = ReadingScrollbar {
            scroll: scroll.clone(),
            viewport: Rc::downgrade(&self.viewport),
            shell: cx.weak_entity(),
            app: cx.to_async(),
        };
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(16.0))
            .child(Scrollbar::vertical(&handle).scrollbar_show(ScrollbarShow::Hover))
    }

    pub(super) fn scroll_to(&self, scroll: &ScrollHandle, offset: Pixels) {
        let mut state = self.viewport.borrow_mut();
        state.restore = None;
        state.jumped_user = None;
        state.revision = state.revision.wrapping_add(1);
        scroll.set_offset(point(scroll.offset().x, offset));
    }

    pub(super) fn show_start(&self, scroll: &ScrollHandle) {
        self.scroll_to(scroll, px(0.0));
        self.restore_on_layout(scroll, Position::Offset(px(0.0)));
    }

    pub(super) fn show_latest(&self, scroll: &ScrollHandle) {
        // The submitted row and the resized composer may not have been laid out yet.
        self.scroll_to(scroll, -scroll.max_offset().height);
        self.restore_on_layout(scroll, Position::Bottom);
    }

    fn restore_on_layout(&self, scroll: &ScrollHandle, position: Position) {
        let mut state = self.viewport.borrow_mut();
        state.last_layout_offset = Some(scroll.offset().y);
        state.restore = Some(position);
    }

    /// Expanding a long section at the bottom should keep its title in view.
    pub(super) fn preserve_offset(&self, scroll: &ScrollHandle) {
        self.restore_on_layout(scroll, Position::Offset(scroll.offset().y));
    }

    pub(super) fn preserve_top_on_prepend(&self, scroll: &ScrollHandle) {
        // When every row fits, top and bottom share the same scroll offset.
        // Loading earlier messages should keep this view anchored to its rows.
        if scroll.max_offset().height == px(0.0) && scroll.offset().y == px(0.0) {
            let mut state = self.viewport.borrow_mut();
            if state.restore.is_none()
                && let Some(geometry) = &state.geometry
            {
                state.restore = Some(geometry.anchor(px(0.0)));
            }
        }
    }

    pub(super) fn jump_to_row(&self, scroll: &ScrollHandle, key: String) {
        let mut state = self.viewport.borrow_mut();
        let offset = scroll.offset().y;
        state.last_layout_offset = Some(offset);
        state.jumped_user = key.starts_with("user/").then(|| key.clone());
        state.restore = Some(Position::Anchor {
            key,
            durable: false,
            within_row: px(8.0),
            offset,
        });
        state.revision = state.revision.wrapping_add(1);
    }

    pub(super) fn active_user(&self) -> Option<String> {
        self.viewport.borrow().active_user.clone()
    }

    /// Measure a long initial history from the live edge. Keep original indices
    /// for actions and only publish real bounds for the suffix already laid out.
    /// A scroll, restore or page change ends batching and uses the normal anchor.
    pub(super) fn first_row(&self, scroll: &ScrollHandle, input: &RowMeasurement) -> usize {
        // Leave headroom for presenting all messages in the first frame.
        // Later frames only have to lay out the next batch and the live tail.
        const FIRST: usize = 40;
        let state = self.viewport.borrow();
        let count = input.stable.len();
        if count < 2 * FIRST
            || state
                .restore
                .as_ref()
                .is_some_and(|p| *p != Position::Bottom)
            || (state.restore.is_none()
                && state
                    .geometry
                    .as_ref()
                    .is_some_and(|g| g.has_later_content(scroll.offset().y)))
        {
            return 0;
        }
        match &state.measured_rows {
            Some(previous) if WeakHistory::ptr_eq(&previous.input.history, &input.history) => {
                previous
                    .input
                    .first
                    .saturating_sub(2 * FIRST)
                    .min(count - FIRST)
            }
            // A scroll during the first batch needs the remaining bounds at
            // once. Keep expensive tool previews out of this catch-up path.
            None if state.geometry.as_ref().is_none_or(|g| g.rows.len() < FIRST)
                && input.summaries.is_empty()
                && input.stable.iter().all(|row| {
                    matches!(row, Some(StableRow::User(_) | StableRow::Assistant { .. }))
                }) =>
            {
                count - FIRST
            }
            _ => 0,
        }
    }

    pub(super) fn reusable_row_heights(
        &self,
        scroll: &ScrollHandle,
        input: &RowMeasurement,
        keys: &[(String, bool)],
    ) -> Vec<Option<Pixels>> {
        let state = self.viewport.borrow();
        let offset = scroll.offset().y;
        let height = scroll.bounds().size.height;
        let (Some(geometry), Some(measured)) = (&state.geometry, &state.measured_rows) else {
            return Vec::new();
        };
        if height <= px(0.0) {
            return Vec::new();
        }
        let destination = match (&state.restore, input.search_jump) {
            (None, Some(index)) => {
                let Some((key, _)) = keys.get(index) else {
                    return Vec::new();
                };
                let Some((_, _, top)) = geometry.rows.iter().find(|(old, _, _)| old == key) else {
                    return Vec::new();
                };
                Some(*top)
            }
            (Some(position @ Position::Anchor { key, durable, .. }), None)
                if keys
                    .iter()
                    .any(|(candidate, stable)| candidate == key && (!durable || *stable))
                    && geometry.rows.iter().any(|(candidate, stable, _)| {
                        candidate == key && (!durable || *stable)
                    }) =>
            {
                Some(-geometry.offset(position.clone()))
            }
            (None, None) => None,
            (Some(Position::Offset(start)), None) if *start == px(0.0) && offset == *start => None,
            (Some(Position::Bottom), None) if !geometry.has_later_content(offset) => None,
            _ => return Vec::new(),
        };
        // Mount the departure and destination neighborhoods together. Unknown
        // anchors, including rows before an incomplete first layout, measure in full.
        let destination =
            destination.map_or(px(0.)..px(0.), |top| top - height..top + height * 2.0);
        measured.reusable_heights(
            geometry,
            input,
            keys,
            [-offset - height..-offset + height * 2.0, destination],
        )
    }

    pub(super) fn layout(
        &self,
        scroll: ScrollHandle,
        keys: Vec<(String, bool)>,
        measurement: Option<Rc<RowMeasurement>>,
        placeholders: Vec<usize>,
        track_user: bool,
        view: WeakEntity<Shell>,
    ) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let first = measurement.as_ref().map_or(0, |input| input.first);
        let viewport = Rc::clone(&self.viewport);
        let offset_before_layout = scroll.offset().y;
        if !keys.is_empty() {
            let state = viewport.borrow();
            let restore = state.restore.as_ref().filter(|_| {
                state
                    .last_layout_offset
                    .is_none_or(|last| last == offset_before_layout)
            });
            let following = restore.map_or_else(
                || {
                    state
                        .geometry
                        .as_ref()
                        .is_none_or(|geometry| !geometry.has_later_content(offset_before_layout))
                },
                |position| *position == Position::Bottom,
            );
            if following {
                scroll.scroll_to_bottom();
            }
        }
        move |bounds, window, cx| {
            let mut state = viewport.borrow_mut();
            state.disclosure_changed = false;
            if keys.is_empty() {
                state.measured_rows = None;
                return;
            }
            let current = scroll.offset().y;
            // Scroll jumps and dynamic row sizes can move a placeholder into
            // the viewport during prepaint. Invalidate before reusing it again.
            let visible = scroll.bounds();
            let placeholder_visible = placeholders.iter().any(|&index| {
                bounds
                    .get(index)
                    .is_some_and(|row| row.bottom() > visible.top() && row.top() < visible.bottom())
            });
            // GPUI reports child bounds with the scroll offset applied.
            let content_top = scroll.bounds().top() + current;
            let geometry = Geometry {
                rows: keys
                    .iter()
                    .skip(first)
                    .zip(&bounds)
                    .map(|((key, durable), bounds)| {
                        (key.clone(), *durable, bounds.top() - content_top)
                    })
                    .collect(),
                max: scroll.max_offset().height,
            };
            if state
                .last_layout_offset
                .is_some_and(|last| last != offset_before_layout)
            {
                state.restore = None;
                state.jumped_user = None;
            }
            let position = state.restore.take().or_else(|| {
                state
                    .geometry
                    .as_ref()
                    .filter(|previous| **previous != geometry)
                    .map(|previous| previous.position(offset_before_layout))
            });
            let adjustment = position.and_then(|position| {
                let target = geometry.offset(position.clone());
                ((target - current).abs() > px(0.5)).then_some((position, target))
            });
            let target = adjustment.as_ref().map_or(current, |(_, target)| *target);
            let later_content = geometry.has_later_content(target);
            let visibility_changed = state.later_content != later_content;
            let position_changed = state.last_layout_offset != Some(target);
            let user = if track_user {
                state
                    .jumped_user
                    .clone()
                    .filter(|key| keys.iter().any(|(candidate, _)| candidate == key))
                    .or_else(|| geometry.user_at(target, scroll.bounds().size.height))
            } else {
                None
            };
            let user_changed = state.active_user != user;
            state.active_user = user;
            state.later_content = later_content;
            state.geometry = Some(geometry);
            state.measured_rows =
                measurement
                    .as_ref()
                    .filter(|_| !placeholder_visible)
                    .map(|input| MeasuredRows {
                        input: Rc::clone(input),
                        heights: bounds
                            .iter()
                            .take(keys.len() - first)
                            .map(|bounds| bounds.size.height)
                            .collect(),
                    });
            state.last_layout_offset = Some(current);
            state.revision = state.revision.wrapping_add(1);
            if visibility_changed || position_changed || user_changed || placeholder_visible {
                let view = view.clone();
                let viewport = Rc::clone(&viewport);
                window.defer(cx, move |_, cx| {
                    let _ =
                        view.update(cx, |shell, cx| {
                            if Rc::ptr_eq(&shell.transcript.reading.viewport, &viewport) {
                                if position_changed {
                                    shell.schedule_reading_save(cx);
                                }
                                if visibility_changed {
                                    shell.repaint_transcript(cx);
                                }
                                if visibility_changed || user_changed || placeholder_visible {
                                    cx.notify();
                                }
                            } else if user_changed
                                && shell.transcript.user_history.context.as_ref().is_some_and(
                                    |page| Rc::ptr_eq(&page.reading.viewport, &viewport),
                                )
                            {
                                cx.notify();
                            }
                        });
                });
            }
            if let Some((position, target)) = adjustment {
                // Another layout can run before the scheduled frame. Keep the anchor
                // until the newest layout applies it or a scroll supersedes it.
                state.restore = Some(position);
                let revision = state.revision;
                let scroll = scroll.clone();
                let viewport = Rc::clone(&viewport);
                window.defer(cx, move |window, _| {
                    let mut state = viewport.borrow_mut();
                    if state.revision == revision {
                        state.restore = None;
                        if scroll.offset().y == current {
                            scroll.set_offset(point(scroll.offset().x, target));
                            state.last_layout_offset = Some(target);
                            window.refresh();
                        }
                    }
                });
            }
        }
    }
}

impl Shell {
    pub(super) fn load_reading_state(&mut self, index: usize) {
        let Some(node) = session_storage::node_scope(&self.snapshot) else {
            return;
        };
        let Some(directory) = session_storage::directory("gpui-reading") else {
            return;
        };
        let session = &self.snapshot.sessions[index];
        let path = session_storage::file(&directory, &node, &session.project_id, Some(&session.id));
        self.transcript.reading.load(index, path);
    }

    pub(super) fn save_reading_state(&mut self, executor: &BackgroundExecutor) {
        if let Some((writer, value)) = self
            .transcript
            .reading
            .checkpoint(self.session, &self.transcript.scroll)
        {
            writer.enqueue(value, executor);
        }
    }

    pub(super) fn schedule_reading_save(&mut self, cx: &mut Context<Self>) {
        if self.transcript.reading.save_task.is_some()
            || !self
                .session
                .is_some_and(|session| self.transcript.reading.checkpoints.contains_key(&session))
        {
            return;
        }
        let timer = cx.background_executor().timer(Duration::from_millis(300));
        self.transcript.reading.save_task = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |shell, cx| {
                shell.transcript.reading.save_task.take();
                shell.save_reading_state(cx.background_executor());
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ui-tests")]
    fn live_window(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::Entity<Shell>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Shell::new(Snapshot::fixture(), None, window.appearance(), cx));
            crate::prepare_node_view(&view, window, cx, false);
            crate::Workbench::root(view, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(800.)));
        cx.run_until_parked();
        let shell = cx.update(|window, cx| {
            crate::Workbench::from_window(window, cx)
                .unwrap()
                .read(cx)
                .active()
        });
        (shell, cx)
    }

    #[cfg(feature = "ui-tests")]
    fn streaming_frames() -> impl Fn(&str) -> SessionFrame {
        use work_core::{MessageBlock, RunPhase, RunProjection};
        let history = Arc::new((0..64).map(|i| json!({
            "entryId":format!("message-{i}"), "role":if i % 2 == 0 { "user" } else { "assistant" },
            "content": format!("第 {i} 条历史消息")
        })).collect::<Vec<_>>());
        move |text: &str| {
            let mut projection = RunProjection::new("dark");
            projection.phase = RunPhase::Text;
            projection.blocks.push(MessageBlock::Text {
                id: "reply".into(),
                text: text.into(),
            });
            SessionFrame {
                session_id: "dark".into(),
                history: history.clone(),
                message_page: Default::default(),
                projection,
                settlement: None,
                access: None,
                dialogs: vec![],
                pending_resume: false,
                event: "message_update".into(),
                tool_call_id: None,
                thinking_boundary: None,
                compaction_active: None,
                observed_at: std::time::Instant::now(),
            }
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn long_tool_code_wraps_and_remains_scrollable_in_every_preview(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = live_window(cx);
        cx.simulate_resize(gpui::size(px(620.), px(1100.)));
        let line = format!("    {}TAIL", "source_identifier源".repeat(42));
        let long_output = format!("{line}\n{}last output line", "ordinary line\n".repeat(32));
        let observed_patch =
            format!("--- a/code.rs\n+++ b/code.rs\n@@ -20 +20 @@\n-old\n+{line}\n");
        let requested = json!({"path":"code.rs","oldText":"old","newText":line});
        let shell_args = json!({"command":line,"label":line});
        let shell_details = json!({"stdout":long_output,"stderr":line,"exit_code":1});
        let code_result = json!({"status":"completed","result":line,"error":line,"logs":[],"calls":[],"durationMs":1}).to_string();
        let empty = json!({});
        let path = json!({"path":"code.rs","offset":98});
        macro_rules! preview {
            ($id:literal, $tool:literal, $args:expr, $output:expr, $details:expr, $tab:expr) => {{
                let output: &str = $output;
                (
                    $id,
                    concat!($id, "-content"),
                    $tool,
                    $args,
                    output,
                    $details,
                    $tab,
                )
            }};
        }
        let cases = [
            preview!("tool-command", "bash", &shell_args, "ok", &empty, None),
            preview!("tool-result", "bash", &empty, &line, &shell_details, None),
            preview!(
                "tool-stderr",
                "bash",
                &empty,
                &line,
                &json!({"stderr":line,"exit_code":1}),
                None
            ),
            preview!(
                "tool-primary",
                "bash",
                &shell_args,
                &line,
                &empty,
                Some("tool-tab/arguments")
            ),
            preview!(
                "tool-arguments",
                "bash",
                &shell_args,
                &line,
                &empty,
                Some("tool-tab/arguments")
            ),
            preview!(
                "tool-read-excerpt",
                "read",
                &path,
                &long_output,
                &empty,
                None
            ),
            preview!(
                "inline-read-file",
                "read",
                &path,
                &long_output,
                &empty,
                None
            ),
            preview!(
                "tool-write-content",
                "write",
                &json!({"path":"code.rs","content":long_output}),
                "File saved",
                &empty,
                None
            ),
            preview!(
                "tool-diff-scroll",
                "edit",
                &requested,
                "Edit requested",
                &empty,
                None
            ),
            preview!(
                "tool-diff-scroll",
                "edit",
                &requested,
                &observed_patch,
                &json!({"patch":observed_patch}),
                None
            ),
            preview!(
                "tool-result",
                "custom_tool",
                &empty,
                &long_output,
                &empty,
                None
            ),
            preview!(
                "tool-raw-result",
                "custom_tool",
                &empty,
                &long_output,
                &empty,
                Some("tool-tab/raw")
            ),
            preview!(
                "codemode-result",
                "codemode",
                &empty,
                &code_result,
                &empty,
                None
            ),
            preview!(
                "codemode-error",
                "codemode",
                &empty,
                &code_result,
                &empty,
                None
            ),
        ];
        let frame = streaming_frames();
        let bounds = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            cx.debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"))
        };
        for (i, (id, content_id, tool, args, output, details, tab)) in cases.into_iter().enumerate()
        {
            let tool_id = format!("call-{i}");
            let mut update = frame("Done");
            update.event.clear();
            let content = if id == "inline-read-file" {
                json!([{"type":"file","name":"code.rs","mimeType":"text/plain","text":output}])
            } else {
                json!([{"type":"text","text":output}])
            };
            update.history = Arc::new(vec![
                json!({"entryId":format!("user-{i}"),"role":"user","content":"Inspect output"}),
                json!({"entryId":format!("assistant-{i}"),"role":"assistant","content":[
                    {"type":"toolCall","id":tool_id,"name":tool,"arguments":args}
                ]}),
                json!({"entryId":format!("result-{i}"),"role":"toolResult","toolCallId":tool_id,
                    "toolName":tool,"isError":false,"details":details,"content":content}),
            ]);
            cx.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    let session = shell.session;
                    shell.preferences.wrap_code = true;
                    shell.preferences.expand_tool_activity = true;
                    shell.apply_frame(session.unwrap(), update, cx);
                    shell.show_latest_messages();
                    shell.repaint_transcript(cx);
                })
            });
            cx.run_until_parked();
            if let Some(selector) = tab {
                let button = bounds(cx, selector);
                cx.simulate_click(button.center(), Default::default());
                cx.run_until_parked();
            }
            let viewport = bounds(cx, id);
            let wrapped = bounds(cx, content_id);
            assert!(wrapped.right() <= viewport.right(), "wrapped {tool}/{id}");
            if wrapped.bottom() > viewport.bottom() + px(2.) {
                let timeline = cx.update(|_, cx| shell.read(cx).transcript.scroll.bounds());
                let visible = viewport.intersect(&timeline);
                assert!(
                    visible.size.height > px(0.),
                    "visible {tool}/{id}: {viewport:?} vs {timeline:?}"
                );
                let position = visible.center();
                cx.simulate_click(position, Default::default());
                cx.simulate_mouse_move(position, None, Default::default());
                cx.simulate_event(gpui::ScrollWheelEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-4000.))),
                    ..Default::default()
                });
                cx.run_until_parked();
                let bottom = bounds(cx, content_id).bottom();
                let viewport = bounds(cx, id);
                let padding = if id == "inline-read-file" {
                    px(4.)
                } else {
                    px(0.)
                };
                assert!(
                    (bottom + padding - viewport.bottom()).abs() <= px(2.),
                    "last line for {tool}/{id}: {bottom:?} vs {viewport:?}"
                );
            }
            cx.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    shell.preferences.wrap_code = false;
                    shell.repaint_transcript(cx);
                    cx.notify();
                })
            });
            cx.run_until_parked();
            let single_line = bounds(cx, content_id);
            assert!(
                wrapped.size.height > single_line.size.height,
                "height for {tool}/{id}: {wrapped:?} vs {single_line:?}"
            );
            assert!(
                single_line.size.width > bounds(cx, id).size.width,
                "horizontal overflow for {tool}/{id}"
            );
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn scrollback_reuses_measured_tool_groups_and_updates_expanded_heights(
        cx: &mut gpui::TestAppContext,
    ) {
        let (shell, cx) = live_window(cx);
        let mut history = Vec::new();
        for i in 0..20 {
            let tool = if i % 2 == 0 { "read" } else { "edit" };
            let id = format!("call-{i}");
            history.extend([
                json!({"entryId":format!("user-{i}"),"role":"user","content":"检查文件"}),
                json!({"entryId":format!("step-{i}"),"role":"assistant","content":[
                    {"type":"thinking","thinking":"inspect"},
                    {"type":"toolCall","id":id,"name":tool,"arguments":{"path":"demo.rs"}}]}),
                json!({"entryId":format!("result-{i}"),"role":"toolResult","toolCallId":id,
                    "toolName":tool,"isError":false,"details":{"patch":"--- a/demo.rs\n+++ b/demo.rs\n@@ -1 +1 @@\n-old\n+new\n"},"content":[{"type":"text","text":"let x = 1;\n".repeat(8)}]}),
                json!({"entryId":format!("reply-{i}"),"role":"assistant","content":"done"}),
            ]);
        }
        let history = Arc::new(history);
        let frame = streaming_frames();
        let send = |text, cx: &mut App| {
            shell.update(cx, |shell, cx| {
                let mut update = frame(text);
                update.history = history.clone();
                shell.apply_frame(shell.session.unwrap(), update, cx);
            })
        };
        cx.update(|_, cx| send("reply", cx));
        cx.run_until_parked();
        let heights = |t: &State| {
            let state = t.reading.viewport.borrow();
            let measured = state.measured_rows.as_ref().unwrap();
            let keys = t
                .rows
                .iter()
                .map(|row| (row.key().to_owned(), row.has_durable_key()))
                .collect::<Vec<_>>();
            t.reading
                .reusable_row_heights(&t.scroll, &measured.input, &keys)
        };
        let (open, summary_open) = cx.update(|_, cx| {
            let t = &shell.read(cx).transcript;
            let cached = heights(t);
            assert_eq!(cached.len(), 61);
            assert!(cached[1].unwrap() > cached[4].unwrap());
            assert_eq!(cached.last(), Some(&None));
            (cached[1].unwrap(), cached[5].unwrap())
        });
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.transcript.reading.set_open(
                    shell.session,
                    "activity/tool/call-0".into(),
                    false,
                );
                let key = format!("turn-changes/{}", shell.transcript.rows[3].key());
                shell.transcript.reading.set_open(shell.session, key, false);
                shell.repaint_transcript(cx);
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let cached = heights(&shell.read(cx).transcript);
            assert!(cached[1].unwrap() < open);
            assert!((summary_open - cached[5].unwrap() - px(31.0)).abs() <= px(0.5));
            send("reply continued", cx);
        });
        cx.run_until_parked();
        let last_preview = cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let t = &shell.transcript;
                assert!(heights(t)[1].unwrap() < open);
                let height = t
                    .reading
                    .viewport
                    .borrow()
                    .measured_rows
                    .as_ref()
                    .unwrap()
                    .heights[55];
                t.reading.show_start(&t.scroll);
                shell.repaint_transcript(cx);
                height
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let t = &shell.read(cx).transcript;
            assert_eq!(t.scroll.offset().y, px(0.));
            let cached = heights(t);
            assert_eq!(cached[1], None);
            assert_eq!(cached[55], Some(last_preview));
        });
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn history_jumps_and_arrow_keys_keep_the_transcript_virtualized(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = live_window(cx);
        let mut frame = streaming_frames()("streaming");
        let rows = Arc::make_mut(&mut frame.history);
        for row in rows.iter_mut() {
            row["content"] = json!("**History**\n\n- One\n- Two\n- Three");
        }
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.apply_frame(shell.session.unwrap(), frame, cx);
                shell.show_latest_messages();
            })
        });
        cx.run_until_parked();
        let mut offset = px(0.0);
        for index in [8, 50, 8] {
            cx.update(|window, cx| {
                shell.update(cx, |shell, cx| {
                    let t = &shell.transcript;
                    let key = t.rows[index].key().to_owned();
                    t.reading.jump_to_row(&t.scroll, key);
                    t.focus.focus(window);
                    shell.repaint_transcript(cx);
                })
            });
            cx.run_until_parked();
            offset = cx.update(|window, cx| {
                let t = &shell.read(cx).transcript;
                assert!(t.focus.is_focused(window));
                let viewport = t.reading.viewport.borrow();
                let geometry = viewport.geometry.as_ref().unwrap();
                let offset = t.scroll.offset().y;
                assert!((offset + geometry.rows[index].2 - px(8.0)).abs() <= px(0.5));
                let measured = viewport.measured_rows.as_ref().unwrap();
                let keys = geometry
                    .rows
                    .iter()
                    .map(|(key, durable, _)| (key.clone(), *durable))
                    .collect::<Vec<_>>();
                let heights = t
                    .reading
                    .reusable_row_heights(&t.scroll, &measured.input, &keys);
                assert_eq!(heights[index], None);
                assert!(heights.iter().flatten().count() > 24);
                offset
            });
        }
        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(
                (shell.read(cx).transcript.scroll.offset().y - offset - px(24.0)).abs() <= px(0.5)
            )
        });
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn transcript_search_keeps_far_matches_and_scrollback_virtualized(
        cx: &mut gpui::TestAppContext,
    ) {
        let (shell, cx) = live_window(cx);
        let mut frame = streaming_frames()("streaming");
        for i in [6, 54] {
            Arc::make_mut(&mut frame.history)[i]["content"] = json!("needle");
        }
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.apply_frame(shell.session.unwrap(), frame, cx);
                shell.show_latest_messages();
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_transcript_search(window, cx);
                shell.transcript.search.input.buffer.replace(None, "needle");
                shell.refresh_transcript_search(RowChange::None);
            })
        });
        for index in [6, 54, 6] {
            cx.run_until_parked();
            cx.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    let t = &shell.transcript;
                    assert_eq!(t.search.active_row(), Some(index));
                    assert_eq!(t.search.jump_row(), None);
                    let viewport = t.reading.viewport.borrow();
                    let geometry = viewport.geometry.as_ref().unwrap();
                    let expected = px(8.0).max(geometry.rows[index].2 - geometry.max);
                    let y = geometry.rows[index].2 + t.scroll.offset().y;
                    assert!((y - expected).abs() <= px(0.5), "result {index} at {y:?}");
                    let measured = viewport.measured_rows.as_ref().unwrap();
                    assert!(measured.input.stable[index].is_none());
                    assert_eq!(measured.input.first, 0);
                    let keys = geometry
                        .rows
                        .iter()
                        .map(|(key, durable, _)| (key.clone(), *durable))
                        .collect::<Vec<_>>();
                    let heights = t
                        .reading
                        .reusable_row_heights(&t.scroll, &measured.input, &keys);
                    assert!(heights.iter().flatten().count() > 20);
                    drop(viewport);
                    shell.step_transcript_search(false, cx);
                })
            });
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn scrolling_up_during_reflow_does_not_resume_live_follow(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = live_window(cx);
        let frame = streaming_frames();
        let send = |text: &str, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    shell.apply_frame(shell.session.unwrap(), frame(text), cx);
                })
            });
            cx.run_until_parked();
        };
        // Until the closing parenthesis arrives the URL wraps over several lines.
        let mut reply = format!("[链接](https://example.org/{}", "abc/".repeat(170));
        send(&reply, cx);
        let scroll = cx.update(|_, cx| shell.read(cx).transcript.scroll.clone());
        let position = scroll.bounds().center();
        cx.simulate_mouse_move(position, None, Default::default());
        cx.run_until_parked();
        let bottom = scroll.offset().y;
        assert_eq!(bottom, -scroll.max_offset().height);
        cx.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(28.))),
            ..Default::default()
        });
        cx.run_until_parked();
        let reading = scroll.offset().y;
        assert_eq!(reading, bottom + px(28.));
        reply.push_str(")\n\n");
        send(&reply, cx);
        assert!(scroll.max_offset().height < -bottom);
        assert_eq!(scroll.offset().y, reading);
        for _ in 0..10 {
            reply.push_str("- 追加内容\n");
            send(&reply, cx);
            assert_eq!(scroll.offset().y, reading);
        }
        assert!(scroll.max_offset().height > -bottom);
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.show_latest_messages();
                shell.repaint_transcript(cx);
            })
        });
        cx.run_until_parked();
        reply.push_str("- 继续生成\n");
        send(&reply, cx);
        assert_eq!(scroll.offset().y, -scroll.max_offset().height);
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn collapsing_long_reasoning_during_streaming_reclaims_its_height(
        cx: &mut gpui::TestAppContext,
    ) {
        let (shell, cx) = live_window(cx);
        let mut frame = streaming_frames()("Still generating");
        frame.projection.blocks.insert(
            0,
            work_core::MessageBlock::Thinking {
                id: "reasoning".into(),
                text: "A long reasoning paragraph.\n\n".repeat(80),
            },
        );
        let key = cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.preferences.expand_tool_activity = false;
                shell.apply_frame(shell.session.unwrap(), frame, cx);
                let Row::Activity { items, .. } = &shell.transcript.rows[64] else {
                    panic!("expected the reasoning row before the live reply");
                };
                let [
                    work_viewmodel::conversation::transcript_view::ActivityItem::Note {
                        key, ..
                    },
                ] = items.as_slice()
                else {
                    panic!("expected one reasoning section");
                };
                format!("activity/{key}")
            })
        });
        cx.run_until_parked();
        let scroll = cx.update(|_, cx| shell.read(cx).transcript.scroll.clone());
        let collapsed = scroll.max_offset().height;
        let set_open = |open, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    shell
                        .transcript
                        .reading
                        .set_open(shell.session, key.clone(), open);
                    shell.repaint_transcript(cx);
                });
            });
            cx.run_until_parked();
        };
        set_open(true, cx);
        assert!(scroll.max_offset().height > collapsed + px(1000.));
        let position = scroll.bounds().center();
        cx.simulate_mouse_move(position, None, Default::default());
        cx.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(28.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(scroll.offset().y > -scroll.max_offset().height);
        set_open(false, cx);
        assert!((scroll.max_offset().height - collapsed).abs() <= px(0.5));
        assert_eq!(scroll.offset().y, -scroll.max_offset().height);
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn live_history_survives_appends_and_measures_during_tool_execution(
        cx: &mut gpui::TestAppContext,
    ) {
        use work_core::{MessageBlock, RunPhase, ToolStatus};
        let (shell, cx) = live_window(cx);
        let frame = streaming_frames();
        cx.update(|_, cx| shell.update(cx, |shell, cx| {
            let index = shell.session.unwrap();
            let transcript = &mut shell.transcript;
            transcript.search.open = true;
            transcript.search.input.buffer.replace(None, "追加");
            shell.apply_frame(index, frame("开始"), cx);
            let rows = shell.transcript.rows.as_ptr();
            assert_eq!(shell.transcript.search.active_row(), None);
            shell.apply_frame(index, frame("开始追加"), cx);
            assert_eq!(shell.transcript.rows.as_ptr(), rows);
            assert_eq!(shell.transcript.search.active_row(), Some(64));
            let mut changed = frame("开始追加。");
            Arc::make_mut(&mut changed.history)[0]["content"] = json!("追加一条更正");
            shell.apply_frame(index, changed, cx);
            assert!(matches!(&shell.transcript.rows[0], Row::User {text, ..} if text == "追加一条更正"));
            shell.transcript.search.reset();
            let mut tool = frame("开始追加。");
            tool.projection.phase = RunPhase::Tool;
            tool.event = "tool_execution_start".into();
            tool.tool_call_id = Some("call".into());
            tool.projection.blocks.push(MessageBlock::ToolCall {
                id:"call".into(), name:"read".into(), arguments:"{}".into(),
                output:String::new(), status: ToolStatus::Running,
            });
            shell.apply_frame(index, tool, cx);
        }));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let transcript = &shell.read(cx).transcript;
            let state = transcript.reading.viewport.borrow();
            let measured = state.measured_rows.as_ref().unwrap();
            let keys: Vec<_> = transcript
                .rows
                .iter()
                .map(|row| (row.key().to_owned(), row.has_durable_key()))
                .collect();
            let heights =
                transcript
                    .reading
                    .reusable_row_heights(&transcript.scroll, &measured.input, &keys);
            assert!(heights.iter().flatten().count() > 0);
            assert_eq!(heights.last(), Some(&None));
        });
        let original_layout = cx.update(|_, cx| {
            let t = &shell.read(cx).transcript;
            let state = t.reading.viewport.borrow();
            (
                state.geometry.as_ref().unwrap().rows.clone(),
                state.measured_rows.as_ref().unwrap().heights.clone(),
                t.scroll.max_offset().height + t.scroll.bounds().size.height,
                t.scroll.bounds().size.height,
            )
        });
        // Moving away from the live edge keeps both cold ends virtualized.
        for bottom in [false, true] {
            cx.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    let t = &shell.transcript;
                    if bottom {
                        t.reading.show_latest(&t.scroll);
                    } else {
                        t.reading
                            .scroll_to(&t.scroll, -t.scroll.max_offset().height / 2.);
                    }
                    let state = t.reading.viewport.borrow();
                    let measured = state.measured_rows.as_ref().unwrap();
                    let keys: Vec<_> = t
                        .rows
                        .iter()
                        .map(|row| (row.key().to_owned(), row.has_durable_key()))
                        .collect();
                    let heights = t
                        .reading
                        .reusable_row_heights(&t.scroll, &measured.input, &keys);
                    assert!(heights.iter().flatten().count() > 0);
                    if !bottom {
                        assert!(heights[48..].iter().any(Option::is_some));
                    }
                    shell.repaint_transcript(cx);
                })
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let t = &shell.read(cx).transcript;
                assert_eq!(t.reading.later_content(), !bottom);
                let state = t.reading.viewport.borrow();
                let rows = &state.geometry.as_ref().unwrap().rows;
                let heights = &state.measured_rows.as_ref().unwrap().heights;
                assert_eq!(rows.len(), original_layout.0.len());
                assert_eq!(heights.len(), original_layout.1.len());
                // At 2x GPUI snaps freshly laid-out text edges to half pixels.
                for (index, (key, durable, top)) in rows.iter().enumerate() {
                    let expected = &original_layout.0[index];
                    assert_eq!((key, durable), (&expected.0, &expected.1));
                    assert!((*top - expected.2).abs() <= px(0.5), "top at {index}");
                    assert!(
                        (heights[index] - original_layout.1[index]).abs() <= px(0.5),
                        "height at {index}"
                    );
                }
                assert_eq!(
                    t.scroll.max_offset().height + t.scroll.bounds().size.height,
                    original_layout.2
                );
                if bottom {
                    assert_eq!(t.scroll.offset().y, -t.scroll.max_offset().height);
                    assert_eq!(t.scroll.bounds().size.height, original_layout.3);
                }
            });
            if !bottom {
                let button = cx.debug_bounds("transcript-latest").unwrap();
                let timeline = cx.update(|_, cx| shell.read(cx).transcript.scroll.bounds());
                assert!(button.top() >= timeline.bottom());
            }
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn long_history_measures_from_the_end_and_honors_a_jump_mid_load(
        cx: &mut gpui::TestAppContext,
    ) {
        let (shell, cx) = live_window(cx);
        let history = Arc::new((0..192).map(|i| json!({
            "entryId": format!("message-{i}"), "role": if i % 2 == 0 {"user"} else {"assistant"},
            "content": format!("第 {i} 条 **历史** 消息\n\n- 列表\n- `value`")
        })).collect::<Vec<_>>());
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                let index = shell.session.unwrap();
                shell.apply_frame(
                    index,
                    SessionFrame {
                        session_id: "dark".into(),
                        history,
                        message_page: Default::default(),
                        projection: work_core::RunProjection::new("dark"),
                        settlement: None,
                        access: None,
                        dialogs: vec![],
                        pending_resume: false,
                        event: "connection_online".into(),
                        tool_call_id: None,
                        thinking_boundary: None,
                        compaction_active: None,
                        observed_at: std::time::Instant::now(),
                    },
                    cx,
                );
                shell
                    .transcript
                    .reading
                    .show_latest(&shell.transcript.scroll);
            });
            let draw = |window: &mut Window, cx: &mut App| {
                window.refresh();
                window.draw(cx).clear();
                let t = &shell.read(cx).transcript;
                let state = t.reading.viewport.borrow();
                let geometry = state.geometry.as_ref().unwrap();
                let first = state.measured_rows.as_ref().unwrap().input.first;
                assert_eq!(geometry.rows.len(), t.rows.len() - first);
                assert_eq!(geometry.rows[0].0, t.rows[first].key());
                assert_eq!(
                    geometry.rows.last().unwrap().0,
                    t.rows.last().unwrap().key()
                );
                assert_eq!(t.scroll.offset().y, -t.scroll.max_offset().height);
                first
            };
            let mut first = draw(window, cx);
            assert!(first > 0);
            while first != 0 {
                let next = draw(window, cx);
                assert!(next < first);
                first = next;
            }
            let t = &shell.read(cx).transcript;
            let max = t.scroll.max_offset().height;
            t.reading.show_start(&t.scroll);
            window.refresh();
            window.draw(cx).clear();
            let t = &shell.read(cx).transcript;
            assert_eq!(t.scroll.offset().y, px(0.));
            assert!((max - t.scroll.max_offset().height).abs() <= px(0.5));

            shell.update(cx, |shell, _| {
                let t = &mut shell.transcript;
                t.reading = Reading::default();
                t.scroll = ScrollHandle::new();
                t.reading.show_latest(&t.scroll);
            });
            assert!(draw(window, cx) > 0);
            let t = &shell.read(cx).transcript;
            t.reading.jump_to_row(&t.scroll, t.rows[4].key().to_owned());
            window.refresh();
            window.draw(cx).clear();
            let t = &shell.read(cx).transcript;
            let state = t.reading.viewport.borrow();
            assert_eq!(state.geometry.as_ref().unwrap().rows.len(), t.rows.len());
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let t = &shell.read(cx).transcript;
            let state = t.reading.viewport.borrow();
            let top = state.geometry.as_ref().unwrap().rows[4].2 + t.scroll.offset().y;
            assert!((top - px(8.)).abs() <= px(0.5), "jumped to {top:?}");
        });
    }

    #[test]
    fn offscreen_rows_reuse_only_the_same_measurement_input() {
        let history = Arc::new(vec![Value::Null]);
        let view = MessageMarkdown::new(work_viewmodel::conversation::markdown::present("stable"));
        let style = |width| RowStyle {
            width,
            font_size: 14.0,
            code_size: 13.0,
            activity_size: 12.0,
            line_height: 21.0,
            classic: false,
            compact: false,
            code_numbers: true,
            wrap_code: true,
            avatars: [false, false],
            fork_messages: true,
            edit_messages: false,
        };
        let view_for_user = Rc::downgrade(&view);
        let input = |history, width, view| {
            RowMeasurement::new(
                history,
                style(width),
                vec![
                    Some(StableRow::User(view_for_user.clone())),
                    Some(StableRow::Assistant {
                        view,
                        progress: false,
                        actions: true,
                    }),
                    Some(StableRow::User(view_for_user.clone())),
                ],
            )
        };
        let measured = MeasuredRows {
            input: Rc::new(input(&history, 400.0, Rc::downgrade(&view))),
            heights: vec![px(75.0), px(100.0), px(100.0)],
        };
        let geometry = Geometry {
            rows: vec![
                ("user/old".into(), true, px(10.0)),
                ("text/old".into(), true, px(150.0)),
                ("user/visible".into(), true, px(270.0)),
            ],
            max: px(500.0),
        };
        let keys: Vec<_> = geometry
            .rows
            .iter()
            .map(|(key, durable, _)| (key.clone(), *durable))
            .collect();
        let fresh = input(&history, 400.0, Rc::downgrade(&view));
        assert_eq!(
            measured.reusable_heights(
                &geometry,
                &fresh,
                &keys,
                [px(250.0)..px(550.0), px(0.)..px(0.)]
            ),
            [Some(px(75.0)), Some(px(100.0)), None]
        );

        let mut with_summary = input(&history, 400.0, Rc::downgrade(&view));
        with_summary.summaries.insert(
            1,
            SummaryLayout {
                visible_files: 2,
                reply_actions: true,
            },
        );
        let with_summary = MeasuredRows {
            input: Rc::new(with_summary),
            heights: vec![px(75.0), px(200.0), px(100.0)],
        };
        let visible = [px(360.0)..px(550.0), px(0.)..px(0.)];
        assert_eq!(
            with_summary.reusable_heights(&geometry, &with_summary.input, &keys, visible.clone())
                [1],
            Some(px(200.0))
        );
        let mut changed_summary = input(&history, 400.0, Rc::downgrade(&view));
        for layout in [
            SummaryLayout {
                visible_files: 0,
                reply_actions: true,
            },
            SummaryLayout {
                visible_files: 2,
                reply_actions: false,
            },
        ] {
            changed_summary.summaries.insert(1, layout);
            assert_eq!(
                with_summary.reusable_heights(&geometry, &changed_summary, &keys, visible.clone())
                    [1],
                None
            );
        }

        let changed_keys = vec![keys[1].clone(), keys[0].clone(), keys[2].clone()];
        assert_eq!(
            measured.reusable_heights(
                &geometry,
                &fresh,
                &changed_keys,
                [px(250.0)..px(550.0), px(0.)..px(0.)]
            ),
            [None, None, None]
        );

        let changed_view =
            MessageMarkdown::new(work_viewmodel::conversation::markdown::present("changed"));
        let fresh = input(&history, 400.0, Rc::downgrade(&changed_view));
        assert_eq!(
            measured.reusable_heights(
                &geometry,
                &fresh,
                &keys,
                [px(250.0)..px(550.0), px(0.)..px(0.)]
            ),
            [Some(px(75.0)), None, None]
        );

        let resized = input(&history, 500.0, Rc::downgrade(&view));
        assert!(
            measured
                .reusable_heights(
                    &geometry,
                    &resized,
                    &keys,
                    [px(250.0)..px(550.0), px(0.)..px(0.)]
                )
                .is_empty()
        );
        let replaced = Arc::new(history.as_ref().clone());
        let fresh = input(&replaced, 400.0, Rc::downgrade(&view));
        assert!(
            measured
                .reusable_heights(
                    &geometry,
                    &fresh,
                    &keys,
                    [px(250.0)..px(550.0), px(0.)..px(0.)]
                )
                .is_empty()
        );
        let mut earlier = input(&replaced, 400.0, Rc::downgrade(&view));
        earlier.stable.insert(0, None);
        let mut prefixed = keys.clone();
        prefixed.insert(0, ("user/earlier".into(), true));
        let reuse = |input: &RowMeasurement, keys: &[(String, bool)]| {
            measured.reusable_heights(
                &geometry,
                input,
                keys,
                [px(250.0)..px(550.0), px(0.)..px(0.)],
            )
        };
        assert_eq!(
            reuse(&earlier, &prefixed),
            [None, Some(px(75.0)), Some(px(100.0)), None]
        );
        earlier.stable[1] = Some(StableRow::User(Rc::downgrade(&changed_view)));
        assert_eq!(
            reuse(&earlier, &prefixed),
            [None, None, Some(px(100.0)), None]
        );
        prefixed.swap(1, 3);
        assert!(reuse(&earlier, &prefixed).is_empty());
    }

    #[test]
    fn timeline_follows_user_turns_through_assistant_and_tool_rows() {
        let geometry = Geometry {
            rows: vec![
                ("user/first".into(), true, px(20.0)),
                ("assistant/answer".into(), true, px(130.0)),
                ("tool/example".into(), true, px(290.0)),
                ("user/second".into(), true, px(600.0)),
            ],
            max: px(800.0),
        };
        assert_eq!(
            geometry.user_at(px(0.0), px(80.0)).as_deref(),
            Some("user/first")
        );
        assert_eq!(
            geometry.user_at(px(-320.0), px(400.0)).as_deref(),
            Some("user/first")
        );
        assert_eq!(
            geometry.user_at(px(-550.0), px(400.0)).as_deref(),
            Some("user/second")
        );
    }

    #[test]
    fn anchors_survive_new_rows_and_fall_back_to_clamped_pixels() {
        let initial = Geometry {
            rows: vec![
                ("first".into(), true, px(28.0)),
                ("anchor".into(), true, px(100.0)),
            ],
            max: px(400.0),
        };
        let anchor = initial.position(px(-120.0));
        let updated = Geometry {
            rows: vec![("anchor".into(), true, px(170.0))],
            max: px(500.0),
        };
        assert_eq!(updated.offset(anchor.clone()), px(-190.0));
        assert_eq!(
            Geometry {
                rows: vec![],
                max: px(80.0)
            }
            .offset(anchor),
            px(-80.0)
        );
        assert_eq!(updated.offset(initial.position(px(-400.0))), px(-500.0));
        assert_eq!(initial.position(px(40.0)), initial.position(px(0.0)));
    }

    #[test]
    fn show_latest_replaces_a_history_jump_and_follows_the_next_layout_only() {
        let scroll = ScrollHandle::new();
        let reading = Reading::default();
        reading.jump_to_row(&scroll, "user/older".into());
        reading.show_latest(&scroll);
        let updated = Geometry {
            rows: vec![("user/older".into(), true, px(28.0))],
            max: px(640.0),
        };
        assert_eq!(
            updated.offset(reading.position(&scroll).unwrap()),
            px(-640.0)
        );
        assert!(reading.viewport.borrow().jumped_user.is_none());
        reading.scroll_to(&scroll, px(0.0));
        assert!(reading.viewport.borrow().restore.is_none());
    }

    #[test]
    fn scrolling_even_a_little_above_bottom_keeps_the_reading_anchor() {
        let before = Geometry {
            rows: vec![("reply".into(), true, px(28.0))],
            max: px(400.0),
        };
        let after = Geometry {
            rows: vec![("reply".into(), true, px(28.0))],
            max: px(450.0),
        };
        assert!(before.has_later_content(px(-390.0)));
        assert_eq!(after.offset(before.position(px(-390.0))), px(-390.0));
        assert!(before.has_later_content(px(-399.5)));
        assert_eq!(after.offset(before.position(px(-399.5))), px(-399.5));
        assert!(!before.has_later_content(px(-400.0)));
        assert_eq!(after.offset(before.position(px(-400.0))), px(-450.0));
        assert!(!Geometry::default().has_later_content(px(0.0)));
    }

    #[test]
    fn local_row_keys_are_saved_as_pixel_offsets() {
        let geometry = Geometry {
            rows: vec![("row/1".into(), false, px(28.0))],
            max: px(400.0),
        };
        let position = geometry.position(px(-40.0));
        assert_eq!(
            Position::from_value(&position.value()),
            Some(Position::Offset(px(-40.0)))
        );
    }

    #[test]
    fn restores_an_anchor_and_explicit_tool_choices_under_a_new_window_index() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("reading.json");
        let scroll = ScrollHandle::new();
        let mut original = Reading::default();
        original.load(0, path.clone());
        original.switch(None, Some(0), &scroll, true);
        let anchor = Position::Anchor {
            key: "text/reply-1".into(),
            durable: true,
            within_row: px(-12.0),
            offset: px(-240.0),
        };
        original.viewport.borrow_mut().restore = Some(anchor.clone());
        original.set_open(Some(0), "tool/read".into(), true);
        original.set_open(Some(0), "activity/tasks".into(), false);
        let (writer, record) = original.checkpoint(Some(0), &scroll).unwrap();
        assert!(writer.write_now(record));

        let mut reopened = Reading::default();
        reopened.load(1, path);
        reopened.switch(None, Some(1), &scroll, true);
        assert_eq!(reopened.position(&scroll), Some(anchor));
        assert!(reopened.is_open(Some(1), "tool/read", false));
        assert!(!reopened.is_open(Some(1), "activity/tasks", true));
        assert!(!reopened.is_open(Some(0), "tool/read", false));
    }

    #[test]
    fn expansion_is_scoped_and_explicit_choices_override_defaults() {
        let mut reading = Reading::default();
        reading.set_open(Some(0), "tool/read".into(), true);
        reading.set_open(Some(1), "activity/read".into(), false);
        let closed = reading.activity_measurement(false);
        assert!(!closed.matches(&reading.activity_measurement(true)));
        reading.set_open(Some(1), "activity/read".into(), true);
        assert!(!closed.matches(&reading.activity_measurement(false)));
        reading.set_open(Some(1), "activity/read".into(), false);
        assert!(reading.is_open(Some(0), "tool/read", false));
        assert!(!reading.is_open(Some(1), "tool/read", false));
        assert!(!reading.is_open(Some(1), "activity/read", true));
        assert!(reading.is_open(Some(0), "activity/read", true));
    }
}
