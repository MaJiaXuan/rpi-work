//! Provider-local selection and draft-only changes to model capabilities.
use super::super::cards::MODEL_PAGE;
use super::*;

#[derive(Default)]
pub(super) struct Batch {
    selected: BTreeSet<usize>,
    reasoning: Option<bool>,
}

impl Panel {
    pub(super) fn locate_model(&mut self, provider: &str, index: usize) {
        self.model_filters.remove(provider);
        self.model_pages
            .insert(provider.to_owned(), index / MODEL_PAGE);
        if let Some(input) = self.search_input_mut(ProviderSearch::Configured) {
            input.clear();
        }
        self.modal_scroll.set_offset(gpui::point(px(0.), px(0.)));
    }
}

impl Batch {
    fn apply(
        &self,
        models: &mut [ProviderModel],
        context: &str,
        output: &str,
    ) -> Result<(), &'static str> {
        let context = token_count(context)?;
        let output = token_count(output)?;
        // Check every row first. A bad limit must not partially update the draft.
        for (i, m) in models.iter().enumerate() {
            if self.selected.contains(&i)
                && context
                    .or(m.context_window)
                    .zip(output.or(m.max_tokens))
                    .is_some_and(|(c, o)| o > c)
            {
                return Err("最大输出 Token 不能超过上下文窗口。");
            }
        }
        for (i, m) in models.iter_mut().enumerate() {
            if self.selected.contains(&i) {
                m.context_window = context.or(m.context_window);
                m.max_tokens = output.or(m.max_tokens);
                m.reasoning = self.reasoning.or(m.reasoning);
            }
        }
        Ok(())
    }
}

impl Shell {
    pub(in crate::shell::provider_settings) fn leave_model_batch(
        &mut self,
        apply: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.provider_settings;
        let (Some(Editor::Definition(draft)), Some(inputs)) =
            (&mut panel.definition, &panel.definition_inputs)
        else {
            return;
        };
        let Some(batch) = &draft.batch else { return };
        if apply {
            let context = &inputs[Field::ContextWindow as usize].buffer;
            let output = &inputs[Field::MaxTokens as usize].buffer;
            if !context.is_committed() || !output.is_committed() || batch.selected.is_empty() {
                return;
            }
            if let Err(e) = batch.apply(&mut draft.value.models, &context.text, &output.text) {
                draft.error = Some(e);
                cx.notify();
                return;
            }
        }
        draft.batch = None;
        draft.error = None;
        self.focus_provider_modal(window, cx);
        cx.notify();
    }

