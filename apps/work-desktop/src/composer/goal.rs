//! Session-scoped Goal status beside the composer. History retains its own notices.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Context, Div, Entity, FontWeight, PromptButton, PromptLevel, Task, WeakEntity, Window, div,
    prelude::*, px,
};
use work_core::ConnectionState;

use super::Shell;
use crate::data::{
    AbortRead,
    goal::{Action, Goal, Status},
};
use crate::icons::icon;

pub(super) struct Panel {
    pub(super) current: Option<Goal>,
    clock: Entity<Clock>,
    read: Option<(Task<()>, AbortRead)>,
    again: bool,
    scheduled: Option<Task<()>>,
    write: Option<Task<()>>,
    stale: bool,
    error: Option<&'static str>,
}

impl Panel {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        let owner = cx.weak_entity();
        Self {
            clock: cx.new(|_| Clock { owner, tick: None }),
            current: None,
            read: None,
            again: false,
            scheduled: None,
            write: None,
            stale: false,
            error: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.current = None;
        self.read = None;
        self.again = false;
        self.scheduled = None;
        self.write = None;
        self.error = None;
        self.stale = false;
    }
}

fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

// Only invalidate the clock once a second, never the whole transcript.
struct Clock {
    owner: WeakEntity<Shell>,
    tick: Option<Task<()>>,
}

impl Render for Clock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let shell = owner.read(cx);
        let panel = &shell.composer.goal;
        let Some(goal) = panel.current.as_ref().filter(|_| !panel.stale) else {
            return div();
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let Some(elapsed) = goal.elapsed(now) else {
            return div();
        };
        let label = shell
            .text(duration(elapsed), 12., shell.palette.muted)
            .flex_none();
        if goal.status == Status::Active && goal.active_since.is_some() && self.tick.is_none() {
            let delay = cx.background_executor().timer(Duration::from_secs(1));
            self.tick = Some(cx.spawn(async move |clock, cx| {
                delay.await;
                let _ = clock.update(cx, |clock, cx| {
                    clock.tick = None;
                    cx.notify();
                });
            }));
        }
        label
    }
}

impl Shell {
    fn goal_available(&self) -> bool {
        self.has_extension_command("goal")
            && !self.local_node_unavailable()
            && self.runtime.frame.as_ref().is_some_and(|frame| {
                frame.projection.connection == ConnectionState::Online
                    && frame.access.as_ref().is_some_and(|access| {
                        access.supports_command("get_session_branch")
                            && access.supports_command("execute_command")
                    })
            })
    }

