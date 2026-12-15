//! Native review only. No file names or paths are exposed via the tool API.
use super::*;
use attachments::Selection;

pub(super) struct Review {
    page: Page,
    selection: Selection,
}
impl Pane {
    pub(super) fn pick_batch(
        &mut self,
        directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self
            .frame
            .as_ref()
            .map(|f| f.page.clone())
            .filter(|p| !p.origin.is_empty())
        else {
            self.error = Some("请先打开需要上传的网页。".into());
            cx.notify();
            return;
        };
        self.revoke(cx);
        self.batch_panel = true;
        let Some(valid) = self.ticket() else { return };
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: !directory,
            prompt: Some("核对上传清单".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let files = cx
                .background_executor()
                .spawn(async move { Selection::batch(paths, directory) })
                .await;
            let _ = this.update(cx, |v, cx| {
                if !valid() || !v.foreground || v.frame.as_ref().is_none_or(|f| f.page != page) {
                    return;
                }
                match files {
                    Ok(selection) => {
                        v.review = Some(Review { page, selection });
                        v.last = "请核对文件清单".into();
                    }
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn fixture_selection(&mut self, selection: Selection, cx: &mut Context<Self>) {
        let page = self.frame.as_ref().unwrap().page.clone();
        self.review = Some(Review { page, selection });
        cx.notify();
    }
    fn confirm_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.review.as_ref() else {
            return;
        };
        let Some(valid) = self.ticket() else { return };
        let count = review.selection.manifest().count();
        let detail = format!(
            "会话 {}\n账号 {}\n网站 {}\n允许当前会话在 15 分钟内将清单中的 {} 个文件按顺序交给此网页的唯一文件框。网站可能立即上传。不会授权查看或点击。",
            self.session, self.label, review.page.origin, count
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            "授权按清单附加文件？",
            Some(&detail),
            &[PromptButton::ok("授权此清单"), PromptButton::cancel("取消")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update(cx, |v, cx| {
                if !valid() || !v.foreground {
                    return;
                }
                if let Some(review) = v.review.take()
                    && v.frame.as_ref().is_some_and(|f| f.page == review.page)
                {
                    v.last = "正在核对文件框".into();
                    v.send(Event::Batch(review.page, review.selection), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn upload_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.palette;
        let mut panel = div().flex().flex_col().min_h_0().flex_1().gap_2().p_2();
        let bar = div().flex().items_center().flex_none().gap_1();
        if let Some(review) = &self.review {
            let mut rows = div()
                .id("batch-manifest")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            let mut size = 0;
            for (i, (name, len)) in review.selection.manifest().enumerate() {
                size += len;
                rows = rows.child(
                    div()
                        .py_1()
                        .border_b_1()
                        .border_color(p.line)
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().min_w_0().flex_1().child(format!(
                            "{}. {} · {} B",
                            i + 1,
                            name,
                            len
                        )))
                        .child(
                            self.button(("remove-file", i), "移除")
                                .debug_selector(move || format!("batch-remove-{i}"))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if let Some(review) = v.review.as_mut()
                                        && review.selection.remove(i)
                                    {
                                        v.review = None;
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            }
            let count = review.selection.manifest().count();
            panel = panel
                .child(format!("{} · {}", self.label, review.page.origin))
                .child(format!("待核对 {count} 个文件 · {size} 字节"))
                .child(rows)
                .child(
                    bar.child(self.button("discard-review", "取消").on_click(cx.listener(
                        |v, _, _, cx| {
                            v.review = None;
                            v.batch_panel = false;
                            v.last = "已取消".into();
                            cx.notify()
                        },
                    )))
                    .child(
                        self.button("confirm-review", "授权此清单")
                            .debug_selector(|| "batch-approve".into())
                            .bg(p.keyword)
                            .text_color(p.bg)
                            .on_click(cx.listener(|v, _, w, cx| v.confirm_batch(w, cx))),
                    ),
                );
        } else {
            let files = self
                .button("pick-files", "选择文件")
                .bg(p.subtle)
                .on_click(cx.listener(|v, _, w, cx| v.pick_batch(false, w, cx)));
            let folder = self
                .button("pick-folder", "选择文件夹")
                .bg(p.subtle)
                .on_click(cx.listener(|v, _, w, cx| v.pick_batch(true, w, cx)));
            let back = self
                .button("cancel-batch", "返回")
                .on_click(cx.listener(|v, _, _, cx| {
                    v.batch_panel = false;
                    cx.notify()
                }));
            panel=panel.child("批量附件")
                .child("选择文件后逐项核对。每份清单最多 40 个，单个 16 MiB，合计 128 MiB。")
                .child("文件夹只取当前层常见办公文件、图片和视频，不包含隐藏项、子目录及链接。")
                .child("已接管当前网页。授权仅限当前账号和文档，持续 15 分钟。网站收到文件后可能立即上传。")
                .child(bar.flex_wrap().child(files).child(folder).child(back));
        }
        panel
    }
}
