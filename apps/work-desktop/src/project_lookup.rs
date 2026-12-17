//! Project search and file-scoped Git history in the original inspector.

use std::{sync::Arc, time::Duration};

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, Focusable, Subscription, Task, Window, div,
    prelude::*, px,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    menu::{PopupMenu, PopupMenuItem},
};
use work_client::Diff;
use work_core::api::{ProjectSearchMode, ProjectSearchQuery};

use super::{Contents, Route, Shell, Tab};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    origin: String,
    node: Option<String>,
    pub(super) project: String,
}

pub(super) struct Search {
    pub(super) scope: Scope,
    directory: String,
    mode: ProjectSearchMode,
    input: Entity<InputState>,
    _subscription: Subscription,
    debounce: Option<Task<()>>,
}

pub(super) struct History {
    pub(super) scope: Scope,
    path: String,
    selection: Option<String>,
    patch: Option<Result<Arc<Diff>, String>>,
    request: Option<Task<()>>,
}

impl Shell {
    pub(in crate::shell) fn project_lookup_available(&self, _: &Window) -> bool {
        self.project_lookup_scope().is_some()
    }

    pub(super) fn project_lookup_scope(&self) -> Option<Scope> {
        self.node.as_ref()?;
        let project = self
            .snapshot
            .projects
            .get(self.project?)
            .filter(|item| !item.removed)?;
        Some(Scope {
            origin: self.snapshot.node.clone(),
            node: self.snapshot.node_id.clone(),
            project: project.id.clone(),
        })
    }

    pub(in crate::shell) fn open_project_search(
        &mut self,
        mode: ProjectSearchMode,
        directory: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self.project_lookup_scope() else {
            return;
        };
        let placeholder = match mode {
            ProjectSearchMode::FileName => {
                self.tr("文件名或相对路径", "File name or relative path")
            }
            ProjectSearchMode::Text => self.tr("查找文本", "Find text"),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe_in(&input, window, |shell, input, event, window, cx| {
            let active = shell
                .files
                .search
                .as_ref()
                .is_some_and(|search| search.input == *input && shell.files.tab == Tab::Search);
            if !active {
                return;
            }
            match event {
                InputEvent::Change => shell.schedule_project_search(cx),
                InputEvent::PressEnter { .. } => shell.select_first_project_hit(window, cx),
                _ => {}
            }
        });
        self.reveal_inspector(window);
        self.show_project_tab(Tab::Search, cx);
        self.read_project(None, cx);
        self.files.search = Some(Search {
            scope,
            directory,
            mode,
            input: input.clone(),
            _subscription: subscription,
            debounce: None,
        });
        input.focus_handle(cx).focus(window);
        cx.notify();
    }

    pub(super) fn reset_project_lookup(&mut self) {
        let scope = self.project_lookup_scope();
        if self
            .files
            .search
            .as_ref()
            .is_some_and(|search| Some(&search.scope) != scope.as_ref())
        {
            self.files.search = None;
            if self.files.tab == Tab::Search {
                self.files.tab = Tab::Files;
            }
        }
        if self
            .files
            .history
            .as_ref()
            .is_some_and(|history| Some(&history.scope) != scope.as_ref())
        {
            self.files.history = None;
            if self.files.tab == Tab::FileHistory {
                self.files.tab = Tab::Files;
            }
        }
    }

    fn current_search_query(&self, cx: &Context<Self>) -> Option<ProjectSearchQuery> {
        let search = self.files.search.as_ref().filter(|search| {
            self.files.tab == Tab::Search
                && self.project_lookup_scope().as_ref() == Some(&search.scope)
        })?;
        let query = search.input.read(cx).value().to_string();
        let query = match search.mode {
            ProjectSearchMode::FileName => query.trim(),
            ProjectSearchMode::Text => &query,
        };
        (!query.is_empty()).then(|| ProjectSearchQuery {
            mode: search.mode,
            directory: search.directory.clone(),
            query: query.into(),
        })
    }

    fn schedule_project_search(&mut self, cx: &mut Context<Self>) {
        let query = self.current_search_query(cx);
        self.read_project(None, cx);
        let Some(search) = self.files.search.as_mut() else {
            return;
        };
        search.debounce = query.map(|query| {
            let delay = cx.background_executor().timer(Duration::from_millis(240));
            cx.spawn(async move |this, cx| {
                delay.await;
                let _ = this.update(cx, |shell, cx| {
                    if shell.current_search_query(cx).as_ref() == Some(&query) {
                        shell.read_project(Some(Route::Search(query)), cx);
                    }
                });
            })
        });
    }

    fn recent_search_files(&self, search: &Search) -> &[String] {
        self.files
            .source_tabs
            .get(&search.scope.project)
            .map_or(&[], |tabs| tabs.recent.as_slice())
    }

    fn select_first_project_hit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.current_search_query(cx) else {
            if let Some(search) = self
                .files
                .search
                .as_ref()
                .filter(|search| search.mode == ProjectSearchMode::FileName)
                && let Some(path) = self.recent_search_files(search).first().cloned()
            {
                let project = search.scope.project.clone();
                self.open_tool_source(&project, &path, None, window, cx);
            }
            return;
        };
        if !matches!(&self.files.route, Some(Route::Search(current)) if *current == query) {
            if let Some(search) = self.files.search.as_mut() {
                search.debounce = None;
            }
            self.read_project(Some(Route::Search(query)), cx);
            return;
        }
        let Some(Ok(Contents::Search(results))) = self.files.result.as_ref() else {
            return;
        };
        let Some(hit) = results.hits.first().cloned() else {
            return;
        };
        let project = self
            .files
            .search
            .as_ref()
            .map(|search| search.scope.project.clone());
        if let Some(project) = project {
            self.open_tool_source(&project, &hit.path, hit.line, window, cx);
        }
    }

