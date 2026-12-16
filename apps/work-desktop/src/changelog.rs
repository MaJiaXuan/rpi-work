//! Packaged release notes and per-version launch state.

use std::{fs, io, path::Path, sync::LazyLock};

use gpui::{Context, Div, FocusHandle, FontWeight, Window, div, prelude::*, px};
use work_viewmodel::{connection, conversation::markdown};

use super::{Shell, project_management::trap_dialog_focus, rich_text::ReadingScroll};
use crate::updates::VERSION;

struct Notes {
    body: markdown::MarkdownView,
    changes: Option<String>,
}

impl Notes {
    fn parse(source: &str) -> Self {
        use markdown::{Element, Node};

        let mut body = markdown::present(source);
        let changes = if let Some(Node::Element {
            tag: Element::P,
            children,
            ..
        }) = body.nodes.last()
            && let [
                Node::Link {
                    href: Some(url),
                    path: _,
                    children,
                },
            ] = children.as_slice()
            && matches!(children.as_slice(), [Node::Text { text }] if text == "查看完整变更")
        {
            let url = url.clone();
            body.nodes.pop();
            Some(url)
        } else {
            None
        };
        Self { body, changes }
    }
}

static NOTES: LazyLock<Notes> = LazyLock::new(|| Notes::parse(include_str!("../RELEASE.md")));

pub(super) struct Dialog {
    focus: FocusHandle,
    reading: FocusHandle,
    back: Option<FocusHandle>,
    automatic: bool,
}

impl Shell {
    pub(crate) fn show_startup_changelog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first_display = connection::native_path()
            .as_deref()
            .and_then(Path::parent)
            .map_or(Ok(true), |config| claim_version(config, VERSION));
        if first_display.unwrap_or_else(|error| {
            eprintln!("could not record the changelog display for {VERSION}: {error}");
            true
        }) {
            self.open_changelog(true, window, cx);
        }
    }

    pub(super) fn open_changelog(
        &mut self,
        automatic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = Dialog {
            focus: cx.focus_handle(),
            reading: cx.focus_handle().tab_stop(true),
            back: window.focused(cx),
            automatic,
        };
        dialog.reading.focus(window);
        self.changelog = Some(dialog);
        cx.notify();
    }

    fn close_changelog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.changelog.take() else {
            return;
        };
        if let Some(back) = dialog.back {
            back.focus(window);
        } else {
            self.focus_composer(window);
        }
        if dialog.automatic {
            self.begin_automatic_runtime();
        }
        cx.notify();
    }

    pub(super) fn changelog_dialog(&self, height: f32, cx: &mut Context<Self>) -> Option<Div> {
        let dialog = self.changelog.as_ref()?;
        let palette = self.palette;
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .bg(gpui::rgba(if self.dark { 0x00000088 } else { 0x00000040 }))
                .child(
                    div()
                        .id("changelog-dialog")
                        .track_focus(&dialog.focus)
                        .map(|content| trap_dialog_focus(content, &dialog.focus))
                        .tab_group()
                        .w_full()
                        .max_w(px(680.0))
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(palette.line)
                        .shadow_lg()
                        .bg(palette.bg)
                        .capture_key_down(cx.listener(
                            |shell, event: &gpui::KeyDownEvent, window, cx| {
                                let keys = &event.keystroke;
                                if keys.key == "escape" && !keys.modifiers.modified() {
                                    shell.close_changelog(window, cx);
                                    window.prevent_default();
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .h(px(48.0))
                                .flex_none()
                                .pl_5()
                                .pr_2()
                                .border_b_1()
                                .border_color(palette.line)
                                .child(
                                    self.text(self.tr("更新日志", "Changelog"), 17.0, palette.text)
                                        .flex_1()
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .when_some(NOTES.changes.as_deref(), |header, url| {
                                    header.child(
                                        self.setting_choice(
                                            "changelog-full-changes",
                                            self.tr("查看完整变更", "View Full Changelog"),
                                            false,
                                        )
                                        .on_click(move |_, _, cx| cx.open_url(url)),
                                    )
                                })
                                .child(
                                    self.navigation_tooltip(
                                        self.icon_button("changelog-close", "x", 32.0)
                                            .h(px(32.0))
                                            .tab_index(0)
                                            .border_1()
                                            .border_color(gpui::transparent_black())
                                            .focus(|button| {
                                                button.border_color(palette.strong_line)
                                            })
                                            .on_click(cx.listener(|shell, _, window, cx| {
                                                shell.close_changelog(window, cx);
                                            })),
                                        self.tr("关闭", "Close"),
                                    ),
                                ),
                        )
                        .child(ReadingScroll {
                            id: "changelog-body",
                            keyboard: true,
                            click_to_scroll: false,
                            focus: palette.strong_line,
                            viewport: div()
                                .track_focus(&dialog.reading)
                                .max_h(px((height - 82.0).clamp(0.0, 620.0)))
                                .border_1()
                                .border_color(gpui::transparent_black())
                                .px_5()
                                .py_3()
                                .child(self.render_markdown(
                                    "changelog-notes",
                                    &NOTES.body,
                                    false,
                                    true,
                                )),
                        }),
                ),
        )
    }
}

fn claim_version(config: &Path, version: &str) -> io::Result<bool> {
    let directory = config.join("changelog-seen");
    fs::create_dir_all(&directory)?;
    match fs::File::create_new(directory.join(version)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_generated_compare_link_as_an_action() {
        let url = "https://example.com/compare/v1...v2";
        let notes = Notes::parse(&format!("## Changes\n\n[查看完整变更]({url})"));
        assert_eq!(notes.changes.as_deref(), Some(url));
        assert_eq!(notes.body.nodes.len(), 1);
        let other = Notes::parse(&format!("## Changes\n\n[Documentation]({url})"));
        assert!(other.changes.is_none());
        assert_eq!(other.body.nodes.len(), 2);
    }

    #[test]
    fn records_each_version_once_even_after_opening_an_older_version() {
        let config = tempfile::tempdir().unwrap();
        assert!(claim_version(config.path(), "0.1.30").unwrap());
        assert!(!claim_version(config.path(), "0.1.30").unwrap());
        assert!(claim_version(config.path(), "0.1.31").unwrap());
        assert!(!claim_version(config.path(), "0.1.30").unwrap());
        assert!(!claim_version(config.path(), "0.1.31").unwrap());
    }
}
