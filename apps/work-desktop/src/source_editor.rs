//! Sidebar code editing. The node owns persistence and compares the on-disk revision.

use std::collections::HashMap;

use futures_util::future::{FutureExt, Shared};
use gpui::{
    AnyElement, ClipboardItem, Context, Corner, DismissEvent, Div, Entity, Focusable, MouseButton,
    Pixels, Point, PromptButton, PromptLevel, SharedString, Subscription, Task, Window, anchored,
    deferred, div, prelude::*, px,
};
use gpui_component::{
    Theme,
    input::{Copy, Input, InputEvent, InputState, Paste, Position, Search},
    menu::{PopupMenu, PopupMenuItem},
};
use sha2::{Digest, Sha256};
use work_core::api::{PROJECT_FILE_SAVE_ACTION, PROJECT_TEXT_MAX_BYTES, ProjectFileSave};

use super::{Contents, Route, Shell};

#[path = "source_symbols.rs"]
mod symbols;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(in crate::shell) struct DocumentId {
    pub project: String,
    pub path: String,
}

pub(in crate::shell) type Save = Shared<Task<bool>>;

/// Identity and exact text covered by an exit prompt. A replacement editor,
/// even at the same path, needs its own confirmation.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::shell) struct Edit {
    pub id: DocumentId,
    editor: gpui::EntityId,
    value: SharedString,
    base: String,
}

pub(super) type Documents = HashMap<DocumentId, Document>;

pub(super) struct Document {
    pub(super) input: Entity<InputState>,
    _subscription: Subscription,
    sequence: u64,
    language: &'static str,
    saved: SharedString,
    sha256: String,
    crlf: bool,
    value: SharedString,
    saving: Option<Save>,
    error: Option<String>,
    outline: Option<Outline>,
    line_input: Option<Entity<InputState>>,
    menu: Option<SourceMenu>,
}

struct SourceMenu {
    position: Point<Pixels>,
    view: Entity<PopupMenu>,
    _dismiss: Subscription,
}

struct Outline {
    entries: Option<Vec<symbols::Symbol>>,
    query: Entity<InputState>,
    _query_events: Subscription,
    _load: Task<()>,
}

impl Document {
    fn dirty(&self) -> bool {
        self.value != self.saved
    }

    pub(super) fn retained(&self) -> bool {
        self.dirty() || self.saving.is_some()
    }

    fn content(&self) -> String {
        if self.crlf {
            self.value.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            self.value.to_string()
        }
    }
}

