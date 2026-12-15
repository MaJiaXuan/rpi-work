//! File locations presented by tool cards. Open project files through the node.

use std::sync::Arc;

use gpui::{Context, Div, Window, div, prelude::*, px};
use serde_json::Value;
use work_viewmodel::conversation::{markdown::FileReference, tool_display};

use super::{Shell, message_attachments::PreviewLink, tool_preview::ToolDiff};
use crate::icons::icon;

pub(super) struct FileLocation {
    pub(super) path: String,
    pub(super) line: Option<u32>,
}

impl FileLocation {
    pub(super) fn label(&self) -> String {
        self.line
            .map_or_else(|| self.path.clone(), |line| format!("{}:{line}", self.path))
    }

    pub(super) fn filename(&self) -> &str {
        self.path
            .strip_prefix('@')
            .unwrap_or(&self.path)
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(&self.path)
    }

    pub(super) fn from_arguments(value: &Value) -> Option<String> {
        ["path", "filePath", "file_path", "file"]
            .into_iter()
            .find_map(|key| value[key].as_str().filter(|p| !p.is_empty()))
            .map(str::to_owned)
    }

    pub(super) fn from_call(name: &str, arguments: &str) -> Option<Self> {
        let read = tool_display::is_read(name);
        if !read && !tool_display::is_file_change(name) {
            return None;
        }
        let value: Value = serde_json::from_str(arguments).ok()?;
        let path = Self::from_arguments(&value)?;
        let line = read
            .then(|| {
                ["offset", "start_line", "startLine"]
                    .into_iter()
                    .find_map(|key| line_number(&value[key]))
            })
            .flatten();
        Some(Self { path, line })
    }
}

