//! A panel never chooses a checkout path, branch, session ID, or approval policy.
use super::{Document, Shell};
use crate::data::agent_flow::{
    Control, Delivery, Owner, Plan, Recovery, RoomRequest, Verification,
};
use gpui::{AsyncWindowContext, Context, PromptButton, PromptLevel, WeakEntity};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use work_plugin_api::UiScope;

pub(super) fn binding(shell: &Shell) -> Result<Owner, String> {
    let scope = UiScope::Session;
    let doc = shell
        .plugin_ui
        .inspector_document
        .as_ref()
        .ok_or("Inspector closed")?;
    let Ok(Some(Document::Interactive(panel))) = doc.result.as_ref().ok_or("Panel unavailable")?
    else {
        return Err("Not interactive".into());
    };
    let surface = &doc.surface;
    if surface.binding.scope != scope
        || !shell.node.as_ref().is_some_and(|n| n.is_local())
        || shell.plugin_binding(scope).as_ref() != Some(&surface.binding)
    {
        return Err("请打开本机项目中的会话。".into());
    }
    Ok(Owner {
        plugin: surface.key.plugin.clone(),
        digest: panel.sha256.clone(),
        project: surface.binding.project.clone().ok_or("No project")?,
        session: surface.binding.session.clone().ok_or("No session")?,
    })
}

// Project panels can use only a previously approved conversation of their
// own. A key is not a session ID and never falls back to the current chat.
pub(super) fn source_owner(shell: &Shell, source: Option<&str>) -> Result<Owner, String> {
    let Some(link) = source else {
        return binding(shell);
    };
    let panel = super::project::binding(shell)?;
    let surface = shell.plugin_ui.inspector.as_ref().ok_or("面板已关闭。")?;
    let project = surface.binding.project.as_ref().ok_or("项目已关闭。")?;
    let (revision, session) = shell
        .plugin_ui
        .session_links
        .get(&(surface.key.clone(), project.clone(), link.to_owned()))
        .ok_or("请先打开专属对话。")?;
    if *revision != shell.desktop_plugins.archives.revision
        || !shell
            .snapshot
            .sessions
            .iter()
            .any(|s| s.id == *session && s.project_id == *project && s.visible())
    {
        return Err("请重新打开专属对话。".into());
    }
    Ok(Owner {
        plugin: surface.key.plugin.clone(),
        project: project.clone(),
        digest: panel.digest,
        session: session.clone(),
    })
}

pub(super) fn snapshot(shell: &Shell) -> Value {
    let Ok(owner) = binding(shell) else {
        return Value::Null;
    };
    shell
        .node
        .as_ref()
        .map_or(Value::Null, |n| n.agent_flow_state(&owner))
}

pub(super) fn sessions_changed(old: &Value, new: &Value) -> bool {
    let coordinator = &new["coordinator"]["session"];
    if coordinator.is_string() && coordinator != &old["coordinator"]["session"] {
        return true;
    }
    new["workers"].as_array().is_some_and(|workers| {
        workers
            .iter()
            .enumerate()
            .any(|(i, w)| w["session"].is_string() && w["session"] != old["workers"][i]["session"])
    })
}

enum Request {
    Start(Plan),
    Control(Control),
    Room(RoomRequest),
    Delivery(Delivery),
    Verify(Verification),
    Restore(Box<Recovery>),
}

