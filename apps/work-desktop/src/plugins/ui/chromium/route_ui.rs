//! Native-only editor. Neither websites nor agent calls can supply or resume a route.
use super::*;
use engine::route::{Control, Plan, Progress};
impl Pane {
    pub(super) fn active_route(&self) -> Option<&Progress> {
        self.frame.as_ref()?.route.as_ref().filter(|r| r.active)
    }
    fn confirm_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(frame), Some(input), Some(valid)) =
            (&self.frame, &self.route_input, self.ticket())
        else {
            return;
        };
        let plan = match Plan::parse(&frame.page, &input.read(cx).value()) {
            Ok(plan) => plan,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let detail = format!(
            "会话 {}\n账号 {}\n{}\n\n将依次访问这些网址。切换账号后仍会在后台运行，打开页面可能触发网站操作。仅添加你信任的查询页。",
            self.session,
            self.label,
            plan.review()
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            "开始跨页检查？",
            Some(&detail),
            &[PromptButton::ok("开始检查"), PromptButton::cancel("取消")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update(cx, |pane, cx| {
                if !valid() || !pane.foreground || !pane.route_editor {
                    return;
                }
                pane.route_halt = Arc::default();
                pane.send(Event::StartRoute(plan, pane.route_halt.clone()), cx);
                pane.route_editor = false;
                pane.route_input = None;
                pane.task_panel = false;
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn edit_route(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let p = self.palette;
        let input = self
            .route_input
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .multi_line(true)
                        .rows(5)
                        .placeholder("/orders | 订单列表\n/reports | 本月报表")
                })
            })
            .clone();
        let site = self
            .frame
            .as_ref()
            .map(|f| f.page.origin.clone())
            .unwrap_or_default();
        let review = self
            .button("review-route", "核对计划")
            .debug_selector(|| "chromium-route-review".into())
            .bg(p.keyword)
            .text_color(p.bg)
            .on_click(cx.listener(|v, _, w, cx| v.confirm_route(w, cx)));
        let back = self
            .button("close-route", "返回")
            .on_click(cx.listener(|v, _, _, cx| {
                v.route_editor = false;
                v.route_input = None;
                cx.notify()
            }));
        div().id("route-editor").overflow_y_scroll().flex_1().min_h_0().p_3().child(
            div().flex().flex_col().gap_2().child(div().text_size(px(16.)).child("跨页检查"))
                .child(format!("{} · {}",self.label,site))
                .child("每行填写同源网址或以 / 开头的路径，用 | 分隔等待文字。最多 8 行。")
                .child(Input::new(&input))
                .child(div().text_color(p.muted).child("依次打开页面并检查文字，限时 5 分钟。请勿填写含密钥或会触发提交、删除等操作的网址。"))
                .child(div().flex().gap_2().child(review).child(back)))
    }
    pub(super) fn route_details(&self, progress: &Progress) -> gpui::Stateful<gpui::Div> {
        let p = self.palette;
        let mut rows = div()
            .id("route-results")
            .max_h(px(130.))
            .overflow_y_scroll()
            .flex_none()
            .p_2()
            .text_size(px(12.));
        for i in 0..progress.total {
            let status = if let Some(duration) = progress.durations.get(i) {
                format!("已匹配 · {:.1} 秒", duration.as_secs_f32())
            } else if i == progress.completed {
                progress.state.to_owned()
            } else if progress.active {
                "等待前一步".into()
            } else {
                "未执行".into()
            };
            rows = rows.child(
                div()
                    .flex()
                    .justify_between()
                    .py_1()
                    .child(format!("第 {} 页", i + 1))
                    .child(
                        div()
                            .text_color(if i == progress.completed {
                                p.keyword
                            } else {
                                p.muted
                            })
                            .child(status),
                    ),
            );
        }
        rows
    }
    pub(super) fn route_bar(&self, progress: &Progress, cx: &Context<Self>) -> gpui::Div {
        let id = progress.id;
        let mut row = div()
            .flex()
            .items_center()
            .flex_none()
            .min_w_0()
            .px_1()
            .bg(self.palette.subtle)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .child(progress.summary()),
            );
        if progress.active {
            let (label, action) = if progress.paused {
                ("恢复", Control::Resume)
            } else {
                ("暂停", Control::Pause)
            };
            row = row
                .child(
                    self.button("route-pause", label)
                        .debug_selector(|| "chromium-route-pause".into())
                        .on_click(cx.listener(move |p, _, _, cx| {
                            p.send(Event::RouteControl(id, action), cx)
                        })),
                )
                .child(
                    self.button("route-stop", "停止")
                        .text_color(self.palette.danger)
                        .debug_selector(|| "chromium-route-stop".into())
                        .on_click(cx.listener(move |p, _, _, cx| {
                            p.send(Event::RouteControl(id, Control::Stop), cx)
                        })),
                );
        }
        row
    }
}
