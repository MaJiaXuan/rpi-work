//! User-message navigation and bounded, read-only history for the current conversation.

use std::{
    collections::HashSet,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FocusHandle, FontWeight, Pixels, Point,
    ScrollHandle, Task, Window, anchored, deferred, div, point, prelude::*, px,
};
use serde_json::Value;
use work_client::{
    ClientError, LocalError, MessageSummaryPage, MessageSummaryQuery, MessageWindowQuery,
};
use work_viewmodel::conversation::skill_prompt;
use work_viewmodel::transcript::TranscriptOrder;

use super::{Row, Shell, present_rows, settings::Locale, transcript::Reading};
use crate::data::{AbortRead, HistoryPage, HistoryQuery};

pub(super) struct History {
    pub(super) open: bool,
    toggle: FocusHandle,
    scope: FocusHandle,
    context_scope: FocusHandle,
    active_tick: Option<String>,
    list_scroll: ScrollHandle,
    row_focus: Vec<FocusHandle>,
    hovered: Option<Hover>,
    motion: Option<RailMotion>,
    list: Option<ListPage>,
    ticks: Option<TickCache>,
    list_error: Option<(HistoryQuery, String)>,
    list_read: Option<(Task<()>, AbortRead)>,
    pub(super) context: Option<Rc<ContextPage>>,
    context_error: Option<(HistoryQuery, String)>,
    context_read: Option<(Task<()>, AbortRead)>,
    pub(super) live_highlight: Option<String>,
}

impl History {
    pub(super) fn new(cx: &Context<Shell>) -> Self {
        Self {
            open: false,
            toggle: cx.focus_handle().tab_stop(true),
            scope: cx.focus_handle(),
            context_scope: cx.focus_handle(),
            active_tick: None,
            list_scroll: ScrollHandle::new(),
            row_focus: Vec::new(),
            hovered: None,
            motion: None,
            list: None,
            ticks: None,
            list_error: None,
            list_read: None,
            context: None,
            context_error: None,
            context_read: None,
            live_highlight: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.reset_list();
        self.clear_context();
        self.live_highlight = None;
    }

    fn reset_list(&mut self) {
        self.list_read = None;
        self.list_error = None;
        self.list = None;
        self.ticks = None;
        self.list_scroll = ScrollHandle::new();
        self.active_tick = None;
        self.hovered = None;
        self.motion = None;
    }

    fn tick_at(&self, position: Point<Pixels>) -> Option<usize> {
        if !self.list_scroll.bounds().contains(&position) {
            return None;
        }
        let top = self.list_scroll.bounds_for_item(0)?.top() + self.list_scroll.offset().y;
        let index = (f32::from(position.y - top) / TICK_HEIGHT).floor();
        (index >= 0.0 && (index as usize) < self.row_focus.len()).then_some(index as usize)
    }

    fn animate_ticks(&mut self, target: Option<usize>, window: &Window) -> (f32, f32) {
        let now = Instant::now();
        if self.motion.as_ref().and_then(|motion| motion.target) != target {
            let from = self.motion.as_ref().map_or_else(
                || (target.unwrap_or_default() as f32, 0.0),
                |motion| motion.value(now),
            );
            self.motion = Some(RailMotion {
                from,
                target,
                start: now,
            });
        }
        self.motion.as_ref().map_or((0.0, 0.0), |motion| {
            if now.duration_since(motion.start) < RAIL_ANIMATION {
                window.request_animation_frame();
            }
            motion.value(now)
        })
    }

    pub(super) fn clear_context(&mut self) {
        self.context_read = None;
        self.context_error = None;
        self.context = None;
    }

    pub(super) fn browsing(&self) -> bool {
        self.context.is_some() || self.context_read.is_some() || self.context_error.is_some()
    }
}

enum ListPage {
    Native(MessageSummaryPage),
    Legacy(Vec<Rc<ContextPage>>),
}

const TICK_HEIGHT: f32 = 15.0;
const RAIL_ANIMATION: Duration = Duration::from_millis(140);
pub(super) const HISTORY_RAIL_WIDTH: f32 = 32.0;

#[derive(Clone, Copy, PartialEq)]
enum Hover {
    Tick(usize),
    // Keep the preview at the same rail position while its contents scroll.
    Preview(Pixels),
}

struct RailMotion {
    from: (f32, f32),
    target: Option<usize>,
    start: Instant,
}

impl RailMotion {
    fn value(&self, now: Instant) -> (f32, f32) {
        let elapsed = now.duration_since(self.start).as_secs_f32();
        let progress = (elapsed / RAIL_ANIMATION.as_secs_f32()).min(1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        let (center, strength) = self.from;
        let next = self.target.map_or(center, |index| index as f32);
        let next_strength = if self.target.is_some() { 1.0 } else { 0.0 };
        (
            center + (next - center) * eased,
            strength + (next_strength - strength) * eased,
        )
    }
}

struct TickCache {
    revision: u64,
    locale: Locale,
    live: bool,
    values: Rc<[Tick]>,
}

struct Tick {
    id: String,
    preview: String,
    target: Target,
}

enum Target {
    Live(String),
    Native(String, Option<String>),
    Legacy(Rc<ContextPage>, String),
}

impl Tick {
    fn active(&self, context: Option<&ContextPage>, current: &str) -> bool {
        match &self.target {
            Target::Live(key) => key == current,
            Target::Native(id, _) => current.strip_prefix("user/") == Some(id),
            Target::Legacy(page, key) => {
                context.is_some_and(|context| Rc::ptr_eq(&page.rows, &context.rows))
                    && key == current
            }
        }
    }
}

pub(super) struct ContextPage {
    pub(super) messages: Arc<Vec<Value>>,
    pub(super) rows: Rc<Vec<Row>>,
    pub(super) reading: Reading,
    pub(super) scroll: ScrollHandle,
    pub(super) highlight: Option<String>,
    before: Option<HistoryQuery>,
    after: Option<HistoryQuery>,
    ends_at_latest_message: bool,
}

impl ContextPage {
    pub(super) fn ends_at_latest_message(&self) -> bool {
        self.ends_at_latest_message
    }