    pub(super) fn configured_model_list(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let p = &draft.value.id;
        let query = self
            .provider_settings
            .search_query(ProviderSearch::Configured);
        let models = self.filtered_models(p, &draft.value.models, &query);
        let count = models.len();
        let page = self.provider_settings.model_page(p, count);
        let current = self
            .composer
            .config
            .displayed_observation()
            .filter(|o| o.runtime.provider.as_ref() == Some(p))
            .and_then(|o| o.runtime.model_id.as_deref());
        let controls = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .justify_between()
            .child(self.model_filter_bar(p, draft.value.models.len(), cx))
            .when_some(draft.batch.as_ref(), |bar, batch| {
                let matches: Vec<_> = models.iter().map(|(i, _)| *i).collect();
                let all = matches.iter().all(|i| batch.selected.contains(i));
                bar.when(!matches.is_empty(), |bar| {
                    bar.child(
                        self.provider_button(
                            "batch-select-filtered",
                            if all {
                                self.tr("取消全选", "Clear results")
                            } else {
                                self.tr("全选匹配项", "Select matches")
                            },
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if let Some(batch) = shell
                                .provider_settings
                                .definition_draft()
                                .and_then(|d| d.batch.as_mut())
                            {
                                for i in &matches {
                                    if all {
                                        batch.selected.remove(i);
                                    } else {
                                        batch.selected.insert(*i);
                                    }
                                }
                                cx.notify();
                            }
                        })),
                    )
                })
            })
            .when(draft.batch.is_none() && draft.probe.is_none(), |bar| {
                bar.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            self.provider_button("batch-models", self.tr("批量修改", "Batch edit"))
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    if !shell.commit_provider_fields() {
                                        cx.notify();
                                        return;
                                    }
                                    let panel = &mut shell.provider_settings;
                                    if let Some(draft) = panel.definition_draft() {
                                        draft.batch = Some(Batch::default());
                                        for field in [Field::ContextWindow, Field::MaxTokens] {
                                            panel.definition_input_mut(field).set_value("");
                                        }
                                        panel.modal_scroll.set_offset(gpui::point(px(0.), px(0.)));
                                        shell.focus_provider_modal(window, cx);
                                        cx.notify();
                                    }
                                })),
                        )
                        .when(draft.model_count() < MAX_MODELS, |actions| {
                            actions.child(self.add_model_button(cx))
                        }),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(self.provider_focus_region("model-list-controls", controls, cx))
            .child(self.provider_search(ProviderSearch::Configured, cx))
            .when(count == 0, |body| {
                body.child(self.text(
                    self.tr("没有匹配的模型。", "No matching models."),
                    12.,
                    self.palette.muted,
                ))
            })
            .children(
                models
                    .into_iter()
                    .skip(page * MODEL_PAGE)
                    .take(MODEL_PAGE)
                    .map(|(index, m)| {
                        let mut row = div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap_1()
                            .border_t_1()
                            .border_color(self.palette.line);
                        if let Some(batch) = &draft.batch {
                            let selected = batch.selected.contains(&index);
                            row = row.child(
                                self.button(("batch-model", index), "")
                                    .flex_1()
                                    .min_w_0()
                                    .h_auto()
                                    .min_h(px(44.))
                                    .justify_start()
                                    .gap_2()
                                    .tab_index(0)
                                    .focus(|b| b.bg(self.palette.hover))
                                    .child(self.text(
                                        if selected { "☑" } else { "☐" },
                                        16.,
                                        self.palette.text,
                                    ))
                                    .child(self.provider_model_identity(m))
                                    .on_click(cx.listener(move |shell, _, _, cx| {
                                        if let Some(batch) = shell
                                            .provider_settings
                                            .definition_draft()
                                            .and_then(|d| d.batch.as_mut())
                                        {
                                            if !batch.selected.remove(&index) {
                                                batch.selected.insert(index);
                                            }
                                            cx.notify();
                                        }
                                    })),
                            );
                        } else {
                            row = row.child(self.provider_edit_model_row(index, m, cx).flex_1());
                            if index < draft.saved_models {
                                if self.default_model_for(p) == Some(m.id.as_str()) {
                                    row = row.child(self.text(
                                        self.tr("全局默认", "Global default"),
                                        11.,
                                        self.palette.muted,
                                    ));
                                }
                                row = row.child(self.favorite_button(p, &m.id, index, cx));
                                if current == Some(m.id.as_str()) {
                                    row = row.child(self.text(
                                        self.tr("使用中", "In use"),
                                        12.,
                                        self.palette.success,
                                    ));
                                } else if self.session.is_some() {
                                    row = row.child(self.model_switch_button(p, &m.id, index, cx));
                                }
                            }
                        }
                        self.provider_focus_region(("configured-row", index), row, cx)
                    }),
            )
            .when(count > MODEL_PAGE, |body| {
                body.child(self.provider_focus_region(
                    "configured-pagination",
                    self.model_pager(p, count, cx),
                    cx,
                ))
            })
    }

    pub(super) fn model_batch_form(
        &self,
        body: Div,
        draft: &Draft,
        batch: &Batch,
        cx: &mut Context<Self>,
    ) -> Div {
        let controls = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .child(self.text(self.tr("推理能力", "Reasoning"), 13., self.palette.text))
            .children(
                [
                    (None, self.tr("保持原值", "Keep existing")),
                    (Some(true), self.tr("开启", "On")),
                    (Some(false), self.tr("关闭", "Off")),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (value, label))| {
                    self.setting_choice(("batch-reasoning", i), label, batch.reasoning == value)
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if let Some(batch) = shell
                                .provider_settings
                                .definition_draft()
                                .and_then(|d| d.batch.as_mut())
                            {
                                batch.reasoning = value;
                                cx.notify();
                            }
                        }))
                }),
            );
        body.child(self.text(
            format!(
                "{} · {} · {} {}",
                self.tr("批量修改", "Batch edit"),
                draft.value.id,
                batch.selected.len(),
                self.tr("个模型已选", "models selected")
            ),
            15.,
            self.palette.text,
        ))
        .child(self.text(
            self.tr(
                "留空保留原值。完成批量修改后，请在供应商表单保存更改。",
                "Blank limits stay unchanged. Finish the batch edit, then save the provider form.",
            ),
            12.,
            self.palette.muted,
        ))
        .child(self.provider_focus_region("batch-reasoning-region", controls, cx))
        .child(self.provider_field(draft, Field::ContextWindow, true, cx))
        .child(self.provider_field(draft, Field::MaxTokens, true, cx))
        .child(self.configured_model_list(draft, cx))
    }

    pub(super) fn model_batch_footer(&self, batch: &Batch, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                self.provider_button("batch-cancel", self.tr("取消批量修改", "Cancel batch"))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.leave_model_batch(false, window, cx)
                    })),
            )
            .child(
                self.provider_button("batch-apply", self.tr("完成批量修改", "Finish batch"))
                    .when(batch.selected.is_empty(), |b| {
                        b.opacity(0.5).tab_stop(false)
                    })
                    .when(!batch.selected.is_empty(), |b| {
                        b.on_click(cx.listener(|shell, _, window, cx| {
                            shell.leave_model_batch(true, window, cx)
                        }))
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_preserves_unselected_rows_and_checks_all_before_writing() {
        let mut models: Vec<_> = (0..12).map(|i| new_model(i.to_string())).collect();
        models[11].context_window = Some(256);
        let batch = Batch {
            selected: BTreeSet::from([0, 11]),
            reasoning: Some(true),
        };
        let before = models.clone();
        assert!(batch.apply(&mut models, "", "512").is_err());
        assert_eq!(models, before);
        batch.apply(&mut models, "1024", "512").unwrap();
        assert_eq!(models[1..11], before[1..11]);
        for i in [0, 11] {
            assert_eq!(models[i].reasoning, Some(true));
            assert_eq!(models[i].max_tokens, Some(512));
            assert_eq!(models[i].context_window, Some(1024));
        }
    }
}
