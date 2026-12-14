//! Native confirmation is bound to a particular mounted project panel. The
//! session service never accepts project paths or session IDs from JavaScript.
use super::{Document, Shell};
use crate::data::project_session::ProjectSession;
use gpui::{AsyncWindowContext, PromptButton, PromptLevel, WeakEntity};
use serde_json::{Value, json};
use std::sync::Arc;
use work_plugin_api::UiScope;

#[derive(PartialEq, Clone)]
pub(super) struct ProjectPanel {
    plugin: String,
    pub(super) digest: String,
    revision: u64,
    project: String,
    root: String,
}

pub(super) fn binding(shell: &Shell) -> Result<ProjectPanel, String> {
    let doc = shell
        .plugin_ui
        .inspector_document
        .as_ref()
        .ok_or("面板已关闭。")?;
    let Some(Ok(Some(Document::Interactive(panel)))) = &doc.result else {
        return Err("面板不可用。".into());
    };
    let surface = &doc.surface;
    if surface.binding.scope != UiScope::Project
        || shell.plugin_binding(UiScope::Project).as_ref() != Some(&surface.binding)
        || !shell.node.as_ref().is_some_and(|node| node.is_local())
    {
        return Err("请打开本机项目面板。".into());
    }
    let project = shell
        .project
        .and_then(|i| shell.snapshot.projects.get(i))
        .filter(|p| !p.removed)
        .ok_or("项目不可用。")?;
    Ok(ProjectPanel {
        plugin: surface.key.plugin.clone(),
        digest: panel.sha256.clone(),
        revision: shell.desktop_plugins.archives.revision,
        project: project.id.clone(),
        root: project.path.clone(),
    })
}

pub(super) async fn confirm(
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncWindowContext,
    token: &Arc<()>,
    args: Value,
    navigation: Option<u64>,
) -> Result<(Value, u64), String> {
    let request = ProjectSession::parse(args)?;
    #[cfg(feature = "agent-flow-preview")]
    let link = request.link();
    let (send, receive) = tokio::sync::oneshot::channel();
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| -> Result<(), String> {
            if !shell.live_inspector(token, window) || navigation != Some(shell.navigation_revision)
            {
                return Err("当前页面已改变。".into());
            }
            let owner = binding(shell)?;
            let detail = request.review(&owner.plugin, &owner.root);
            let answer = window.prompt(
                PromptLevel::Warning,
                "允许插件打开项目会话？",
                Some(&detail),
                &[PromptButton::ok("打开对话"), PromptButton::cancel("取消")],
                cx,
            );
            let token = token.clone();
            cx.spawn_in(window, async move |shell, cx| {
                let result = async {
                    if answer.await != Ok(0) {
                        return Err("已取消打开会话。".to_string());
                    }
                    let check = owner.clone();
                    let _grant = cx
                        .background_executor()
                        .spawn(async move {
                            work_host::plugins::Store::admit_inspector_call(
                                check.revision,
                                &check.plugin,
                                &check.digest,
                                "desktop.openProjectSession",
                            )
                        })
                        .await?;
                    let job = cx
                        .update(|_, cx| {
                            shell.update(cx, |shell, _| -> Result<_, String> {
                                // The native sheet can temporarily suspend the web view.
                                if navigation != Some(shell.navigation_revision)
                                    || binding(shell)? != owner
                                    || !shell.plugin_ui.inspector_document.as_ref().is_some_and(
                                        |d| {
                                            Arc::ptr_eq(&d.request, &token)
                                                && shell.plugin_ui.inspector.as_ref()
                                                    == Some(&d.surface)
                                        },
                                    )
                                {
                                    return Err("项目或面板已改变，未执行。".into());
                                }
                                Ok(shell
                                    .node
                                    .as_ref()
                                    .ok_or("节点不可用。")?
                                    .open_project_session(
                                        owner.plugin.clone(),
                                        owner.project.clone(),
                                        owner.root.clone(),
                                        request,
                                    ))
                            })
                        })
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())??;
                    let (item, text) = job.await.map_err(|e| e.to_string())??;
                    cx.update(|window, cx| {
                        shell.update(cx, |shell, cx| {
                            if navigation != Some(shell.navigation_revision)
                                || !shell.live_inspector(&token, window)
                                || binding(shell)? != owner
                                || item.project_id != owner.project
                                || !item.visible()
                            {
                                return Err("页面已切换，未写入项目草稿。".to_string());
                            }
                            let index = match shell
                                .snapshot
                                .sessions
                                .iter()
                                .position(|s| s.id == item.id)
                            {
                                Some(i)
                                    if shell.snapshot.sessions[i].visible()
                                        && shell.snapshot.sessions[i].project_id
                                            == owner.project =>
                                {
                                    i
                                }
                                Some(_) => return Err("会话状态已改变。".into()),
                                None => {
                                    shell.snapshot.sessions.push(item);
                                    shell.snapshot.sessions.len() - 1
                                }
                            };
                            shell.select_session(index, cx);
                            if shell.session != Some(index) {
                                return Err("会话已在其他分栏打开，未写入草稿。".into());
                            }
                            #[cfg(feature = "agent-flow-preview")]
                            if let Some(surface) = &shell.plugin_ui.inspector {
                                let links = &mut shell.plugin_ui.session_links;
                                if links.len() >= 64 {
                                    links.clear();
                                }
                                links.insert(
                                    (surface.key.clone(), owner.project.clone(), link.clone()),
                                    (owner.revision, shell.snapshot.sessions[index].id.clone()),
                                );
                            }
                            if !text.is_empty() {
                                if shell.drafts.get(&shell.draft_key()).is_some_and(|d| {
                                    d.has_content()
                                        || !d.input.text.is_empty()
                                        || d.delivery_unconfirmed()
                                }) {
                                    return Err("目标会话已有草稿，请先处理原草稿。".into());
                                }
                                if !shell.append_plugin_draft(&text, cx) {
                                    return Err("无法写入会话草稿。".into());
                                }
                            }
                            cx.notify();
                            Ok((
                                json!({"opened":true,"inserted":!text.is_empty()}),
                                shell.navigation_revision,
                            ))
                        })
                    })
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?
                }
                .await;
                if let Err(Err(error)) = send.send(result) {
                    let _ = shell.update(cx, |shell, cx| {
                        shell.show_workbench_notice(error, std::time::Duration::from_secs(5), cx)
                    });
                }
            })
            .detach();
            Ok(())
        })
    })
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())??;
    receive.await.map_err(|_| "窗口已关闭。".to_string())?
}