pub(super) enum FileButton<'a> {
    ProjectLocation,
    ProjectFilename,
    ProjectIcon,
    ReadSnapshot(&'a str),
    EditDiff(&'a Arc<ToolDiff>),
}

fn line_number(value: &Value) -> Option<u32> {
    u32::try_from(value.as_u64()?).ok().filter(|line| *line > 0)
}

pub(super) fn project_path(path: &str, root: &str) -> Option<String> {
    let path = path.strip_prefix('@').unwrap_or(path);
    if path.contains(char::is_control) || path.starts_with('~') || path.is_empty() {
        return None;
    }
    let windows = root.as_bytes().get(1) == Some(&b':') || root.starts_with("\\\\");
    let path = if windows {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let root = if windows {
        root.replace('\\', "/")
    } else {
        root.to_owned()
    };
    let relative = if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
        if root.is_empty() {
            return None;
        }
        let prefix = format!("{}/", root.trim_end_matches('/'));
        if windows
            && path
                .get(..prefix.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(&prefix))
        {
            &path[prefix.len()..]
        } else {
            path.strip_prefix(&prefix)?
        }
    } else {
        &path
    };
    let mut parts = Vec::new();
    for part in relative.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            part if part.contains([':', '\\']) => return None,
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(super) fn parse_grep_line(line: &str) -> Option<(&str, u32, &str, bool)> {
    // The excerpt may itself contain a location. Take the first complete
    // path:line: or path-line- prefix in the order it appears.
    line.match_indices([':', '-']).find_map(|(end, delimiter)| {
        let excerpt = line[end + 1..].strip_prefix(' ')?;
        let (path, number) = line[..end].rsplit_once(delimiter)?;
        let number = number.parse::<u32>().ok().filter(|&n| n > 0)?;
        (!path.is_empty()).then_some((path, number, excerpt, delimiter == "-"))
    })
}

fn grep_location(line: &str) -> Option<FileLocation> {
    let (path, line, _, context) = parse_grep_line(line)?;
    (!context).then(|| FileLocation {
        path: path.to_owned(),
        line: Some(line),
    })
}

impl Shell {
    pub(super) fn tool_file_button(
        &self,
        id: impl Into<gpui::ElementId>,
        location: &FileLocation,
        action: FileButton<'_>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let project = self
            .project
            .and_then(|index| self.snapshot.projects.get(index))
            .filter(|project| {
                !project.removed
                    && self.node.is_some()
                    && self
                        .session
                        .and_then(|index| self.snapshot.sessions.get(index))
                        .is_some_and(|session| session.project_id == project.id)
            });
        let location_label = location.label();
        let kind = match action {
            FileButton::ReadSnapshot(_) => self.tr("查看读取快照", "View Read Snapshot"),
            FileButton::EditDiff(_) => self.tr("查看编辑差异", "View Edit Diff"),
            _ => self.tr("打开项目当前文件", "Open Current Project File"),
        };
        let label = match action {
            FileButton::ProjectLocation => Some(location_label.as_str()),
            FileButton::ProjectIcon => None,
            _ => Some(location.filename()),
        };
        let tooltip = format!("{kind} · {location_label}");
        let session = self.session;
        let line = location.line;
        let palette = self.palette;
        let keyboard = self.navigation_keyboard_enabled() && self.layout.overlay.is_none();
        let button = self.navigation_tooltip(
            self.button(id, "")
                .h(px(24.0))
                .max_w_full()
                .min_w_0()
                .px_1()
                .gap_1()
                .justify_start()
                .tab_index(0)
                .tab_stop(keyboard)
                .focus(|style| style.bg(palette.hover))
                .children(label.map(|label| {
                    self.text(label.to_owned(), 12.0, palette.info)
                        .font_family(super::rich_text::CODE_FONT)
                        .min_w_0()
                        .line_clamp(1)
                        .truncate()
                }))
                .when(matches!(action, FileButton::ProjectIcon), |button| {
                    button
                        .w(px(24.0))
                        .justify_center()
                        .child(icon("folder", 14.0, palette.info).flex_none())
                }),
            tooltip,
        );
        let wrapper = div().flex().min_w_0();
        Some(match action {
            FileButton::ReadSnapshot(text) => {
                let text = text.to_owned();
                wrapper.child(PreviewLink {
                    button,
                    keyboard,
                    open: move |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                        if shell.session == session {
                            shell.preview_tool_text(&location_label, &text, window, cx);
                        }
                    },
                })
            }
            FileButton::EditDiff(diff) => {
                let diff = Arc::clone(diff);
                wrapper.child(PreviewLink {
                    button,
                    keyboard,
                    open: move |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                        if shell.session == session {
                            shell.preview_diffs(
                                &location_label,
                                vec![Arc::clone(&diff)],
                                false,
                                window,
                                cx,
                            );
                        }
                    },
                })
            }
            _ => {
                let project = project?;
                let raw = location.path.strip_prefix('@').unwrap_or(&location.path);
                let mut file = FileReference::parse(raw)?;
                file.line = line.or(file.line);
                let project = project.id.clone();
                wrapper.child(button.on_click(cx.listener(move |shell, _, window, cx| {
                    cx.stop_propagation();
                    if shell.session == session {
                        shell.open_file_reference(&project, &file, window, cx);
                    }
                })))
            }
        })
    }

    pub(super) fn grep_file_links(
        &self,
        name: &str,
        arguments: &str,
        output: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !matches!(name, "grep" | "functions.grep") {
            return None;
        }
        let args: Value = serde_json::from_str(arguments).ok()?;
        if !matches!(args["path"].as_str(), None | Some("" | "." | "./")) {
            return None;
        }
        let links: Vec<_> = output
            .lines()
            .take(100)
            .filter_map(grep_location)
            .take(12)
            .enumerate()
            .filter_map(|(index, file)| {
                self.tool_file_button(("grep-file", index), &file, FileButton::ProjectLocation, cx)
            })
            .collect();
        (!links.is_empty()).then(|| div().flex().flex_wrap().gap_1().children(links))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_paths_preserve_spaces_and_resolve_only_inside_the_project() {
        let read = FileLocation::from_call(
            "functions.read",
            r#"{"path":"src/file  name.rs","offset":17}"#,
        )
        .unwrap();
        assert_eq!(read.line, Some(17));
        assert_eq!(read.filename(), "file  name.rs");
        assert_eq!(read.label(), "src/file  name.rs:17");
        let edit =
            FileLocation::from_call("functions.edit", r#"{"path":"C:\\repo\\src\\main.rs"}"#)
                .unwrap();
        assert_eq!(edit.filename(), "main.rs");
        assert_eq!(edit.line, None);
        assert_eq!(
            project_path(&read.path, "/work/repo").as_deref(),
            Some("src/file  name.rs")
        );
        assert_eq!(
            project_path("@./src/../README.md", "/work/repo").as_deref(),
            Some("README.md")
        );
        assert_eq!(
            project_path("/work/repo/src/main.rs", "/work/repo").as_deref(),
            Some("src/main.rs")
        );
        assert_eq!(
            project_path(r"c:\Repo\src\main.rs", r"C:\repo").as_deref(),
            Some("src/main.rs")
        );
        for path in [
            "../other.txt",
            "/work/repo-other/README.md",
            "file:///some/file",
            "~/notes",
            "/work/repo",
        ] {
            assert!(project_path(path, "/work/repo").is_none(), "{path}");
        }
        assert!(FileLocation::from_call("bash", r#"{"path":"file"}"#).is_none());
        assert_eq!(
            grep_location("src/main.rs:31: match: text").unwrap().line,
            Some(31)
        );
        assert!(grep_location("src/main.rs-30- context").is_none());
        assert!(grep_location("src/main.rs-30- see README.md:99: example").is_none());
    }
}