    fn new(
        messages: Vec<Value>,
        highlight: Option<String>,
        before: Option<HistoryQuery>,
        after: Option<HistoryQuery>,
        ends_at_latest_message: bool,
        start_at_top: bool,
    ) -> Self {
        let rows = present_rows(
            &mut TranscriptOrder::default(),
            "historical",
            &messages,
            &[],
            None,
            Default::default(),
            &[],
        );
        let highlight = highlight.map(|key| {
            // An older host can index an extension turn as a user entry.
            if let Some(id) = key.strip_prefix("user/")
                && let Some(row) = rows.iter().find(|row| {
                    matches!(row, Row::Notice { entry_id: Some(entry), .. }
                        | Row::TurnBoundary { entry_id: Some(entry), .. } if entry == id)
                })
            {
                return row.key().to_owned();
            }
            key
        });
        let scroll = ScrollHandle::new();
        let reading = if start_at_top {
            Reading::start_at_top()
        } else {
            Reading::default()
        };
        if let Some(key) = &highlight {
            reading.jump_to_row(&scroll, key.clone());
        }
        Self {
            messages: Arc::new(messages),
            rows: Rc::new(rows),
            reading,
            scroll,
            highlight,
            before,
            after,
            ends_at_latest_message,
        }
    }

    fn select_legacy(page: &Self, key: String) -> Self {
        let scroll = ScrollHandle::new();
        let reading = Reading::default();
        reading.jump_to_row(&scroll, key.clone());
        Self {
            messages: Arc::clone(&page.messages),
            rows: Rc::clone(&page.rows),
            reading,
            scroll,
            highlight: Some(key),
            before: page.before.clone(),
            after: None,
            ends_at_latest_message: false,
        }
    }
}

fn summary(text: &str, limit: usize) -> Option<String> {
    let mut words = text.split_whitespace();
    let mut chars = words
        .next()?
        .chars()
        .chain(words.flat_map(|word| [' '].into_iter().chain(word.chars())));
    let mut text: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    Some(text)
}

fn preview(text: &str, attachment: bool, locale: Locale) -> String {
    summary(text, 110).unwrap_or_else(|| {
        if attachment {
            locale.text("附件消息", "Attachment")
        } else {
            locale.text("用户消息", "User message")
        }
        .into()
    })
}

fn reply_summary(rows: &[Row], key: &str) -> Option<String> {
    let index = rows.iter().position(|row| row.key() == key)?;
    rows[index + 1..]
        .iter()
        .take_while(|row| !row.starts_turn())
        .find_map(|row| match row {
            Row::Assistant { view, .. } => summary(&view.copy_text, 180),
            _ => None,
        })
}

fn unsupported(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Unsupported { .. } | ClientError::Local(LocalError::Unsupported(_))
    )
}

impl Shell {
    fn older_user_messages(&self) -> Option<HistoryQuery> {
        match &self.transcript.user_history.list {
            Some(ListPage::Native(page)) => page.next_before_id.clone().map(|before_id| {
                HistoryQuery::Summaries(MessageSummaryQuery {
                    before_id: Some(before_id),
                    leaf_id: page.leaf_id.clone(),
                    ..Default::default()
                })
            }),
            Some(ListPage::Legacy(pages)) => pages.first()?.before.clone(),
            None => {
                let frame = self.runtime.frame.as_ref()?;
                let access = frame.access.as_ref()?;
                if !frame.message_page.has_more {
                    return None;
                }
                if access.supports_command("get_message_summaries")
                    && access.supports_command("get_message_window")
                {
                    let before_id = frame
                        .history
                        .iter()
                        .filter(|message| message["role"] == "user")
                        .find_map(work_client::canonical_entry_id)
                        .map(str::to_owned);
                    Some(HistoryQuery::Summaries(MessageSummaryQuery {
                        before_id,
                        ..Default::default()
                    }))
                } else {
                    frame
                        .message_page
                        .first_id
                        .clone()
                        .map(HistoryQuery::Earlier)
                }
            }
        }
    }