    pub(super) fn refresh_goal(&mut self, cx: &mut Context<Self>) {
        if !self.goal_available() {
            return;
        }
        let Some((node, frame)) = self.node.as_ref().zip(self.runtime.frame.as_ref()) else {
            return;
        };
        let panel = &mut self.composer.goal;
        if panel.write.is_some() {
            return;
        }
        if panel.read.is_some() {
            panel.again = true;
            return;
        }
        panel.scheduled = None;
        let revision = self.navigation_revision;
        let request = node.read_goal(frame.session_id.clone());
        let abort = AbortRead(request.abort_handle());
        let task = cx.spawn(async move |this, cx| {
            let result = request.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |shell, cx| {
                if shell.navigation_revision != revision {
                    return;
                }
                let panel = &mut shell.composer.goal;
                panel.read = None;
                let stale = result.is_none();
                let changed =
                    panel.stale != stale || result.as_ref().is_some_and(|g| *g != panel.current);
                panel.stale = stale;
                if let Some(current) = result {
                    panel.current = current;
                }
                if changed {
                    panel.clock.update(cx, |_, cx| cx.notify());
                    cx.notify();
                }
                if std::mem::take(&mut panel.again) {
                    shell.refresh_goal(cx);
                } else if panel.current.is_some() {
                    // Pick up a pause, clear or revision on another device even
                    // when the session is quiet. Never poll empty sessions.
                    let timer = cx.background_executor().timer(Duration::from_secs(10));
                    panel.scheduled = Some(cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |shell, cx| shell.refresh_goal(cx));
                    }));
                }
            });
        });
        panel.read = Some((task, abort));
    }

    fn change_goal(&mut self, expected: Goal, action: Action, cx: &mut Context<Self>) {
        if !self.goal_available() {
            return;
        }
        let Some((node, frame)) = self.node.as_ref().zip(self.runtime.frame.as_ref()) else {
            return;
        };
        let panel = &mut self.composer.goal;
        if panel.write.is_some()
            || panel.stale
            || !panel.current.as_ref().is_some_and(|g| g.matches(&expected))
        {
            return;
        }
        panel.read = None;
        panel.scheduled = None;
        panel.again = false;
        panel.error = None;
        let request = node.change_goal(frame.session_id.clone(), expected, action);
        let revision = self.navigation_revision;
        panel.write = Some(cx.spawn(async move |this, cx| {
            let confirmed = matches!(request.await, Ok(Ok(())));
            let _ = this.update(cx, |shell, cx| {
                if shell.navigation_revision != revision {
                    return;
                }
                shell.composer.goal.write = None;
                if !confirmed {
                    shell.composer.goal.error = Some(shell.tr(
                        "未确认操作结果，请核对目标状态。",
                        "Could not confirm the action. Check the current goal.",
                    ));
                }
                shell.refresh_goal(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn clear_goal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(goal) = self.composer.goal.current.clone() else {
            return;
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            self.tr(
                "清除当前目标？此操作无法撤销。",
                "Clear this goal? This cannot be undone.",
            ),
            Some(&goal.title),
            &[
                PromptButton::ok(self.tr("清除目标", "Clear Goal")),
                PromptButton::cancel(self.tr("取消", "Cancel")),
            ],
            cx,
        );
        let revision = self.navigation_revision;
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |shell, cx| {
                    if shell.navigation_revision == revision {
                        shell.change_goal(goal, Action::Clear, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn edit_goal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(goal) = self.composer.goal.current.as_ref() else {
            return;
        };
        let key = self.draft_key();
        if self.drafts.loading_attachments(key)
            || self.drafts.get(&key).is_some_and(|d| {
                !d.input.text.is_empty()
                    || d.has_content()
                    || d.missing_attachments
                    || d.confirm_restored_delivery
                    || d.receipt().is_some()
            })
        {
            self.composer.goal.error = Some(self.tr(
                "请先处理输入框里的草稿，再编辑目标。",
                "Finish the current draft before editing the goal.",
            ));
        } else if let Some(text) = replacement(goal) {
            let warning = if goal.max_turns.is_some() || goal.deadline_ms.is_some() {
                self.tr(
                    "发送将替换目标并重新计时，轮次和时限会重置。",
                    "Sending replaces the goal and resets elapsed time, turn and time limits.",
                )
            } else {
                self.tr(
                    "发送将替换当前目标并重新计时。",
                    "Sending replaces the current goal and restarts its timer.",
                )
            };
            self.composer.goal.error = None;
            let draft = self.drafts.edit(key);
            draft.load_sent_message(&text, vec![]);
            draft.notice = Some(warning.into());
            self.focus_composer(window);
            self.persist_drafts(cx.background_executor());
        } else {
            self.composer.goal.error = Some(self.tr(
                "目标或备注中的引号和空白无法通过 /goal 原样保留，未生成草稿。",
                "The /goal command cannot preserve the quotes and spacing in this goal or its notes. No draft was created.",
            ));
        }
        cx.notify();
    }

    pub(super) fn goal_strip(&self, width: f32, cx: &Context<Self>) -> Option<Div> {
        let panel = &self.composer.goal;
        let goal = panel.current.as_ref()?;
        let palette = self.palette;
        let narrow = width < 420.;
        let label = if panel.stale {
            self.tr("状态待核对", "Status unknown")
        } else {
            match goal.status {
                Status::Active if !narrow => self.tr("进行中的目标", "Active goal"),
                Status::Active => self.tr("进行中", "Active"),
                Status::Paused => self.tr("已暂停", "Paused"),
                Status::Waiting => self.tr("等待中", "Waiting"),
                Status::Blocked => self.tr("受阻", "Blocked"),
                Status::UsageLimited => self.tr("用量受限", "Usage limit"),
                Status::BudgetLimited => self.tr("预算受限", "Budget limit"),
                Status::Complete => return None,
            }
        };
        let enabled = panel.write.is_none() && !panel.stale && self.goal_available();
        let toggle = goal.toggle();
        let (shape, tip) = if toggle == Action::Pause {
            ("circle-pause", self.tr("暂停目标", "Pause Goal"))
        } else {
            ("circle-play", self.tr("继续目标", "Resume Goal"))
        };
        let button = |id: &'static str, shape: &'static str, tip: &'static str| {
            self.navigation_tooltip(
                self.activity_button(id, enabled).child(icon(
                    shape,
                    15.,
                    if enabled {
                        palette.muted
                    } else {
                        palette.strong_line
                    },
                )),
                tip,
            )
        };
        let preview = goal.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = self.navigation_tooltip(
            div()
                .id("goal-summary")
                .debug_selector(|| "goal-summary".into())
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(icon("goal", 15., palette.muted).flex_none())
                .child(
                    self.text(label, 12., palette.text)
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_none(),
                )
                .child(
                    self.text(preview, 13., palette.muted)
                        .flex_1()
                        .min_w_0()
                        .line_clamp(1)
                        .truncate(),
                ),
            goal.title.clone(),
        );
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .child(
                button("goal-clear", "trash", self.tr("清除目标", "Clear Goal")).when(
                    enabled,
                    |b| {
                        b.on_click(cx.listener(|shell, _, window, cx| shell.clear_goal(window, cx)))
                    },
                ),
            )
            .child(button("goal-toggle", shape, tip).when(enabled, |b| {
                b.on_click(cx.listener(move |shell, _, _, cx| {
                    if let Some(goal) = shell.composer.goal.current.clone() {
                        shell.change_goal(goal, toggle, cx);
                    }
                }))
            }))
            .child(
                button(
                    "goal-edit",
                    "pencil",
                    self.tr("编辑并替换目标", "Edit and Replace Goal"),
                )
                .when(enabled, |b| {
                    b.on_click(cx.listener(|shell, _, window, cx| shell.edit_goal(window, cx)))
                }),
            );
        let row = div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .pl_2()
            .min_h(px(28.))
            .child(title)
            .when(width >= 350. && !panel.stale, |row| {
                row.child(panel.clock.clone())
            })
            .child(controls);
        Some(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(row)
                .when_some(panel.error, |panel, error| {
                    panel.child(
                        div()
                            .flex()
                            .items_center()
                            .pl_2()
                            .gap_1()
                            .child(self.text(error, 12., palette.danger).flex_1().min_w_0())
                            .child(
                                self.navigation_tooltip(
                                    self.activity_button("goal-dismiss", true)
                                        .child(icon("x", 15., palette.muted))
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            shell.composer.goal.error = None;
                                            cx.notify();
                                        })),
                                    self.tr("关闭", "Dismiss"),
                                ),
                            ),
                    )
                }),
        )
    }
}

// rpi-goal toggles grouping on every double quote, treats backslashes
// literally and strips one pair of either kind of surrounding quote.
fn quoted_part(value: &str) -> Option<String> {
    let mut inside = false;
    let mut inner_space = false;
    let mut outer_space = false;
    for ch in value.chars() {
        if ch == '"' {
            inside = !inside;
        } else if ch.is_whitespace() {
            if inside {
                inner_space = true;
            } else {
                outer_space = true;
            }
        }
    }
    if inside {
        None
    } else if !inner_space {
        Some(format!("\"{value}\""))
    } else if !outer_space {
        Some(format!("'{value}'"))
    } else {
        None
    }
}

fn goal_argument(value: &str) -> Option<String> {
    if let Some(part) = quoted_part(value) {
        return Some(part);
    }
    // The parser joins parts with one ASCII space. Keep empty parts for
    // repeated spaces and quote every part so literal flags stay data.
    let mut inside = false;
    let parts = value
        .split(|ch| {
            if ch == '"' {
                inside = !inside;
            }
            ch == ' ' && !inside
        })
        .map(quoted_part)
        .collect::<Option<Vec<_>>>()?;
    Some(parts.join(" "))
}

// /goal start archives the previous objective. Stage the public command only;
// the user decides when to submit it. Never copy the internal turn prompt.
fn replacement(goal: &Goal) -> Option<String> {
    let mut draft = format!("/goal start {}", goal_argument(&goal.title)?);
    if !goal.notes.trim().is_empty() {
        draft.push_str(" --notes ");
        draft.push_str(&goal_argument(&goal.notes)?);
    }
    if let Some(tokens) = goal.token_budget {
        draft.push_str(&format!(" --tokens {tokens}"));
    }
    Some(draft)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn goal_timer_and_edit_draft_use_only_the_objective_and_user_options() {
        assert_eq!(duration(7), "7s");
        assert_eq!(duration(874), "14m 34s");
        assert_eq!(duration(3815), "1h 03m");
        let goal: Goal = serde_json::from_value(serde_json::json!({
            "id":"internal","title":"pause tests","notes":"preserve drafts",
            "status":"blocked","tokenBudget":1000
        }))
        .unwrap();
        assert_eq!(goal.elapsed(5000), None);
        assert_eq!(
            replacement(&goal).unwrap(),
            r#"/goal start "pause tests" --notes "preserve drafts" --tokens 1000"#
        );
    }

    #[test]
    fn goal_edit_keeps_quotes_backslashes_and_literal_flags() {
        let goal: Goal = serde_json::from_value(serde_json::json!({
            "id":"internal", "status":"blocked", "tokenBudget":1000,
            "title":r#"ship  "a --tokens 42" C:\tmp\"#,
            "notes":r#"'check' "--notes here" --tokens 7"#,
        }))
        .unwrap();
        assert_eq!(
            replacement(&goal).unwrap(),
            r#"/goal start "ship" "" '"a --tokens 42"' "C:\tmp\" --notes "'check'" '"--notes here"' "--tokens" "7" --tokens 1000"#
        );
        assert_eq!(
            goal_argument("start\n--notes").unwrap(),
            "\"start\n--notes\""
        );
        assert_eq!(goal_argument(r#"say \"ok\""#).unwrap(), r#""say \"ok\"""#);
    }

    #[test]
    fn goal_edit_declines_lossy_drafts() {
        let mut goal: Goal = serde_json::from_value(serde_json::json!({
            "id":"internal", "status":"blocked", "title":"unfinished \"quote", "notes":"keep"
        }))
        .unwrap();
        assert!(replacement(&goal).is_none());
        goal.title = "valid".into();
        goal.notes = "before\n\"two words\"".into();
        assert!(replacement(&goal).is_none());
    }
}