fn digest(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

fn editor_value(source: &str) -> (SharedString, bool) {
    let crlf = source.contains("\r\n")
        && source
            .match_indices('\n')
            .all(|(index, _)| source[..index].ends_with('\r'));
    (
        if crlf {
            source.replace("\r\n", "\n").into()
        } else {
            source.to_owned().into()
        },
        crlf,
    )
}

impl Shell {
    pub(super) fn active_document_id(&self) -> Option<DocumentId> {
        let Some(Route::Source(path)) = &self.files.route else {
            return None;
        };
        let project = self.snapshot.projects.get(self.project?)?;
        Some(DocumentId {
            project: project.id.clone(),
            path: path.clone(),
        })
    }

    pub(in crate::shell) fn sync_source_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(id), Some(Ok(Contents::Source(file)))) =
            (self.active_document_id(), &self.files.result)
        else {
            return;
        };
        if file.path != id.path {
            return;
        }
        let sequence = self.files.sequence;
        if let Some(document) = self.files.documents.get_mut(&id) {
            if document.sequence == sequence {
                return;
            }
            if document.retained() || digest(&file.content) == document.sha256 {
                document.sequence = sequence;
                return;
            }
        }
        if file
            .content
            .bytes()
            .filter(|byte| *byte == b'\n')
            .take(50_000)
            .count()
            == 50_000
        {
            self.files.documents.remove(&id);
            return;
        }
        let language = symbols::language(&id.path);
        let (value, crlf) = editor_value(&file.content);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .code_editor(language)
                .soft_wrap(false)
                .default_value(value.clone())
        });
        let document_id = id.clone();
        let subscription = cx.subscribe(&input, move |shell, input, event, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let Some(document) = shell.files.documents.get_mut(&document_id) else {
                return;
            };
            if document.input == input {
                document.value = input.read(cx).value();
                document.outline = None;
                cx.notify();
            }
        });
        self.files.documents.insert(
            id,
            Document {
                input,
                _subscription: subscription,
                sequence,
                language,
                sha256: digest(&file.content),
                saved: value.clone(),
                crlf,
                value,
                saving: None,
                error: None,
                outline: None,
                line_input: None,
                menu: None,
            },
        );
    }

    pub(super) fn request_source_focus(&mut self, window: &mut Window) {
        // Keep focus in the panel while the node reads the file. If the user
        // moves elsewhere before the response arrives, leave that focus alone.
        self.layout.inspector_focus.focus(window);
        self.files.focus_source_on_load = true;
    }

    pub(in crate::shell) fn reveal_source_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.files.result, Some(Ok(Contents::Source(_))))
            || (!self.files.focus_source_on_load && self.files.source_line.is_none())
        {
            return;
        }
        let focus = std::mem::take(&mut self.files.focus_source_on_load);
        let line = self.files.source_line.take();
        let Some((document, id)) = self.active_document() else {
            return;
        };
        if !self.project_keyboard_enabled() || self.text_preview_mode(&id.path).is_some() {
            return;
        }
        if focus && self.layout.inspector_focus.is_focused(window) {
            document.input.focus_handle(cx).focus(window);
        }
        let Some(line) = line else { return };
        let sequence = self.files.sequence;
        // The editor needs one layout pass before it can scroll to the cursor.
        cx.on_next_frame(window, move |shell, window, cx| {
            if shell.files.sequence != sequence
                || !(shell.desktop_inspector_open()
                    || shell.layout.inspector_fullscreen
                    || shell.layout.overlay == Some(super::Overlay::Inspector))
            {
                return;
            }
            let Some((document, _)) = shell.active_document() else {
                return;
            };
            // set_cursor_position also focuses the input.
            if !document.input.focus_handle(cx).is_focused(window) {
                return;
            }
            let last_line = document.value.bytes().filter(|byte| *byte == b'\n').count() as u32;
            let position = Position::new(line.saturating_sub(1).min(last_line), 0);
            document.input.update(cx, |input, cx| {
                input.set_cursor_position(position, window, cx);
            });
        });
    }

    pub(super) fn retained_source(&mut self) -> Option<Contents> {
        let id = self.active_document_id()?;
        let document = self
            .files
            .documents
            .get_mut(&id)
            .filter(|doc| doc.retained())?;
        document.sequence = self.files.sequence;
        Some(Contents::Source(work_client::FileContent {
            path: id.path,
            content: document.saved.to_string(),
        }))
    }

    pub(super) fn active_document(&self) -> Option<(&Document, DocumentId)> {
        let id = self.active_document_id()?;
        let document = self.files.documents.get(&id)?;
        (document.sequence == self.files.sequence).then_some((document, id))
    }

    pub(super) fn prune_source_documents(&mut self) {
        let active = self.active_document_id();
        self.files.documents.retain(|id, document| {
            if active.as_ref() != Some(id) {
                document.outline = None;
            }
            active.as_ref() == Some(id)
                || document.retained()
                || self
                    .files
                    .source_tabs
                    .get(&id.project)
                    .is_some_and(|tabs| tabs.paths.contains(&id.path))
        });
    }

    fn source_writable(&self, id: &DocumentId, cx: &gpui::App) -> bool {
        !matches!(
            cx.global::<crate::updates::Updates>().status,
            crate::updates::Status::Installing
        ) && !self.tree_file_locked(id)
            && self.node.as_ref().is_some_and(|node| {
                node.is_local() || self.file_write_capability(PROJECT_FILE_SAVE_ACTION)
            })
            && self
                .snapshot
                .projects
                .iter()
                .any(|project| project.id == id.project && !project.removed)
    }

    pub(super) fn desktop_save_document(
        &mut self,
        id: &DocumentId,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        if !self.source_writable(id, cx) {
            return Err("Current source is read-only".into());
        }
        let document = self
            .files
            .documents
            .get(id)
            .ok_or("Source editor is not ready")?;
        if !document.dirty() {
            return Ok(serde_json::json!({"status":"unchanged","path":id.path}));
        }
        self.save_active_source(id, cx);
        if let Some(doc) = self.files.documents.get(id)
            && let Some(error) = &doc.error
        {
            return Err(error.to_string());
        }
        Ok(serde_json::json!({"status":"save_requested","path":id.path}))
    }

    pub(in crate::shell) fn retained_edits(
        &self,
    ) -> impl Iterator<Item = (Edit, Option<Save>)> + '_ {
        self.files
            .documents
            .iter()
            .filter(|(_, doc)| doc.retained())
            .map(|(id, doc)| {
                (
                    Edit {
                        id: id.clone(),
                        editor: doc.input.entity_id(),
                        value: doc.value.clone(),
                        base: doc.sha256.clone(),
                    },
                    doc.saving.clone(),
                )
            })
    }

    pub(in crate::shell) fn save_for_exit(
        &mut self,
        edit: &Edit,
        cx: &mut Context<Self>,
    ) -> Option<Save> {
        let doc = self.files.documents.get(&edit.id)?;
        if doc.input.entity_id() != edit.editor
            || doc.value != edit.value
            || doc.sha256 != edit.base
        {
            return None;
        }
        self.save_active_source(&edit.id, cx);
        self.files.documents.get(&edit.id)?.saving.clone()
    }

    fn save_active_source(&mut self, id: &DocumentId, cx: &mut Context<Self>) {
        let Some(node) = self.node.as_ref().filter(|_| self.source_writable(id, cx)) else {
            return;
        };
        let Some(document) = self.files.documents.get_mut(id) else {
            return;
        };
        if !document.dirty() || document.saving.is_some() {
            return;
        }
        let content = document.content();
        if content.len() > PROJECT_TEXT_MAX_BYTES || content.contains('\0') {
            document.error = Some(
                self.preferences
                    .locale
                    .text(
                        "仅能保存 1 MiB 以内的 UTF-8 文本文件。",
                        "Only UTF-8 text files up to 1 MiB can be saved.",
                    )
                    .into(),
            );
            cx.notify();
            return;
        }
        let value = document.value.clone();
        let sha256 = digest(&content);
        let work = node.save_project_file(
            id.project.clone(),
            ProjectFileSave {
                path: id.path.clone(),
                expected_sha256: document.sha256.clone(),
                content,
            },
        );
        document.error = None;
        let id = id.clone();
        document.saving = Some(
            cx.spawn(async move |this, cx| {
                let result = work
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result.map_err(|error| error.to_string()));
                let saved = result.is_ok();
                this.update(cx, |shell, cx| {
                    let Some(document) = shell.files.documents.get_mut(&id) else {
                        return false;
                    };
                    document.saving = None;
                    match result {
                        Ok(()) => {
                            document.saved = value;
                            document.sha256 = sha256;
                        }
                        Err(error) => document.error = Some(error),
                    }
                    cx.notify();
                    saved
                })
                .unwrap_or(false)
            })
            .shared(),
        );
        cx.notify();
    }

    fn toggle_source_outline(
        &mut self,
        id: &DocumentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = self.tr(
            "按名称查找函数或变量",
            "Find functions or variables by name",
        );
        let Some(document) = self.files.documents.get_mut(id) else {
            return;
        };
        if document.outline.take().is_none() {
            let id = id.clone();
            let language = document.language;
            let text = document.value.clone();
            let work = cx
                .background_executor()
                .spawn(async move { symbols::definitions(language, &text) });
            let query = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let query_events = cx.subscribe(&query, |_, _, _: &InputEvent, cx| cx.notify());
            query.update(cx, |input, cx| input.focus(window, cx));
            document.outline = Some(Outline {
                entries: None,
                query,
                _query_events: query_events,
                _load: cx.spawn(async move |this, cx| {
                    let entries = work.await;
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(outline) = shell
                            .files
                            .documents
                            .get_mut(&id)
                            .and_then(|document| document.outline.as_mut())
                        {
                            outline.entries = Some(entries);
                            cx.notify();
                        }
                    });
                }),
            });
        }
        cx.notify();
    }

    pub(super) fn discard_source_edits(
        &mut self,
        documents: Vec<DocumentId>,
        window: &mut Window,
        cx: &mut Context<Self>,
        discard: impl FnOnce(&mut Self, Vec<DocumentId>, &mut Context<Self>) + 'static,
    ) {
        let mut dirty = Vec::new();
        for id in &documents {
            if let Some(document) = self.files.documents.get(id) {
                if document.saving.is_some() {
                    return;
                }
                if document.dirty() {
                    dirty.push(id.path.as_str());
                }
            }
        }
        if dirty.is_empty() {
            discard(self, documents, cx);
            return;
        }
        let mut details = dirty.iter().take(5).copied().collect::<Vec<_>>().join("\n");
        if dirty.len() > 5 {
            details.push_str("\n…");
        }
        let editor_focus = self
            .active_document()
            .filter(|(_, id)| documents.contains(id))
            .map(|(document, _)| document.input.focus_handle(cx));
        let answer = window.prompt(
            PromptLevel::Warning,
            self.tr("放弃未保存的修改？", "Discard unsaved changes?"),
            Some(&details),
            &[
                PromptButton::ok(self.tr("放弃修改", "Discard Changes")),
                PromptButton::cancel(self.tr("取消", "Cancel")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            let _ = this.update_in(cx, |shell, window, cx| {
                if choice == 0 {
                    if !documents.iter().any(|id| {
                        shell
                            .files
                            .documents
                            .get(id)
                            .is_some_and(|doc| doc.saving.is_some())
                    }) {
                        discard(shell, documents, cx);
                    }
                } else if let Some(focus) = editor_focus
                    && shell.project_keyboard_enabled()
                    && shell.layout.inspector_focus.contains(&focus, window)
                {
                    focus.focus(window);
                }
            });
        })
        .detach();
    }

    pub(super) fn source_editor_toolbar(&self, cx: &Context<Self>) -> Option<Div> {
        let (document, id) = self.active_document()?;
        let writable = self.source_writable(&id, cx);
        let keyboard = self.project_keyboard_enabled();
        let palette = self.palette;
        let saving = document.saving.is_some();
        let outline_id = id.clone();
        let save_id = id.clone();
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.0))
                .when(symbols::navigable(document.language), |row| {
                    row.child(
                        self.navigation_tooltip(
                            self.icon_button("file-symbols", "list", 24.0)
                                .tab_index(0)
                                .tab_stop(keyboard)
                                .when(document.outline.is_some(), |button| {
                                    button.bg(palette.hover)
                                })
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.toggle_source_outline(&outline_id, window, cx)
                                })),
                            self.tr("查找函数和变量", "Find Functions and Variables"),
                        ),
                    )
                })
                .child(
                    self.navigation_tooltip(
                        self.icon_button("reload-source", "refresh-cw", 24.0)
                            .tab_index(0)
                            .tab_stop(keyboard && !saving)
                            .when(saving, |button| button.opacity(0.5))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.discard_source_edits(
                                    vec![id.clone()],
                                    window,
                                    cx,
                                    |shell, mut documents, cx| {
                                        let target = documents.remove(0);
                                        if shell.active_document_id().as_ref() == Some(&target) {
                                            shell.files.documents.remove(&target);
                                            shell
                                                .read_project(Some(Route::Source(target.path)), cx);
                                        }
                                    },
                                );
                            })),
                        self.tr("重新从磁盘读取", "Reload from Disk"),
                    ),
                )
                .when(writable, |row| {
                    let can_save = document.dirty() && !saving;
                    let target = format!(
                        "{} / {}",
                        self.project_target_label(&save_id.project),
                        save_id.path
                    );
                    let save = self
                        .navigation_control(
                            self.button_frame("save-source").w(px(24.0)).px_0(),
                            keyboard && can_save,
                        )
                        .when(saving, |button| {
                            button
                                .cursor_default()
                                .child(self.file_loading_icon("save-source-spinner", 16.0))
                        })
                        .when(!saving, |button| {
                            button.child(crate::icons::icon(
                                "save",
                                16.0,
                                if can_save {
                                    palette.text
                                } else {
                                    palette.muted
                                },
                            ))
                        })
                        .when(!can_save && !saving, |button| {
                            button.cursor_default().opacity(0.5)
                        })
                        .when(can_save, |button| {
                            button
                                .hover(|style| style.bg(palette.hover))
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.save_active_source(&save_id, cx);
                                }))
                        });
                    row.child(self.navigation_tooltip(
                        save,
                        format!(
                            "{} · {target}",
                            if saving {
                                self.tr("保存中…", "Saving…")
                            } else {
                                self.tr("保存文件", "Save File")
                            }
                        ),
                    ))
                })
                .when(!writable, |row| {
                    row.child(self.text(self.tr("只读", "Read Only"), 11.0, palette.muted))
                }),
        )
    }

    pub(in crate::shell) fn source_find_focused(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> bool {
        self.active_document().is_some_and(|(document, _)| {
            document.input.focus_handle(cx).contains_focused(window, cx)
        })
    }

    fn open_source_line_input(
        &mut self,
        id: &DocumentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_document_id().as_ref() != Some(id) {
            return;
        }
        if let Some(document) = self.files.documents.get_mut(id) {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("1"));
            input.focus_handle(cx).focus(window);
            document.line_input = Some(input);
            cx.notify();
        }
    }

    fn finish_source_line_input(
        &mut self,
        cancel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active_document_id() else {
            return;
        };
        let Some(document) = self.files.documents.get_mut(&id) else {
            return;
        };
        if !cancel {
            let Some(line) = document
                .line_input
                .as_ref()
                .and_then(|input| input.read(cx).value().trim().parse::<u32>().ok())
                .filter(|line| *line != 0)
            else {
                return;
            };
            self.files.source_line = Some(line);
        }
        document.line_input = None;
        document.input.focus_handle(cx).focus(window);
        cx.notify();
    }

    fn source_line_input(&self, input: &Entity<InputState>, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .on_key_down(
                cx.listener(|shell, event: &gpui::KeyDownEvent, window, cx| {
                    let cancel = event.keystroke.key == "escape";
                    if cancel || event.keystroke.key == "enter" {
                        shell.finish_source_line_input(cancel, window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(self.text(self.tr("行号", "Line"), 12.0, self.palette.text))
            .child(div().w(px(72.0)).child(Input::new(input)))
            .child(
                self.button("jump-source-line", self.tr("跳转", "Go"))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.finish_source_line_input(false, window, cx);
                    })),
            )
            .child(
                self.button("cancel-source-line", self.tr("取消", "Cancel"))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.finish_source_line_input(true, window, cx);
                    })),
            )
    }

    pub(super) fn clear_source_context_menu(&mut self) {
        if let Some(id) = self.active_document_id()
            && let Some(document) = self.files.documents.get_mut(&id)
        {
            document.menu = None;
        }
    }

    fn open_source_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((document, id)) = self.active_document() else {
            return;
        };
        if !self.project_keyboard_enabled() {
            return;
        }
        let view = document.input.clone();
        let focus = view.focus_handle(cx);
        let writable = self.source_writable(&id, cx);
        let can_paste = writable
            && cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .is_some();
        let shell = cx.entity().downgrade();
        let line_target = id.clone();
        let path = id.path.clone();
        let copy = self.tr("复制", "Copy");
        let paste = self.tr("粘贴", "Paste");
        let search = self.tr("在文件中查找", "Find in File");
        let go_to = self.tr("转到指定行…", "Go to Line…");
        let copy_line = self.tr("复制路径和行号", "Copy Path and Line");
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            menu.action_context(focus)
                .item(PopupMenuItem::new(copy).action(Box::new(Copy)))
                .item(
                    PopupMenuItem::new(paste)
                        .disabled(!can_paste)
                        .action(Box::new(Paste)),
                )
                .separator()
                .item(PopupMenuItem::new(search).action(Box::new(Search)))
                .item(PopupMenuItem::new(go_to).on_click(move |_, window, cx| {
                    let shell = shell.clone();
                    let target = line_target.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = shell.update(cx, |shell, cx| {
                            shell.open_source_line_input(&target, window, cx)
                        });
                    });
                }))
                .item(PopupMenuItem::new(copy_line).on_click(move |_, _, cx| {
                    let line = view.read(cx).cursor_position().line.saturating_add(1);
                    cx.write_to_clipboard(ClipboardItem::new_string(format!("{path}:{line}")));
                }))
        });
        let target = id.clone();
        let dismiss = cx.subscribe_in(
            &menu,
            window,
            move |shell, menu, _: &DismissEvent, _, cx| {
                if let Some(document) = shell.files.documents.get_mut(&target)
                    && document
                        .menu
                        .as_ref()
                        .is_some_and(|current| current.view == *menu)
                {
                    document.menu = None;
                    cx.notify();
                }
            },
        );
        menu.focus_handle(cx).focus(window);
        if let Some(document) = self.files.documents.get_mut(&id) {
            document.menu = Some(SourceMenu {
                position,
                view: menu,
                _dismiss: dismiss,
            });
        }
        cx.notify();
    }

    pub(super) fn source_editor_body(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (document, id) = self.active_document()?;
        let writable = self.source_writable(&id, cx);
        let error = document.error.as_deref().map(|error| {
            self.tr(
                "未保存。修改已保留。",
                "Save failed. Your edits are still open.",
            )
            .to_owned()
                + " "
                + error
        });
        let palette = self.palette;
        let font = Theme::global(cx).mono_font_family.clone();
        let input = Input::new(&document.input)
            .h_full()
            .appearance(false)
            .disabled(!writable);
        Some(
            div()
                .id("sidebar-code-editor")
                .debug_selector(|| "sidebar-code-editor".into())
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .when_some(error, |body, error| {
                    body.child(self.project_note(&error, true))
                })
                .children(
                    document
                        .line_input
                        .as_ref()
                        .map(|input| self.source_line_input(input, cx)),
                )
                .children(
                    document
                        .outline
                        .as_ref()
                        .map(|outline| self.source_outline(document, &id, outline, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .font_family(font)
                        .text_color(palette.text)
                        .bg(palette.bg)
                        .on_key_down(cx.listener(
                            move |shell, event: &gpui::KeyDownEvent, window, cx| {
                                let modifiers = event.keystroke.modifiers;
                                if event.keystroke.key == "s"
                                    && super::super::primary_modifier(modifiers)
                                    && !modifiers.alt
                                    && !modifiers.shift
                                {
                                    shell.save_active_source(&id, cx);
                                    window.prevent_default();
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .capture_any_mouse_down(cx.listener(
                            |shell, event: &gpui::MouseDownEvent, window, cx| {
                                if event.button == MouseButton::Right
                                    && shell.project_keyboard_enabled()
                                {
                                    // InputState has its own context menu. Capture the event
                                    // so only the WorkrPi menu opens over this editor.
                                    cx.stop_propagation();
                                    shell.open_source_context_menu(event.position, window, cx);
                                } else if event.button == MouseButton::Left
                                    && event.click_count >= 2
                                    && !event.modifiers.modified()
                                    && shell.project_keyboard_enabled()
                                    && let Some((document, _)) = shell.active_document()
                                {
                                    let input = document.input.clone();
                                    let select_all = event.click_count >= 3;
                                    window.defer(cx, move |window, cx| {
                                        if !input.focus_handle(cx).is_focused(window) {
                                            return;
                                        }
                                        if select_all {
                                            window.dispatch_action(
                                                Box::new(gpui_component::input::SelectAll),
                                                cx,
                                            );
                                        } else {
                                            input.update(cx, |input, cx| {
                                                let line = input.cursor_position().line;
                                                input.set_cursor_position(
                                                    Position::new(line, 0),
                                                    window,
                                                    cx,
                                                );
                                            });
                                            window.dispatch_action(
                                                Box::new(gpui_component::input::SelectToEndOfLine),
                                                cx,
                                            );
                                        }
                                    });
                                }
                            },
                        ))
                        .child(input),
                )
                .children(document.menu.as_ref().map(|menu| {
                    deferred(
                        anchored()
                            .position(menu.position)
                            .snap_to_window_with_margin(px(8.0))
                            .anchor(Corner::TopLeft)
                            .child(div().occlude().child(menu.view.clone())),
                    )
                    .with_priority(1)
                }))
                .into_any_element(),
        )
    }

    fn source_outline(
        &self,
        document: &Document,
        id: &DocumentId,
        outline: &Outline,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(entries) = &outline.entries else {
            return self.project_note(self.tr("正在查找符号…", "Finding symbols…"), false);
        };
        if entries.is_empty() {
            return self.project_note(
                self.tr(
                    "当前文件没有可导航的符号。",
                    "No navigable symbols in this file.",
                ),
                false,
            );
        }
        let palette = self.palette;
        let query = outline.query.read(cx).value().trim().to_lowercase();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(Input::new(&outline.query))
            .child(
                div()
                    .id("sidebar-code-outline")
                    .flex_none()
                    .max_h(px(158.0))
                    .overflow_y_scroll()
                    .border_b_1()
                    .border_color(palette.line)
                    .bg(palette.subtle)
                    .children(
                        entries
                            .iter()
                            .enumerate()
                            .filter(|(_, symbol)| {
                                query.is_empty() || symbol.name.to_lowercase().contains(&query)
                            })
                            .map(|(index, symbol)| {
                                let input = document.input.clone();
                                let id = id.clone();
                                let position = symbol.position;
                                self.button(("source-symbol", index), "")
                                    .w_full()
                                    .h(px(25.0))
                                    .px_2()
                                    .gap_2()
                                    .justify_start()
                                    .child(
                                        self.text(symbol.name.clone(), 12.0, palette.text)
                                            .min_w_0()
                                            .truncate(),
                                    )
                                    .child(
                                        self.text(
                                            format!(
                                                "{} · {}",
                                                if symbol.variable {
                                                    self.tr("变量", "Variable")
                                                } else {
                                                    self.tr("函数", "Function")
                                                },
                                                position.line + 1
                                            ),
                                            11.0,
                                            palette.muted,
                                        )
                                        .flex_none(),
                                    )
                                    .tab_index(0)
                                    .tab_stop(self.project_keyboard_enabled())
                                    .on_click(cx.listener(move |shell, _, window, cx| {
                                        if let Some(document) = shell.files.documents.get_mut(&id) {
                                            document.outline = None;
                                        }
                                        input.update(cx, |input, cx| {
                                            input.set_cursor_position(position, window, cx)
                                        });
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn source_editor_text(&self) -> Option<SharedString> {
        let (document, _) = self.active_document()?;
        Some(if document.crlf {
            document.content().into()
        } else {
            document.value.clone()
        })
    }

    pub(super) fn source_tab_dirty(&self, id: &DocumentId) -> bool {
        self.files.documents.get(id).is_some_and(Document::dirty)
    }
}

#[cfg(test)]
mod exit_tests {
    use super::*;

    #[test]
    fn approval_covers_only_the_same_editor_contents_and_disk_version() {
        let edit = Edit {
            id: DocumentId {
                project: "p".into(),
                path: "src/lib.rs".into(),
            },
            editor: gpui::EntityId::from(1),
            value: "one".into(),
            base: digest("saved"),
        };
        let mut next = edit.clone();
        next.editor = gpui::EntityId::from(2);
        assert!(next != edit);
        next = edit.clone();
        next.value = "other".into();
        assert!(next != edit);
        next = edit.clone();
        next.base = digest("new base");
        assert!(next != edit);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn sidebar_editor_shortcuts(cx: &mut gpui::TestAppContext) {
    use crate::{
        Workbench,
        data::{Node, Snapshot},
    };
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::updates::Updates::initialize(vec![], cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            Shell::new(
                Snapshot::fixture().column_catalog(),
                Some(Node::column_test_node()),
                window.appearance(),
                cx,
            )
        });
        crate::prepare_node_view(&view, window, cx, false);
        Workbench::root(view, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1600.), px(900.)));
    cx.run_until_parked();
    let view = cx.update(|window, cx| {
        Workbench::from_window(window, cx)
            .unwrap()
            .read(cx)
            .active()
    });
    let source = "let a = 1;\n// 中文";
    cx.update(|window, cx| {
        view.update(cx, |shell, cx| {
            shell.project = Some(0);
            shell.files.file_write_capabilities = Some(
                serde_json::from_value(serde_json::json!({
                    "protocol": "test", "supportedActions": [PROJECT_FILE_SAVE_ACTION]
                }))
                .unwrap(),
            );
            let project = shell.snapshot.projects[0].id.clone();
            shell.open_tool_source(&project, "test.rs", None, window, cx);
            shell.files.pending = None;
            shell.files.result = Some(Ok(Contents::Source(work_client::FileContent {
                path: "test.rs".into(),
                content: source.into(),
            })));
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("secondary-a secondary-c");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(source)
        )
    });
    let text = |cx: &gpui::App| view.read(cx).source_editor_text().unwrap();
    cx.simulate_keystrokes("secondary-x");
    cx.update(|_, cx| assert_eq!(text(cx).as_ref(), ""));
    cx.simulate_keystrokes("secondary-z");
    cx.update(|_, cx| assert_eq!(text(cx).as_ref(), source));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-y"
    });
    cx.update(|_, cx| assert_eq!(text(cx).as_ref(), ""));
    cx.simulate_keystrokes("secondary-v");
    cx.update(|_, cx| assert_eq!(text(cx).as_ref(), source));

    // A slow file read must not take focus back from the composer.
    cx.update(|window, cx| {
        view.update(cx, |shell, cx| {
            shell.open_source("other.rs", window, cx);
            shell.files.pending = None;
            shell.focus_composer(window);
            shell.files.file_write_capabilities = None;
            shell.files.result = Some(Ok(Contents::Source(work_client::FileContent {
                path: "other.rs".into(),
                content: "read only".into(),
            })));
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| assert!(view.read(cx).composer.inputs.focus.is_focused(window)));

    // After clicking into a read-only file, copy works but edits stay blocked.
    let bounds = cx.debug_bounds("sidebar-code-editor").unwrap();
    cx.simulate_click(bounds.center(), Default::default());
    cx.simulate_keystrokes("secondary-a secondary-v secondary-x secondary-c");
    cx.update(|_, cx| {
        assert_eq!(text(cx).as_ref(), "read only");
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("read only")
        );
    });

    // Clicking back into the conversation must route ordinary text to its draft.
    let bounds = cx.update(|_, cx| view.read(cx).test_composer_bounds());
    cx.simulate_click(bounds.center(), Default::default());
    cx.simulate_keystrokes("x 3");
    cx.update(|window, cx| {
        let shell = view.read(cx);
        assert!(shell.composer.inputs.focus.is_focused(window));
        assert_eq!(
            shell.drafts.get(&shell.draft_key()).unwrap().input.text,
            "x3"
        );
        assert_eq!(text(cx).as_ref(), "read only");
    });
}