    pub(super) fn user_history_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        self.navigation_tooltip(
            self.navigation_control(
                self.icon_button("header-user-history", "message-history", 28.0),
                true,
            )
            .track_focus(&self.transcript.user_history.toggle)
            .when(self.transcript.user_history.open, |button| {
                button.bg(self.palette.subtle)
            })
            .on_click(cx.listener(|shell, _, window, cx| {
                if shell.transcript.user_history.open {
                    shell.close_user_history(window, cx);
                } else {
                    shell.transcript.user_history.open = true;
                    shell.transcript.user_history.active_tick = None;
                    cx.notify();
                }
            })),
            if self.transcript.user_history.open {
                self.tr("隐藏历史用户消息", "Hide User Message Timeline")
            } else {
                self.tr("显示历史用户消息", "Show User Message Timeline")
            },
        )
    }

    pub(super) fn dismiss_focused_history(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.navigation_keyboard_enabled() || self.layout.overlay.is_some() {
            return false;
        }
        let history = &self.transcript.user_history;
        if history.browsing()
            && (self.transcript.focus.contains_focused(window, cx)
                || history.context_scope.contains_focused(window, cx))
        {
            self.return_to_live_messages(window, cx);
            return true;
        }
        history.open
            && (history.scope.contains_focused(window, cx) || history.toggle.is_focused(window))
            && self.close_user_history(window, cx)
    }

    pub(super) fn show_latest_messages(&mut self) {
        self.plugin_ui.close_message_menu();
        self.transcript.user_history.clear_context();
        self.transcript.user_history.live_highlight = None;
        self.transcript.reading.show_latest(&self.transcript.scroll);
    }