pub(super) async fn confirm(
    shell: &WeakEntity<Shell>,
    cx: &mut AsyncWindowContext,
    token: &Arc<()>,
    capability: &str,
    args: Value,
    navigation: Option<u64>,
) -> Result<Value, String> {
    let mut args = args;
    let source = args
        .as_object_mut()
        .and_then(|a| a.remove("source"))
        .map(|v| v.as_str().map(str::to_owned).ok_or("无效的会话引用。"))
        .transpose()?;
    if source.is_some() && capability != "desktop.startAgentFlow" {
        return Err("请在来源会话处理批次操作。".into());
    }
    let mut request = match capability {
        "desktop.controlAgentFlow"
            if args["operation"]
                .as_str()
                .is_some_and(|op| op.starts_with("room")) =>
        {
            Request::Room(
                cx.background_executor()
                    .spawn(async move { RoomRequest::parse(args) })
                    .await?,
            )
        }
        "desktop.controlAgentFlow"
            if matches!(args["operation"].as_str(), Some("verify" | "diagnose")) =>
        {
            Request::Verify(Verification::parse(args)?)
        }
        "desktop.controlAgentFlow"
            if matches!(args["operation"].as_str(), Some("inspect" | "integrate")) =>
        {
            Request::Delivery(Delivery::parse(args)?)
        }
        "desktop.controlAgentFlow" if args["operation"] == "restore" => {
            let id = args["id"].as_str().ok_or("没有批次编号。")?.to_string();
            if args != json!({"operation":"restore","id":id}) {
                return Err("恢复请求包含无效参数。".into());
            }
            let (owner, root) = cx
                .update(|_, cx| {
                    shell.update(cx, |shell, _| -> Result<_, String> {
                        let owner = binding(shell)?;
                        let root = shell
                            .snapshot
                            .projects
                            .iter()
                            .find(|p| p.id == owner.project && !p.removed)
                            .ok_or("找不到项目。")?
                            .path
                            .clone();
                        Ok((owner, root))
                    })
                })
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())??;
            let saved = cx
                .background_executor()
                .spawn(async move { Recovery::load(&owner, &id, std::path::Path::new(&root)) })
                .await?;
            Request::Restore(Box::new(saved))
        }
        "desktop.startAgentFlow" => Request::Start(Plan::parse(args)?),
        "desktop.controlAgentFlow" => Request::Control(Control::parse(args)?),
        _ => return Err("Unsupported worker operation".into()),
    };
    let capability = capability.to_owned();
    let (send, receive) = tokio::sync::oneshot::channel();
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| -> Result<(), String> {
            if !shell.live_inspector(token, window) || navigation != Some(shell.navigation_revision)
            {
                return Err("当前页面已改变。".into());
            }
            let owner = source_owner(shell, source.as_deref())?;
            let revision = shell.desktop_plugins.archives.revision;
            let root = shell
                .snapshot
                .projects
                .iter()
                .find(|p| p.id == owner.project && !p.removed)
                .ok_or("找不到本机项目。")?
                .path
                .clone();
            let (title, detail, accept) = match &mut request {
                Request::Room(req) => shell
                    .node
                    .as_ref()
                    .ok_or("节点不可用。")?
                    .room_review(&owner, req)?,
                Request::Verify(req) => shell
                    .node
                    .as_ref()
                    .ok_or("节点不可用。")?
                    .verification_review(&owner, req, &root)?,
                Request::Delivery(req) => shell
                    .node
                    .as_ref()
                    .ok_or("节点不可用。")?
                    .delivery_review(&owner, req, &root)?,
                Request::Start(plan) => (
                    "启动独立的 RPI 会话？",
                    plan.confirmation(&root),
                    "创建工作树并执行",
                ),
                Request::Restore(saved) if !saved.matches(&owner, &root) => {
                    return Err("批次不属于当前项目或会话。".into());
                }
                Request::Restore(saved) => ("恢复这个批次？", saved.review(), "核对并恢复"),
                Request::Control(control) => (
                    control.confirmation_title(),
                    shell
                        .node
                        .as_ref()
                        .ok_or("节点不可用。")?
                        .flow_control_review(&owner, control)?,
                    "确认操作",
                ),
            };
            let answer = window.prompt(
                PromptLevel::Warning,
                title,
                Some(&detail),
                &[PromptButton::ok(accept), PromptButton::cancel("取消")],
                cx,
            );
            // A native sheet may suspend the web view. The window owns this decision,
            // while the plugin still loses all access to the old bridge on blur.
            let token = token.clone();
            cx.spawn_in(window, async move |shell, cx| {
                let result = async {
                    if answer.await != Ok(0) {
                        return Err("已取消，未提交操作。".to_string());
                    }
                    let check = owner.clone();
                    let _grant = cx
                        .background_executor()
                        .spawn(async move {
                            work_host::plugins::Store::admit_inspector_call(
                                revision,
                                &check.plugin,
                                &check.digest,
                                &capability,
                            )
                        })
                        .await?;
                    enum ResultKind {
                        Now(Value),
                        Job(tokio::task::JoinHandle<Result<Value, String>>),
                    }
                    let action = cx
                        .update(|_, cx| {
                            shell.update(cx, |shell, _| {
                                if navigation != Some(shell.navigation_revision)
                                    || !shell.plugin_ui.inspector_document.as_ref().is_some_and(
                                        |d| {
                                            Arc::ptr_eq(&d.request, &token)
                                                && shell.plugin_ui.inspector.as_ref()
                                                    == Some(&d.surface)
                                        },
                                    )
                                    || source_owner(shell, source.as_deref())? != owner
                                    || !shell.snapshot.projects.iter().any(|p| {
                                        !p.removed && p.id == owner.project && p.path == root
                                    })
                                {
                                    return Err("会话或项目已改变，未执行。".into());
                                }
                                let node = shell.node.as_ref().ok_or("节点不可用。")?;
                                match request {
                                    Request::Room(req) => {
                                        return node.room_action(&owner, req).map(ResultKind::Job);
                                    }
                                    Request::Verify(req) => node.verify_flow(&owner, req, &root),
                                    Request::Delivery(req) => {
                                        return node
                                            .deliver(&owner, req, &root)
                                            .map(ResultKind::Job);
                                    }
                                    Request::Start(plan) => {
                                        node.start_agent_flow(owner.clone(), plan, root.into())
                                    }
                                    Request::Control(control) => node.control_flow(&owner, control),
                                    Request::Restore(saved) => node.restore_flow(*saved),
                                }
                                .map(ResultKind::Now)
                            })
                        })
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())??;
                    match action {
                        ResultKind::Now(value) => Ok(value),
                        ResultKind::Job(job) => job.await.map_err(|e| e.to_string())?,
                    }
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    source: Option<String>,
    id: String,
    index: usize,
}

pub(super) fn open_worker(
    shell: &mut Shell,
    args: Value,
    cx: &mut Context<Shell>,
) -> Result<Value, String> {
    let open: Open = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let owner = source_owner(shell, open.source.as_deref())?;
    let (project, id) = shell
        .node
        .as_ref()
        .and_then(|n| n.agent_flow_worker(&owner, &open.id, open.index))
        .ok_or("此任务没有可打开的会话。")?;
    if shell
        .snapshot
        .projects
        .iter()
        .any(|p| p.id == project && !p.removed)
        && let Some(index) = shell
            .snapshot
            .sessions
            .iter()
            .position(|s| s.visible() && s.id == id && s.project_id == project)
    {
        shell.select_session(index, cx);
        Ok(json!({"opened":true}))
    } else {
        shell.refresh_node_catalog(cx);
        Err("正在刷新项目列表，请稍后再打开。".into())
    }
}