    pub(super) fn project_search_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(search) = self.files.search.as_ref() else {
            return div().into_any_element();
        };
        let title = match search.mode {
            ProjectSearchMode::FileName => self.tr("快速打开文件", "Quick Open File"),
            ProjectSearchMode::Text => self.tr("在项目中查找", "Find in Project"),
        };
        let current_query = self.current_search_query(cx);
        let mut results = div().flex().flex_col().gap_1();
        match (current_query, self.files.result.as_ref()) {
            (None, _)
                if search.mode == ProjectSearchMode::FileName
                    && !self.recent_search_files(search).is_empty() =>
            {
                results = results.child(self.text(
                    self.tr("最近打开", "Recently Opened"),
                    12.0,
                    self.palette.muted,
                ));
                for (index, path) in self.recent_search_files(search).iter().enumerate() {
                    let project = search.scope.project.clone();
                    let path = path.clone();
                    results = results.child(
                        self.navigation_control(
                            self.button(("recent-source", index), ""),
                            self.project_keyboard_enabled(),
                        )
                        .justify_start()
                        .child(
                            self.text(path.clone(), 12.0, self.palette.text)
                                .min_w_0()
                                .truncate(),
                        )
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                shell.open_tool_source(&project, &path, None, window, cx);
                            },
                        )),
                    );
                }
            }
            (None, _) => {
                results = results.child(self.project_note(
                    self.tr("输入搜索词查看结果。", "Type a query to see results."),
                    false,
                ))
            }
            (_, Some(Err(error))) => results = results.child(self.project_note(error, true)),
            (_, Some(Ok(Contents::Search(found)))) => {
                if found.hits.is_empty() {
                    results = results
                        .child(self.project_note(self.tr("没有匹配结果。", "No matches."), false));
                }
                let sequence = self.files.sequence;
                for (index, hit) in found.hits.iter().enumerate() {
                    let target = hit.clone();
                    let scope = search.scope.clone();
                    let location = hit
                        .line
                        .map_or_else(|| hit.path.clone(), |line| format!("{}:{line}", hit.path));
                    let body = div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(self.text(location, 12.0, self.palette.text).truncate())
                        .when(!hit.preview.is_empty(), |body| {
                            body.child(
                                self.text(hit.preview.clone(), 11.0, self.palette.muted)
                                    .truncate(),
                            )
                        });
                    results = results.child(
                        self.navigation_control(
                            self.button(("project-search-hit", index), ""),
                            self.project_keyboard_enabled(),
                        )
                        .justify_start()
                        .h(px(if hit.line.is_some() { 43.0 } else { 29.0 }))
                        .child(body)
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                if shell.files.sequence == sequence
                                    && shell.project_lookup_scope().as_ref() == Some(&scope)
                                {
                                    shell.open_tool_source(
                                        &scope.project,
                                        &target.path,
                                        target.line,
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )),
                    );
                }
                if found.truncated {
                    results = results.child(self.project_note(
                        self.tr(
                            "结果达到搜索上限，可缩小搜索范围。",
                            "The search reached its limit. Narrow the query or folder.",
                        ),
                        false,
                    ));
                }
            }
            _ => {
                results =
                    results.child(self.project_note(self.tr("正在查找…", "Searching…"), false))
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .child(self.text(title, 14.0, self.palette.text))
            .when(!search.directory.is_empty(), |pane| {
                pane.child(self.text(search.directory.clone(), 12.0, self.palette.muted))
            })
            .child(Input::new(&search.input))
            .child(
                div()
                    .id("project-search-results")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .child(results),
            )
            .into_any_element()
    }

    pub(super) fn project_history_menu(
        &self,
        mut menu: PopupMenu,
        path: &str,
        shell: gpui::WeakEntity<Self>,
    ) -> PopupMenu {
        let Some(scope) = self.project_lookup_scope() else {
            return menu;
        };
        for (compare, label) in [
            (false, self.tr("查看文件历史", "Show File History")),
            (true, self.tr("与上次提交比较", "Compare with Last Commit")),
        ] {
            let target = path.to_owned();
            let scope = scope.clone();
            let shell = shell.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let shell = shell.clone();
                let scope = scope.clone();
                let path = target.clone();
                window.defer(cx, move |window, cx| {
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.project_lookup_scope().as_ref() == Some(&scope) {
                            shell.open_file_history(path, compare, window, cx);
                        }
                    });
                });
            }));
        }
        menu
    }

    pub(in crate::shell) fn open_file_history(
        &mut self,
        path: String,
        compare: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self.project_lookup_scope() else {
            return;
        };
        self.reveal_inspector(window);
        self.show_project_tab(Tab::FileHistory, cx);
        self.files.history = Some(History {
            scope,
            path: path.clone(),
            selection: None,
            patch: None,
            request: None,
        });
        self.read_project(Some(Route::FileHistory(path)), cx);
        if compare {
            self.read_file_history_patch(None, cx);
        }
    }

    fn read_file_history_patch(&mut self, revision: Option<String>, cx: &mut Context<Self>) {
        let (Some(scope), Some(node), Some(history)) = (
            self.project_lookup_scope(),
            self.node.as_ref(),
            self.files.history.as_mut(),
        ) else {
            return;
        };
        if scope != history.scope || self.files.tab != Tab::FileHistory {
            return;
        }
        history.selection = revision.clone();
        history.patch = None;
        let path = history.path.clone();
        let read = node.read_project(
            scope.project.clone(),
            Route::HistoryPatch {
                path: path.clone(),
                revision: revision.clone(),
            },
        );
        let sequence = self.files.sequence;
        history.request = Some(cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(Ok(Contents::Diff(diff))) => Ok(diff),
                Ok(Ok(_)) => Err("Unexpected Git response".into()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |shell, cx| {
                if shell.files.sequence == sequence
                    && shell.project_lookup_scope().as_ref() == Some(&scope)
                    && let Some(history) = shell.files.history.as_mut()
                    && history.path == path
                    && history.selection == revision
                {
                    history.request = None;
                    history.patch = Some(result);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn file_history_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(history) = self.files.history.as_ref() else {
            return div().into_any_element();
        };
        let loading = history.request.is_some();
        let compare = self.tr("与上次提交比较", "Compare with Last Commit");
        let mut entries = div().flex().flex_col().gap_1();
        match self.files.result.as_ref() {
            Some(Ok(Contents::FileHistory(result))) => {
                if result.entries.is_empty() {
                    entries = entries.child(self.project_note(
                        self.tr("此文件还没有提交记录。", "This file has no commits."),
                        false,
                    ));
                }
                for entry in &result.entries {
                    let commit = &entry.commit;
                    let revision = commit.id.clone();
                    let label = format!(
                        "{} · {} · {}",
                        commit.id.chars().take(8).collect::<String>(),
                        commit.author,
                        commit.date
                    );
                    entries = entries.child(
                        self.navigation_control(
                            self.button(
                                gpui::SharedString::from(format!("file-history-commit:{revision}")),
                                "",
                            ),
                            self.project_keyboard_enabled() && !loading,
                        )
                        .justify_start()
                        .h(px(41.0))
                        .when(history.selection.as_ref() == Some(&revision), |button| {
                            button.bg(self.palette.subtle)
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    self.text(commit.subject.clone(), 12.0, self.palette.text)
                                        .truncate(),
                                )
                                .child(self.text(label, 11.0, self.palette.muted).truncate()),
                        )
                        .when(!loading, |button| {
                            button.on_click(cx.listener(move |shell, _, _, cx| {
                                shell.read_file_history_patch(Some(revision.clone()), cx)
                            }))
                        }),
                    );
                }
                if result.truncated {
                    entries = entries.child(self.project_note(
                        self.tr(
                            "显示最近 50 条提交。",
                            "Showing the 50 most recent commits.",
                        ),
                        false,
                    ));
                }
            }
            Some(Err(error)) => entries = entries.child(self.project_note(error, true)),
            _ => {
                entries = entries.child(
                    self.project_note(self.tr("正在读取文件历史…", "Loading file history…"), false),
                )
            }
        }
        let patch = match history.patch.as_ref() {
            Some(Ok(diff)) if diff.patch.is_empty() => self.project_note(
                self.tr(
                    "此范围没有差异。",
                    "There are no differences in this range.",
                ),
                false,
            ),
            Some(Ok(diff)) => {
                let patch = Arc::clone(diff);
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_1()
                    .child(
                        div().flex().justify_end().child(
                            self.project_toolbar_button(
                                "copy-historical-patch",
                                "copy",
                                self.tr("复制补丁", "Copy Patch"),
                                true,
                            )
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    patch.patch.clone(),
                                ))
                            }),
                        ),
                    )
                    .child(
                        self.source_viewport(self.source_body("history.diff", &diff.patch), true),
                    )
                    .into_any_element()
            }
            Some(Err(error)) => self.project_note(error, true),
            None if loading => self.project_note(self.tr("正在读取差异…", "Loading diff…"), false),
            None => div().into_any_element(),
        };
        div()
            .id("project-file-history")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        self.text(history.path.clone(), 13.0, self.palette.text)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        self.project_toolbar_button(
                            "compare-last-file-commit",
                            "diff",
                            compare,
                            !loading,
                        )
                        .when(!loading, |button| {
                            button.on_click(cx.listener(|shell, _, _, cx| {
                                shell.read_file_history_patch(None, cx);
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .id("file-history-commits")
                    .flex_none()
                    .max_h(px(220.0))
                    .overflow_y_scroll()
                    .child(entries),
            )
            .child(patch)
            .into_any_element()
    }
}