    fn return_to_live_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_latest_messages();
        if self.transcript.rows.is_empty() {
            self.focus_composer(window);
        } else {
            self.transcript.focus.focus(window);
        }
        cx.notify();
    }

    fn close_user_history(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.transcript.user_history.open = false;
        self.transcript.user_history.list_read = None;
        self.transcript.user_history.hovered = None;
        self.transcript.user_history.motion = None;
        if self
            .transcript
            .user_history
            .scope
            .contains_focused(window, cx)
        {
            self.transcript.user_history.toggle.focus(window);
        }
        cx.notify();
        true
    }

    fn jump_to_live_user(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_ui.close_message_menu();
        self.transcript.user_history.clear_context();
        self.transcript.user_history.live_highlight = Some(key.clone());
        self.transcript
            .reading
            .jump_to_row(&self.transcript.scroll, key);
        self.transcript.focus.focus(window);
        cx.notify();
    }

    fn open_native_user(
        &mut self,
        entry_id: String,
        leaf_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let physical_id = self
            .transcript
            .history
            .iter()
            .find(|message| work_client::canonical_entry_id(message) == Some(entry_id.as_str()))
            .and_then(work_viewmodel::transcript::message_id)
            .unwrap_or(&entry_id);
        let key = format!("user/{physical_id}");
        if self.session == self.transcript.session
            && self.transcript.rows.iter().any(|row| row.key() == key)
        {
            self.jump_to_live_user(key, window, cx);
            return;
        }
        self.transcript.user_history.clear_context();
        self.read_user_history(
            HistoryQuery::Window(MessageWindowQuery {
                anchor_id: Some(entry_id),
                leaf_id,
                ..Default::default()
            }),
            true,
            cx,
        );
        self.transcript.focus.focus(window);
    }

    fn load_older_user_ticks(&mut self, cx: &mut Context<Self>) {
        if self.transcript.user_history.open
            && self.transcript.user_history.list_read.is_none()
            && self.transcript.user_history.list_error.is_none()
            && let Some(query) = self.older_user_messages()
        {
            self.read_user_history(query, false, cx);
        }
    }

    fn read_user_history(&mut self, query: HistoryQuery, context: bool, cx: &mut Context<Self>) {
        let Some((node, frame)) = self.node.as_ref().zip(self.runtime.frame.as_ref()) else {
            return;
        };
        if self.session != self.transcript.session {
            return;
        }
        let session = self.session;
        let revision = self.navigation_revision;
        let read = node.read_message_history(frame.session_id.clone(), query.clone());
        let abort = AbortRead(read.abort_handle());
        let interrupted = self.tr("历史消息读取中断", "Message history request interrupted");
        let task = cx.spawn(async move |this, cx| {
            let result = read
                .await
                .unwrap_or_else(|_| Err(ClientError::Protocol(interrupted.into())));
            let _ = this.update(cx, |shell, cx| {
                if shell.session == session && shell.navigation_revision == revision {
                    shell.finish_history_read(query, context, result, cx);
                }
            });
        });
        if context {
            self.plugin_ui.close_message_menu();
            self.transcript.user_history.context_error = None;
            self.transcript.user_history.context_read = Some((task, abort));
        } else {
            self.transcript.user_history.list_error = None;
            self.transcript.user_history.list_read = Some((task, abort));
        }
        cx.notify();
    }

    fn finish_history_read(
        &mut self,
        query: HistoryQuery,
        context: bool,
        result: Result<HistoryPage, ClientError>,
        cx: &mut Context<Self>,
    ) {
        if context {
            self.transcript.user_history.context_read = None;
        } else {
            self.transcript.user_history.list_read = None;
        }
        match result {
            Ok(HistoryPage::Summaries(mut page)) => {
                if let Some(ListPage::Native(previous)) = self.transcript.user_history.list.take() {
                    let seen: HashSet<_> = page
                        .messages
                        .iter()
                        .map(|message| &message.entry_id)
                        .collect();
                    let tail = previous
                        .messages
                        .into_iter()
                        .filter(|message| !seen.contains(&message.entry_id))
                        .collect::<Vec<_>>();
                    page.messages.extend(tail);
                }
                self.transcript.user_history.list = Some(ListPage::Native(page));
                self.transcript.user_history.ticks = None;
                self.transcript
                    .user_history
                    .list_scroll
                    .set_offset(gpui::point(px(0.0), px(0.0)));
            }
            Ok(HistoryPage::Earlier(page)) => {
                let before = page
                    .first_id
                    .filter(|_| page.has_more)
                    .map(HistoryQuery::Earlier);
                let page = Rc::new(ContextPage::new(
                    page.messages,
                    None,
                    before,
                    None,
                    false,
                    false,
                ));
                if context {
                    self.transcript.user_history.context = Some(page);
                } else {
                    match &mut self.transcript.user_history.list {
                        Some(ListPage::Legacy(pages)) => pages.insert(0, page),
                        list => *list = Some(ListPage::Legacy(vec![page])),
                    }
                    self.transcript.user_history.ticks = None;
                    self.transcript
                        .user_history
                        .list_scroll
                        .set_offset(gpui::point(px(0.0), px(0.0)));
                }
            }
            Ok(HistoryPage::Window(page)) => {
                let HistoryQuery::Window(query) = query else {
                    return;
                };
                let before = page.next_before_id.map(|before_id| {
                    HistoryQuery::Window(MessageWindowQuery {
                        before_id: Some(before_id),
                        leaf_id: page.leaf_id.clone(),
                        ..Default::default()
                    })
                });
                let after = page.next_after_id.map(|after_id| {
                    HistoryQuery::Window(MessageWindowQuery {
                        after_id: Some(after_id),
                        leaf_id: page.leaf_id,
                        ..Default::default()
                    })
                });
                let highlight = query.anchor_id.map(|id| {
                    let physical_id = page
                        .messages
                        .iter()
                        .find(|message| {
                            work_client::canonical_entry_id(message) == Some(id.as_str())
                        })
                        .and_then(work_viewmodel::transcript::message_id)
                        .unwrap_or(&id);
                    format!("user/{physical_id}")
                });
                let ends_at_latest_message = after.is_none();
                self.transcript.user_history.context = Some(Rc::new(ContextPage::new(
                    page.messages,
                    highlight,
                    before,
                    after,
                    ends_at_latest_message,
                    query.after_id.is_some(),
                )));
            }
            Err(error) => {
                if !context
                    && matches!(query, HistoryQuery::Summaries(_))
                    && unsupported(&error)
                    && self.transcript.user_history.list.is_none()
                    && let Some(before_id) = self
                        .runtime
                        .frame
                        .as_ref()
                        .and_then(|frame| frame.message_page.first_id.clone())
                {
                    self.read_user_history(HistoryQuery::Earlier(before_id), false, cx);
                    return;
                }
                let message = if unsupported(&error) {
                    self.tr(
                        "当前节点无法读取更早的消息。",
                        "This node cannot load earlier messages.",
                    )
                    .to_owned()
                } else {
                    format!(
                        "{}{error}",
                        self.tr("读取历史消息失败：", "Could not load message history: ")
                    )
                };
                let failure = Some((query, message));
                if context {
                    self.transcript.user_history.context_error = failure;
                } else {
                    self.transcript.user_history.list_error = failure;
                }
            }
        }
        cx.notify();
    }

    fn history_ticks(&mut self) -> Rc<[Tick]> {
        let revision = self.transcript.rows_revision;
        let locale = self.preferences.locale;
        let live = self.session == self.transcript.session;
        if let Some(cache) = &self.transcript.user_history.ticks
            && cache.revision == revision
            && cache.locale == locale
            && cache.live == live
        {
            return Rc::clone(&cache.values);
        }
        let values: Rc<[Tick]> = self.build_history_ticks().into();
        self.transcript.user_history.ticks = Some(TickCache {
            revision,
            locale,
            live,
            values: Rc::clone(&values),
        });
        values
    }

    fn build_history_ticks(&self) -> Vec<Tick> {
        let locale = self.preferences.locale;
        let mut ticks = Vec::new();
        let mut loaded = HashSet::new();
        let live = self.session == self.transcript.session;
        if live {
            loaded.extend(
                self.transcript
                    .history
                    .iter()
                    .filter_map(work_client::canonical_entry_id),
            );
        }
        match &self.transcript.user_history.list {
            Some(ListPage::Native(page)) => {
                ticks.extend(
                    page.messages
                        .iter()
                        .filter(|message| !loaded.contains(message.entry_id.as_str()))
                        .map(|message| Tick {
                            id: format!("native/{}", message.entry_id),
                            preview: preview(
                                &skill_prompt::preview(&message.preview),
                                message.has_images,
                                locale,
                            ),
                            target: Target::Native(message.entry_id.clone(), page.leaf_id.clone()),
                        }),
                );
            }
            Some(ListPage::Legacy(pages)) => {
                for (index, page) in pages.iter().rev().enumerate().rev() {
                    ticks.extend(page.rows.iter().filter_map(|row| {
                        let Row::User {
                            key,
                            text,
                            attachments,
                            ..
                        } = row
                        else {
                            return None;
                        };
                        Some(Tick {
                            id: format!("legacy/{index}/{key}"),
                            preview: preview(text, !attachments.is_empty(), locale),
                            target: Target::Legacy(Rc::clone(page), key.clone()),
                        })
                    }));
                }
            }
            None => {}
        }
        if live {
            ticks.extend(self.transcript.rows.iter().filter_map(|row| {
                let Row::User {
                    key,
                    text,
                    attachments,
                    ..
                } = row
                else {
                    return None;
                };
                Some(Tick {
                    id: key.clone(),
                    preview: preview(text, !attachments.is_empty(), locale),
                    target: Target::Live(key.clone()),
                })
            }));
        }
        ticks
    }

    pub(super) fn user_history_rail(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(Div, Option<AnyElement>)> {
        if !self.transcript.user_history.open
            || self.session.is_none()
            || self.session != self.transcript.session
        {
            return None;
        }
        let ticks = self.history_ticks();
        let has_earlier = self.older_user_messages().is_some();
        let interactive = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let history = &mut self.transcript.user_history;
        let busy = history.list_read.is_some();
        let failure = history.list_error.clone();
        if ticks.is_empty() && !has_earlier && failure.is_none() && !busy {
            return None;
        }
        let context = history.context.as_deref();
        let current = context
            .map_or(&self.transcript.reading, |page| &page.reading)
            .active_user();
        let active = current
            .as_deref()
            .and_then(|key| ticks.iter().position(|tick| tick.active(context, key)));
        let active_tick = active.map(|index| ticks[index].id.clone());
        if active_tick != history.active_tick {
            history.active_tick = active_tick;
            if let Some(index) = active {
                history.list_scroll.scroll_to_item(index);
            }
        }
        history
            .row_focus
            .resize_with(ticks.len(), || cx.focus_handle());
        let target = active.or_else(|| (!ticks.is_empty()).then_some(0));
        let selected = if !interactive {
            history.hovered = None;
            None
        } else if let Some(hovered) = history.hovered {
            let position = match hovered {
                Hover::Tick(_) => window.mouse_position(),
                Hover::Preview(y) => point(history.list_scroll.bounds().center().x, y),
            };
            history.tick_at(position)
        } else if self.transcript.reading_keyboard_focus {
            let focused = history
                .row_focus
                .iter()
                .position(|focus| focus.is_focused(window));
            if let Some(index) = focused
                && history.motion.as_ref().and_then(|motion| motion.target) != focused
            {
                history.list_scroll.scroll_to_item(index);
            }
            focused
        } else {
            None
        };
        let (center, strength) = history.animate_ticks(selected, window);
        let preview =
            selected.and_then(|index| self.history_tick_preview(index, &ticks[index], window, cx));
        let palette = self.palette;
        let actions = div()
            .flex()
            .flex_col()
            .min_h_0()
            .when(has_earlier && !busy && failure.is_none(), |rail| {
                rail.child(
                    self.navigation_tooltip(
                        self.navigation_control(
                            self.icon_button("history-load-earlier", "chevron-up", 24.0),
                            interactive,
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.transcript.user_history.toggle.focus(window);
                            shell.load_older_user_ticks(cx);
                        })),
                        self.tr("加载更早的用户消息", "Load earlier user messages"),
                    ),
                )
            })
            .when(busy, |rail| {
                rail.child(self.text("…", 12.0, palette.muted).h(px(24.0)))
            })
            .when_some(failure.filter(|_| !busy), |rail, (query, error)| {
                let label = format!("{} · {error}", self.tr("重试", "Retry"));
                rail.child(
                    self.navigation_tooltip(
                        self.navigation_control(
                            self.button("history-retry-list", "!"),
                            interactive,
                        )
                        .w(px(24.0))
                        .h(px(24.0))
                        .px_0()
                        .border_color(palette.line)
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                if shell.transcript.user_history.list_read.is_none() {
                                    shell.transcript.user_history.toggle.focus(window);
                                    shell.read_user_history(query.clone(), false, cx);
                                }
                            },
                        )),
                        label,
                    ),
                )
            });
        let mut rail = div()
            .id("user-history-ticks")
            .overflow_y_scroll()
            .track_scroll(&self.transcript.user_history.list_scroll)
            .max_h(px(TICK_HEIGHT * 10.0))
            .min_h(px(if has_earlier { TICK_HEIGHT } else { 0.0 }))
            .w(px(HISTORY_RAIL_WIDTH))
            .on_hover(cx.listener(|shell, hovered, _, cx| {
                let history = &mut shell.transcript.user_history;
                if !hovered && matches!(history.hovered, Some(Hover::Tick(_))) {
                    history.hovered = None;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|shell, event: &gpui::MouseMoveEvent, _, cx| {
                let history = &mut shell.transcript.user_history;
                let hovered = if event.dragging() {
                    None
                } else {
                    history.tick_at(event.position).map(Hover::Tick)
                };
                if history.hovered != hovered {
                    history.hovered = hovered;
                    cx.notify();
                }
            }))
            .children((0..ticks.len()).map(|index| {
                let proximity = (1.0 - (index as f32 - center).abs() / 3.0).max(0.0);
                let emphasis = strength * proximity.powi(2);
                let active = active == Some(index);
                let base_width = if active { 13.0 } else { 6.0 };
                let color = if active {
                    palette.text
                } else {
                    palette.muted.blend(palette.text.opacity(emphasis))
                };
                let mark = div()
                    .rounded(px(1.0))
                    .w(px(base_width + (24.0 - base_width) * emphasis))
                    .h(px(2.0))
                    .bg(color);
                self.history_tick(index, &ticks, mark, target == Some(index), cx)
            }));
        rail.style().restrict_scroll_to_axis = Some(true);
        Some((
            div()
                .flex()
                .flex_none()
                .w(px(HISTORY_RAIL_WIDTH))
                .when(interactive, |column| {
                    column.on_scroll_wheel(cx.listener(Self::scroll_history_ticks))
                })
                .min_h_0()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("user-history-rail")
                        .track_focus(&self.transcript.user_history.scope)
                        .flex()
                        .flex_col()
                        .max_h_full()
                        .min_h_0()
                        .py_2()
                        .child(actions)
                        .child(rail),
                ),
            preview,
        ))
    }

    fn scroll_history_ticks(
        &mut self,
        event: &gpui::ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Consume the gesture even at either end or when all ticks fit.
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(window.line_height());
        let scroll = &self.transcript.user_history.list_scroll;
        let current = scroll.offset().y;
        // The native scroll view already applied the delta inside the tick list.
        // Forward wheel events from its padding and the floating preview only.
        let next = if scroll.bounds().contains(&event.position) {
            current
        } else {
            current + delta.y
        };
        let next = next.clamp(-scroll.max_offset().height, px(0.0));
        if next != current {
            scroll.set_offset(point(px(0.0), next));
            cx.notify();
        }
        if delta.y > px(0.0) && delta.y >= delta.x.abs() && next == px(0.0) {
            self.load_older_user_ticks(cx);
        }
    }

    fn history_tick_preview(
        &self,
        index: usize,
        tick: &Tick,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let history = &self.transcript.user_history;
        let rail = history.list_scroll.bounds();
        // A partially visible tick's center can leave the viewport during fine scrolling.
        let y = match history.hovered {
            Some(Hover::Tick(_)) => window.mouse_position().y,
            Some(Hover::Preview(y)) => y,
            None => {
                history.list_scroll.bounds_for_item(index)?.center().y
                    + history.list_scroll.offset().y
            }
        };
        if y < rail.top() || y > rail.bottom() {
            return None;
        }
        let reply = match &tick.target {
            Target::Live(key) => reply_summary(&self.transcript.rows, key),
            Target::Legacy(page, key) => reply_summary(&page.rows, key),
            Target::Native(id, _) => history.context.as_ref().and_then(|page| {
                let message = page
                    .messages
                    .iter()
                    .find(|message| work_client::canonical_entry_id(message) == Some(id))?;
                let key = work_viewmodel::transcript::message_id(message).unwrap_or(id);
                reply_summary(&page.rows, &format!("user/{key}"))
            }),
        };
        let palette = self.palette;
        let width =
            (window.viewport_size().width - rail.right() - px(16.0)).clamp(px(160.0), px(320.0));
        let card = div()
            .w(width)
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py(px(7.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(palette.strong_line)
            .bg(palette.subtle)
            .shadow_md()
            .child(
                self.text(tick.preview.clone(), 13.0, palette.text)
                    .line_clamp(2)
                    .font_weight(FontWeight::MEDIUM),
            )
            .when_some(reply, |card, reply| {
                card.child(self.text(reply, 12.0, palette.muted).line_clamp(3))
            })
            .with_animation(
                "history-preview",
                Animation::new(RAIL_ANIMATION),
                |card, progress| card.opacity(1.0 - (1.0 - progress).powi(3)),
            );
        // Include the gap so moving from a tick onto the preview never hits the
        // transcript underneath. The deferred card receives hover before the rail.
        let card = div()
            .id("history-preview-area")
            .pl(px(6.0))
            .occlude()
            .on_hover(cx.listener(move |shell, hovered, _, cx| {
                let history = &mut shell.transcript.user_history;
                if *hovered {
                    history.hovered = Some(Hover::Preview(y));
                } else if matches!(history.hovered, Some(Hover::Preview(_))) {
                    history.hovered = None;
                }
                cx.notify();
            }))
            .on_scroll_wheel(cx.listener(Self::scroll_history_ticks))
            .child(card);
        Some(
            deferred(
                anchored()
                    .position(point(rail.right(), y - px(16.0)))
                    .snap_to_window_with_margin(px(8.0))
                    .child(card),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn history_tick(
        &self,
        index: usize,
        ticks: &Rc<[Tick]>,
        mark: Div,
        tab_stop: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let id = format!("user-history-tick/{}", ticks[index].id);
        let ticks = Rc::clone(ticks);
        self.navigation_control(self.button_frame(gpui::SharedString::from(id)), true)
            .track_focus(
                &self.transcript.user_history.row_focus[index]
                    .clone()
                    .tab_stop(
                        tab_stop
                            && self.navigation_keyboard_enabled()
                            && self.layout.overlay.is_none(),
                    ),
            )
            .w_full()
            .h(px(TICK_HEIGHT))
            .pl(px(2.0))
            .pr_0()
            .justify_start()
            .rounded(px(4.0))
            .child(mark)
            .on_key_down(
                cx.listener(move |shell, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    let history = &shell.transcript.user_history;
                    let last = history.row_focus.len().saturating_sub(1);
                    let next = match event.keystroke.key.as_str() {
                        "up" => index.saturating_sub(1),
                        "down" => (index + 1).min(last),
                        "home" => 0,
                        "end" => last,
                        _ => return,
                    };
                    if let Some(focus) = history.row_focus.get(next) {
                        focus.focus(window);
                        history.list_scroll.scroll_to_item(next);
                        shell.transcript.user_history.hovered = None;
                        shell.transcript.reading_keyboard_focus = true;
                    }
                    if index == 0 && event.keystroke.key == "up" {
                        shell.load_older_user_ticks(cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(
                cx.listener(move |shell, event: &gpui::ClickEvent, window, cx| {
                    shell.transcript.reading_keyboard_focus = event.mouse_position().is_none();
                    shell.transcript.user_history.hovered = None;
                    match &ticks[index].target {
                        Target::Live(key) => shell.jump_to_live_user(key.clone(), window, cx),
                        Target::Native(id, leaf) => {
                            shell.open_native_user(id.clone(), leaf.clone(), window, cx)
                        }
                        Target::Legacy(page, key) => {
                            shell.plugin_ui.close_message_menu();
                            shell.transcript.user_history.clear_context();
                            shell.transcript.user_history.context =
                                Some(Rc::new(ContextPage::select_legacy(page, key.clone())));
                            shell.transcript.focus.focus(window);
                            cx.notify();
                        }
                    }
                }),
            )
    }

    fn history_action(&self, id: &'static str, label: &str) -> gpui::Stateful<Div> {
        self.navigation_control(self.button(id, label), self.layout.overlay.is_none())
    }

    pub(super) fn history_context_bar(&self, cx: &mut Context<Self>) -> Div {
        let history = &self.transcript.user_history;
        let busy = history.context_read.is_some();
        let palette = self.palette;
        div()
            .track_focus(&history.context_scope)
            .flex()
            .flex_col()
            .flex_none()
            .border_b_1()
            .border_color(palette.line)
            .px_3()
            .py_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        self.text(self.tr("历史消息", "Message history"), 13.0, palette.text)
                            .font_weight(FontWeight::MEDIUM)
                            .flex_1(),
                    )
                    .when(busy, |bar| {
                        bar.child(self.text(self.tr("正在读取…", "Loading…"), 12.0, palette.muted))
                    })
                    .when_some(history.context.as_deref().filter(|_| !busy), |bar, page| {
                        bar.children(
                            [
                                (
                                    "history-context-before",
                                    self.tr("上一页", "Previous"),
                                    &page.before,
                                ),
                                (
                                    "history-context-after",
                                    self.tr("下一页", "Next"),
                                    &page.after,
                                ),
                            ]
                            .into_iter()
                            .filter_map(|(id, label, query)| {
                                let query = query.clone()?;
                                Some(self.history_action(id, label).on_click(cx.listener(
                                    move |shell, _, window, cx| {
                                        shell.transcript.focus.focus(window);
                                        shell.read_user_history(query.clone(), true, cx);
                                    },
                                )))
                            }),
                        )
                    })
                    .when_some(history.context_error.as_ref(), |bar, (query, _)| {
                        let query = query.clone();
                        bar.child(
                            self.history_action("history-context-retry", self.tr("重试", "Retry"))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.transcript.focus.focus(window);
                                    shell.read_user_history(query.clone(), true, cx);
                                })),
                        )
                    })
                    .child(
                        self.history_action(
                            "history-back-to-live",
                            self.tr("回到最新消息", "Back to latest"),
                        )
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.return_to_live_messages(window, cx);
                        })),
                    ),
            )
            .when_some(history.context_error.as_ref(), |bar, (_, error)| {
                bar.child(self.text(error.clone(), 12.0, palette.danger).py_1())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Locale, preview};

    #[test]
    fn previews_bound_multiline_and_attachment_messages() {
        assert_eq!(
            preview("多行\n 引用\t示例", false, Locale::ZhCn),
            "多行 引用 示例"
        );
        assert_eq!(preview("\n", true, Locale::ZhCn), "附件消息");
        assert_eq!(preview("\n", true, Locale::EnUs), "Attachment");
        assert_eq!(preview("", false, Locale::EnUs), "User message");
        assert_eq!(
            preview(&"中".repeat(110), false, Locale::ZhCn)
                .chars()
                .count(),
            110
        );
        assert!(preview(&"中".repeat(111), false, Locale::ZhCn).ends_with('…'));
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn history_wheel_stays_on_the_timeline_and_preview(cx: &mut gpui::TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent};
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let mut snapshot = crate::data::Snapshot::fixture();
    snapshot.history = Arc::new(
        (0..30)
            .map(|i| {
                serde_json::json!({
                    "id": format!("question-{i}"), "role":"user", "content":format!("历史消息 {i}")
                })
            })
            .collect(),
    );
    snapshot.blocks.clear();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut shell = Shell::new(snapshot, None, window.appearance(), cx);
            shell.transcript.user_history.open = true;
            shell
        });
        crate::prepare_node_view(&view, window, cx, false);
        crate::Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let view = crate::Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active();
        view.update(cx, |shell, cx| {
            let before = shell.history_ticks();
            assert_eq!(before.len(), 30);
            assert!(Rc::ptr_eq(&before, &shell.history_ticks()));
            let locale = shell.preferences.locale;
            shell.preferences.locale = if locale == Locale::ZhCn {
                Locale::EnUs
            } else {
                Locale::ZhCn
            };
            let translated = shell.history_ticks();
            assert!(!Rc::ptr_eq(&before, &translated));
            assert_eq!(before[0].id, translated[0].id);
            shell.preferences.locale = locale;
            let restored = shell.history_ticks();
            shell.transcript.user_history.reset_list();
            assert!(!Rc::ptr_eq(&restored, &shell.history_ticks()));
            shell.repaint_transcript(cx);
        });
    });
    cx.run_until_parked();
    let (ticks, messages) = cx.update(|window, cx| {
        let workbench = crate::Workbench::from_window(window, cx).unwrap();
        let view = workbench.read(cx).active();
        let transcript = &view.read(cx).transcript;
        (
            transcript.user_history.list_scroll.clone(),
            transcript.scroll.clone(),
        )
    });
    assert!(ticks.max_offset().height > px(100.));
    assert!(messages.max_offset().height > px(100.));
    let center = ticks.bounds().center();
    let wheel = |position, amount| ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(amount))),
        ..Default::default()
    };
    // Leave room for the transcript to move in either direction if an event leaks.
    let body = messages.bounds().center();
    cx.simulate_mouse_move(body, None, Default::default());
    cx.simulate_event(wheel(body, 90.));
    cx.run_until_parked();
    let initial = messages.offset();
    assert!(initial.y < px(0.) && initial.y > -messages.max_offset().height);
    cx.simulate_mouse_move(center, None, Default::default());
    cx.run_until_parked();
    cx.simulate_event(wheel(center, 1000.));
    cx.run_until_parked();
    assert_eq!(ticks.offset().y, px(0.));
    assert_eq!(messages.offset(), initial);
    let bridge = point(ticks.bounds().right() + px(3.), center.y);
    let preview = point(bridge.x + px(40.), center.y);
    for position in [bridge, preview] {
        cx.simulate_mouse_move(position, None, Default::default());
        cx.run_until_parked();
        cx.simulate_event(wheel(position, 30.));
        cx.run_until_parked();
        assert_eq!(messages.offset(), initial, "wheel leaked at {position:?}");
    }
    cx.simulate_event(wheel(preview, -30.));
    cx.run_until_parked();
    assert_eq!(ticks.offset().y, px(-30.));
    assert_eq!(messages.offset(), initial);
    cx.simulate_event(wheel(preview, -1000.));
    cx.run_until_parked();
    assert_eq!(ticks.offset().y, -ticks.max_offset().height);
    cx.simulate_event(ScrollWheelEvent {
        position: preview,
        delta: ScrollDelta::Lines(point(0., -1.)),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(messages.offset(), initial);
    cx.simulate_mouse_move(body, None, Default::default());
    cx.run_until_parked();
    cx.simulate_event(wheel(body, 30.));
    cx.run_until_parked();
    assert_ne!(messages.offset(), initial);
}