/// Never keep an archive read lock across an interactive prompt or a node job.
pub(super) async fn invoke_operation(
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncWindowContext,
    token: &Arc<()>,
    capability: &str,
    arguments: Value,
    navigation: Option<u64>,
) -> Result<Value, String> {
    let op = crate::data::plugin_project::Operation::parse(capability, arguments)?;
    let (owner, prompt) = cx
        .update(|window, cx| {
            shell.update(cx, |shell, cx| -> Result<_, String> {
                if !shell.live_inspector(token, window)
                    || navigation != Some(shell.navigation_revision)
                {
                    return Err("当前页面已改变。".into());
                }
                let owner = binding(shell)?;
                let prompt = op.review().map(|review| {
                    let detail = format!(
                        "插件 {}\n项目 {}\n{}\n\n{}",
                        owner.plugin, owner.root, capability, review
                    );
                    window.prompt(
                        PromptLevel::Warning,
                        "允许插件执行此次操作？",
                        Some(&detail),
                        &[PromptButton::ok("允许一次"), PromptButton::cancel("取消")],
                        cx,
                    )
                });
                Ok((owner, prompt))
            })
        })
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())??;
    if let Some(prompt) = prompt
        && prompt.await != Ok(0)
    {
        return Err("已取消操作。".into());
    }
    let check = owner.clone();
    let capability = capability.to_owned();
    let grant = cx
        .background_executor()
        .spawn(async move {
            work_host::plugins::Store::admit_inspector_call(
                check.revision,
                &check.plugin,
                &check.digest,
                &capability,
            )
        })
        .await?;
    let job = cx
        .update(|window, cx| {
            shell.update(cx, |shell, _| -> Result<_, String> {
                if navigation != Some(shell.navigation_revision)
                    || !shell.live_inspector(token, window)
                    || binding(shell)? != owner
                {
                    return Err("项目或面板已改变，未执行。".into());
                }
                if let crate::data::plugin_project::Operation::Save(save) = &op
                    && shell.files.has_open_document(&owner.project, &save.path)
                {
                    return Err("请先保存并关闭编辑器中打开的文件。".into());
                }
                Ok(shell.node.as_ref().ok_or("节点不可用。")?.plugin_project(
                    op,
                    owner.project,
                    owner.root,
                    owner.digest,
                ))
            })
        })
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())??;
    drop(grant);
    let _cancel = super::AbortOnDrop(job.abort_handle());
    job.await
        .map_err(|_| "项目操作中断，请检查项目状态。".to_owned())?
}
