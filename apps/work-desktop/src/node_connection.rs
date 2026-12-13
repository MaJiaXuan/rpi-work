//! Authenticate and attach a node to the current workbench.

#[path = "node_connection/credentials.rs"]
mod credentials;

use std::{sync::Arc, time::Duration};

use credentials::Lookup;

use gpui::{Context, Div, Entity, FocusHandle, Task, WeakEntity, Window, div, prelude::*, px};
use gpui_component::input::{Input, InputState};
use work_viewmodel::connection::{NodeHistory, native_path, normalize_address, persist_native};

use super::{Shell, collaboration::find_open_node, editor::SearchInput, workbench::Workbench};
use crate::{
    data::{Node, NodeAuthorization, NodeOpenError},
    icons::icon,
};

struct FilledCredential {
    node_id: String,
    revision: u64,
}

struct Reconnect {
    view: WeakEntity<Shell>,
    address: String,
    identity: Option<String>,
    certificate_pin: Option<String>,
}

struct Dialog {
    focus: FocusHandle,
    add_project: bool,
}

pub(super) struct Form {
    pub(super) open: bool,
    dialog: Option<Dialog>,
    reconnect: Option<Reconnect>,
    settings_focus: FocusHandle,
    pub(super) credential: SearchInput,
    pub(super) reveal_credential: bool,
    remember_credential: bool,
    filled_credential: Option<FilledCredential>,
    credential_lookup: Option<Task<()>>,
    lookup: Option<Arc<Lookup>>,
    forgetting_credential: bool,
    credential_required: bool,
    verification_code: Option<Entity<InputState>>,
    target: Option<(String, Option<String>)>,
    authorization: Option<NodeAuthorization>,
    pending: Option<Task<()>>,
    scanning: bool,
    notice: Option<String>,
    pub(super) history: NodeHistory,
}

impl Form {
    pub(super) fn new(cx: &Context<Shell>) -> Self {
        Self {
            open: false,
            dialog: None,
            reconnect: None,
            settings_focus: cx.focus_handle(),
            credential: SearchInput::new(cx),
            reveal_credential: false,
            remember_credential: false,
            filled_credential: None,
            credential_lookup: None,
            lookup: None,
            forgetting_credential: false,
            credential_required: false,
            verification_code: None,
            target: None,
            authorization: None,
            pending: None,
            scanning: false,
            notice: None,
            history: read_history(),
        }
    }

    pub(super) fn targets_address(&self, address: &str) -> bool {
        self.open
            && self
                .target
                .as_ref()
                .is_some_and(|(target, _)| target == address)
    }

    fn lookup_for(&mut self, address: &str) -> Arc<Lookup> {
        if let Some(lookup) = &self.lookup
            && lookup.matches(address)
        {
            return lookup.clone();
        }
        let lookup = Lookup::for_address(address);
        self.lookup = Some(lookup.clone());
        lookup
    }

    fn reset_credential(&mut self) {
        self.lookup = None;
        self.credential_lookup = None;
        self.credential.clear();
        self.reveal_credential = false;
        self.remember_credential = false;
        self.filled_credential = None;
        self.credential_required = false;
        self.verification_code = None;
    }
}

fn read_history() -> NodeHistory {
    try_read_history().unwrap_or_default()
}

fn try_read_history() -> Result<NodeHistory, ()> {
    let path = native_path().ok_or(())?;
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(NodeHistory::default());
        }
        Err(_) => return Err(()),
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if value["version"] != 1 || !value["recent"].is_array() {
        return Err(());
    }
    Ok(NodeHistory::restore_desktop(&value))
}

pub(super) fn forget_node(
    address: Option<&str>,
    identity: Option<&str>,
) -> Result<NodeHistory, ()> {
    // Another node view may have added a connection since this menu was opened.
    let mut history = try_read_history()?;
    if history.forget_desktop(address, identity) && !persist_native(&history) {
        return Err(());
    }
    Ok(history)
}

impl Shell {
    pub(super) fn read_connection_history(&mut self) {
        self.node_connection.history = read_history();
    }

    pub(super) fn clear_connection_history(&mut self, cx: &mut Context<Self>) {
        let history = NodeHistory::default();
        self.node_connection.notice = Some(if persist_native(&history) {
            self.node_connection.history = history;
            "已清除最近连接。已连接的节点仍可继续使用。".into()
        } else {
            "无法清除最近连接。".into()
        });
        cx.notify();
    }

    pub(super) fn connect_known_node(
        &mut self,
        address: String,
        identity: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.node.as_ref().is_some_and(|node| !node.is_local())
            && self.is_current_node(&address, identity.as_deref())
            && !self.remote_online()
        {
            self.open_node_reconnect(cx.entity(), window, cx);
        } else if let Some(target) = find_open_node(&address, identity.as_deref(), window, cx)
            && !target.read(cx).remote_online()
            && target.read(cx).collaboration_address().as_deref() == Some(&address)
        {
            self.open_node_reconnect(target, window, cx);
        } else {
            self.show_node_connection(Some((address, identity)), window, cx);
            if !self.settings.open {
                self.node_connection.dialog = Some(Dialog {
                    focus: cx.focus_handle(),
                    add_project: false,
                });
            }
            self.submit_node_connection_inner(true, window, cx);
        }
    }

    pub(super) fn show_node_connection(
        &mut self,
        target: Option<(String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_node_connection(target, window, cx);
        if !self.node_client_ready() {
            self.node_connection.settings_focus.focus(window);
        }
    }

    pub(super) fn settings_node_connection_focus(&self) -> Option<&FocusHandle> {
        (self.node_connection.open && !self.node_connection_dialog_open())
            .then_some(&self.node_connection.settings_focus)
    }

    pub(super) fn settings_node_connection_modal(
        &self,
        viewport: (f32, f32),
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let scope = self.settings_node_connection_focus()?;
        Some(self.settings_modal(
            (
                "settings-node-connection",
                self.tr("连接节点", "Connect to Node"),
            ),
            scope,
            viewport,
            self.node_connection_form(cx),
            Self::close_settings_node_connection,
            cx,
        ))
    }

    pub(super) fn close_settings_node_connection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.settings_node_connection_focus().is_none() {
            return false;
        }
        self.cancel_node_connection(window, cx);
        true
    }

    pub(super) fn open_add_node(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_node_dialog(None, window, cx);
    }

    pub(super) fn connect_project_node(
        &mut self,
        address: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_node_dialog(Some(address), window, cx);
    }

    fn open_node_dialog(
        &mut self,
        address: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_add_dialog(window);
        let add_project = address.is_some();
        self.start_node_connection(address.map(|address| (address, None)), window, cx);
        let focus = cx.focus_handle();
        if !self.node_client_ready() {
            focus.focus(window);
        }
        self.node_connection.dialog = Some(Dialog { focus, add_project });
    }

    pub(super) fn open_node_reconnect(
        &mut self,
        view: Entity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if view.entity_id() == cx.entity_id() {
            &*self
        } else {
            view.read(cx)
        };
        let Some(node) = target.node.as_ref().filter(|node| !node.is_local()) else {
            return;
        };
        let Some(address) = target.collaboration_address() else {
            return;
        };
        let reconnect = Reconnect {
            view: view.downgrade(),
            address: address.clone(),
            identity: target.snapshot.node_id.clone(),
            certificate_pin: node.certificate_pin.clone(),
        };
        let target = Some((address, reconnect.identity.clone()));
        if self.settings.open {
            self.show_node_connection(target, window, cx);
            self.node_connection.settings_focus.focus(window);
        } else {
            self.prepare_add_dialog(window);
            self.start_node_connection(target, window, cx);
            let focus = cx.focus_handle();
            focus.focus(window);
            self.node_connection.dialog = Some(Dialog {
                focus,
                add_project: false,
            });
        }
        self.node_connection.reconnect = Some(reconnect);
        self.submit_node_connection_inner(true, window, cx);
    }

    pub(super) fn node_connection_dialog_open(&self) -> bool {
        self.node_connection.dialog.is_some()
    }

    pub(super) fn dismiss_node_connection_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.node_connection_dialog_open() {
            return false;
        }
        self.cancel_node_connection(window, cx);
        true
    }

    pub(super) fn node_connection_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        let dialog = self.node_connection.dialog.as_ref()?;
        let title = if self.node_connection.reconnect.is_some() {
            self.tr("重新连接节点", "Reconnect to Node")
        } else if dialog.add_project {
            self.tr("连接项目节点", "Connect to Project Node")
        } else {
            self.tr("添加节点", "Add Node")
        };
        let focus = dialog.focus.clone();
        let content = self.node_connection_form(cx);
        Some(self.add_dialog("add-node-dialog", title, &focus, content))
    }

    fn start_node_connection(
        &mut self,
        target: Option<(String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_node_client(cx);
        self.reset_node_connection();
        self.node_connection.open = true;
        self.search.clear();
        if let Some((address, _)) = &target {
            self.search.buffer.replace(None, address);
        }
        self.node_connection.target = target;
        self.prefill_node_credential(cx);
        self.search.focus.focus(window);
        cx.notify();
    }

    pub(super) fn choose_node_qr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.node_connection_busy() {
            return;
        }
        self.show_node_connection(None, window, cx);
        self.node_connection.scanning = true;
        self.node_connection.settings_focus.focus(window);
        let selection = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择节点二维码图片".into()),
        });
        let background = cx.background_executor().clone();
        self.node_connection.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let result =
                match selection.await {
                    Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                        Some(path) => background
                            .spawn(async move { super::node_share::scan_node_code(path).map(Some) })
                            .await,
                        None => Ok(None),
                    },
                    Ok(Ok(None)) => Ok(None),
                    _ => Err("无法选择二维码图片。".into()),
                };
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    shell.node_connection.pending = None;
                    shell.node_connection.scanning = false;
                    match result {
                        Ok(Some(super::node_share::NodeCode::Address(address))) => {
                            shell.search.clear();
                            shell.search.buffer.replace(None, &address);
                            shell.prefill_node_credential(cx);
                        }
                        Ok(Some(super::node_share::NodeCode::Authorization(address, code))) => {
                            shell.node_connection.target = Some((address, None));
                            shell.node_connection.authorization = Some(code);
                            shell.node_connection.settings_focus.focus(window);
                            cx.notify();
                            return;
                        }
                        Ok(None) => {
                            shell.cancel_node_connection(window, cx);
                            return;
                        }
                        Err(error) => shell.node_connection.notice = Some(error),
                    }
                    shell.search.focus.focus(window);
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    pub(super) fn reset_node_connection(&mut self) {
        self.node_connection.open = false;
        self.node_connection.dialog = None;
        self.node_connection.reconnect = None;
        self.node_connection.reset_credential();
        self.node_connection.forgetting_credential = false;
        self.node_connection.target = None;
        self.node_connection.authorization = None;
        self.node_connection.pending = None;
        self.node_connection.scanning = false;
        self.node_connection.notice = None;
    }

    pub(super) fn node_address_edited(&mut self, cx: &mut Context<Self>) {
        self.node_connection.reset_credential();
        self.node_connection.notice = None;
        self.prefill_node_credential(cx);
    }

    pub(super) fn prefill_node_credential(&mut self, cx: &mut Context<Self>) {
        let form = &mut self.node_connection;
        if !credentials::SUPPORTED
            || !form.open
            || form.pending.is_some()
            || form.authorization.is_some()
            || form.filled_credential.is_some()
            || !self.search.buffer.is_committed()
            || !form.credential.buffer.text.is_empty()
        {
            return;
        }
        let Ok(address) = normalize_address(&self.search.buffer.text, false) else {
            return;
        };
        let lookup = form.lookup_for(&address);
        let revision = form.credential.buffer.revision;
        let executor = cx.background_executor().clone();
        form.credential_lookup = Some(cx.spawn(async move |this, cx| {
            executor.timer(Duration::from_millis(250)).await;
            let lookup = executor
                .spawn(async move {
                    lookup.read();
                    lookup
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                let form = &mut shell.node_connection;
                form.credential_lookup = None;
                let Some(saved) = lookup.read() else { return };
                if !form.open
                    || form.pending.is_some()
                    || form.credential.buffer.revision != revision
                {
                    return;
                }
                form.credential.buffer.replace(None, &saved.value);
                form.filled_credential = Some(FilledCredential {
                    node_id: saved.node_id.clone(),
                    revision: form.credential.buffer.revision,
                });
                form.remember_credential = true;
                form.notice = None;
                cx.notify();
            });
        }));
    }

    fn toggle_remember_credential(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = &mut self.node_connection;
        form.credential_lookup = None;
        form.remember_credential = !form.remember_credential;
        if !form.remember_credential
            && form.filled_credential.is_some()
            && let Ok(address) = normalize_address(&self.search.buffer.text, false)
        {
            form.lookup = None;
            Lookup::invalidate(&address);
            form.forgetting_credential = true;
            let removal = cx
                .background_executor()
                .spawn(async move { credentials::forget(&address) });
            form.pending = Some(cx.spawn_in(window, async move |this, cx| {
                let result = removal.await;
                let _ = cx.update(|window, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        let form = &mut shell.node_connection;
                        form.pending = None;
                        form.forgetting_credential = false;
                        if result.is_err() {
                            form.remember_credential = true;
                            form.notice = Some("无法从系统凭据存储移除密码。".into());
                        } else if let Some(filled) = form.filled_credential.take()
                            && filled.revision == form.credential.buffer.revision
                        {
                            // Never submit a forgotten autofill without its identity check.
                            form.credential.clear();
                            form.verification_code = None;
                        }
                        form.credential.focus.focus(window);
                        cx.notify();
                    });
                });
            }));
        }
        cx.notify();
    }

    pub(super) fn cancel_node_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let standalone = self.node_connection_dialog_open();
        self.reset_node_connection();
        self.search.clear();
        if standalone {
            self.focus_composer(window);
        } else {
            self.focus_settings_title(window);
        }
        cx.notify();
    }

    pub(super) fn submit_node_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_node_connection_inner(false, window, cx);
    }

    fn submit_node_connection_inner(
        &mut self,
        quick_connect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.node_connection.open
            || (!quick_connect && !self.node_client_ready())
            || self.node_connection.pending.is_some()
            || !self.search.buffer.is_committed()
            || !self.node_connection.credential.buffer.is_committed()
        {
            return;
        }
        let (address, mut expected) = if let Some(reconnect) = &self.node_connection.reconnect {
            (reconnect.address.clone(), reconnect.identity.clone())
        } else if self.node_connection.authorization.is_some()
            && let Some(target) = self.node_connection.target.clone()
        {
            target
        } else {
            match normalize_address(&self.search.buffer.text, false) {
                Ok(address) => {
                    let expected = self
                        .node_connection
                        .target
                        .as_ref()
                        .filter(|(target, _)| target == &address)
                        .and_then(|(_, identity)| identity.clone());
                    (address, expected)
                }
                Err(error) => {
                    self.node_connection.notice = Some(error);
                    self.search.focus.focus(window);
                    cx.notify();
                    return;
                }
            }
        };
        if self.node_connection.reconnect.is_none()
            && self.node_connection.authorization.is_none()
            && self.is_current_node(&address, expected.as_deref())
            && (self.remote_online() || self.node.as_ref().is_some_and(Node::is_local))
        {
            self.finish_node_connection(None, "此节点已连接。".into(), window, cx);
            return;
        }
        let form = &mut self.node_connection;
        let verification_code = form
            .verification_code
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned());
        if form.authorization.is_none()
            && let Some(code) = &verification_code
            && (code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()))
        {
            form.notice = Some("请输入验证器上的 6 位验证码。".into());
            cx.notify();
            return;
        }
        let authorization = form.authorization.take();
        let saved_identity = form
            .filled_credential
            .take()
            .filter(|filled| filled.revision == form.credential.buffer.revision)
            .map(|filled| filled.node_id);
        let credential = std::mem::take(&mut form.credential.buffer.text);
        form.credential.buffer.clear_after_send();
        form.credential_lookup = None;
        form.reveal_credential = false;
        if let Some(identity) = saved_identity.as_ref() {
            if expected
                .as_ref()
                .is_some_and(|expected| expected != identity)
            {
                form.notice = Some("节点身份与已保存的密码不匹配，请重新输入密码。".into());
                form.credential_required = true;
                form.credential.focus.focus(window);
                cx.notify();
                return;
            }
            expected = Some(identity.clone());
        }
        if authorization.is_none()
            && self.node_connection.credential_required
            && credential.is_empty()
        {
            self.node_connection.notice = Some("请输入此节点的密码。".into());
            self.node_connection.credential.focus.focus(window);
            cx.notify();
            return;
        }
        let credential = (authorization.is_none() && !credential.is_empty()).then_some(credential);
        window.prevent_default();
        self.node_connection.notice = None;
        self.node_connection
            .dialog
            .as_ref()
            .map_or(&self.node_connection.settings_focus, |dialog| &dialog.focus)
            .focus(window);
        let using_authorization = authorization.is_some();
        let using_pinned_authorization = authorization
            .as_ref()
            .is_some_and(|code| code.certificate_pin.is_some());
        let remember_credential = self.node_connection.remember_credential;
        let lookup_credential = credentials::SUPPORTED
            && !using_authorization
            && credential.is_none()
            && !self.node_connection.credential_required;
        let lookup = lookup_credential.then(|| self.node_connection.lookup_for(&address));
        let endpoint = address.clone();
        let pin = self
            .node_connection
            .reconnect
            .as_ref()
            .and_then(|target| target.certificate_pin.clone());
        let executor = cx.background_executor().clone();
        let connect = executor.spawn(async move {
            let mut credential = credential;
            let mut saved_identity = saved_identity;
            if let Some(saved) = lookup.as_ref().and_then(|lookup| lookup.read())
                && expected.as_ref().is_none_or(|id| id == &saved.node_id)
            {
                expected = Some(saved.node_id.clone());
                saved_identity = Some(saved.node_id.clone());
                credential = Some(saved.value.to_string());
            }
            let result = Node::open(
                endpoint,
                expected,
                credential.clone(),
                verification_code,
                authorization,
                pin,
            );
            (result, credential, saved_identity)
        });
        self.node_connection.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let (result, credential, saved_identity) = connect.await;
            let authenticating = credential.is_some();
            let from_saved = saved_identity.is_some();
            let mut storage_notice = None;
            if (from_saved || remember_credential)
                && let (Ok(Some((snapshot, _))), Some(value)) = (&result, credential.as_ref())
            {
                if let Some(node_id) = snapshot.node_id.clone() {
                    if !from_saved {
                        Lookup::invalidate(&address);
                        let endpoint = address.clone();
                        let value = value.clone();
                        let id = node_id.clone();
                        if executor
                            .spawn(async move { credentials::save(&endpoint, &id, &value) })
                            .await
                            .is_err()
                        {
                            storage_notice = Some("无法保存密码，请检查系统凭据存储。");
                        }
                    }
                    if storage_notice.is_none() {
                        Lookup::remember(&address, &node_id, value);
                    }
                } else {
                    storage_notice = Some("节点未报告身份，密码未保存。");
                }
            }
            let notice = |message: &str| {
                storage_notice
                    .map_or_else(|| message.to_owned(), |extra| format!("{message}{extra}"))
            };
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    shell.node_connection.pending = None;
                    shell.node_connection.lookup = None;
                    if from_saved && matches!(result, Ok(None) | Err(NodeOpenError::Other(_))) {
                        Lookup::invalidate(&address);
                    }
                    match result {
                        Ok(Some((snapshot, node))) => {
                            if let Some(reconnect) = &shell.node_connection.reconnect {
                                let Some(target) = reconnect.view.upgrade().filter(|target| {
                                    Workbench::from_window(window, cx).is_some_and(|workbench| {
                                        workbench.read(cx).nodes().contains(target)
                                    })
                                }) else {
                                    shell.node_connection.notice =
                                        Some(notice("节点已从工作台移除。"));
                                    cx.notify();
                                    return;
                                };
                                if target.entity_id() == cx.entity_id() {
                                    shell.install_reconnected_node(snapshot, node, cx);
                                } else {
                                    target.update(cx, |target, cx| {
                                        target.install_reconnected_node(snapshot, node, cx)
                                    });
                                }
                                shell.finish_node_connection(
                                    None,
                                    notice("节点已重新连接。"),
                                    window,
                                    cx,
                                );
                                return;
                            }
                            let id = snapshot.node_id.clone();
                            if shell.is_current_node(&address, id.as_deref()) {
                                if (using_authorization || !shell.remote_online())
                                    && shell.node.as_ref().is_some_and(|node| !node.is_local())
                                {
                                    shell.install_reconnected_node(snapshot, node, cx);
                                }
                                shell.finish_node_connection(
                                    None,
                                    notice("此节点已连接。"),
                                    window,
                                    cx,
                                );
                                return;
                            }
                            if let Some(target) =
                                find_open_node(&address, id.as_deref(), window, cx)
                            {
                                let existing = target.read(cx);
                                if (using_authorization || !existing.remote_online())
                                    && existing.node.as_ref().is_some_and(|node| !node.is_local())
                                {
                                    target.update(cx, |target, cx| {
                                        target.install_reconnected_node(snapshot, node, cx)
                                    });
                                }
                                shell.finish_node_connection(
                                    Some(target),
                                    notice("此节点已连接。"),
                                    window,
                                    cx,
                                );
                                return;
                            }
                            let Some(workbench) = Workbench::from_window(window, cx) else {
                                shell.node_connection.notice =
                                    Some(notice("无法将节点添加到工作台。"));
                                cx.notify();
                                return;
                            };
                            let target = cx.new(|cx| {
                                Shell::new(snapshot, Some(node), window.appearance(), cx)
                            });
                            crate::prepare_node_view(&target, window, cx, false);
                            workbench.update(cx, |workbench, cx| workbench.add(target.clone(), cx));
                            let mut message = "节点已连接，可在左侧项目列表中打开。";
                            if !using_pinned_authorization {
                                let mut history = read_history();
                                history.remember_desktop(&address, id.as_deref());
                                if !persist_native(&history) {
                                    message = "节点已连接，最近连接保存失败。";
                                }
                                shell.node_connection.history = history;
                            }
                            shell.finish_node_connection(Some(target), notice(message), window, cx);
                        }
                        Ok(None) => {
                            shell.node_connection.credential_required = true;
                            shell.node_connection.notice = Some("请输入此节点的密码。".into());
                            shell.node_connection.credential.focus.focus(window);
                        }
                        Err(NodeOpenError::VerificationCodeRequired) => {
                            let form = &mut shell.node_connection;
                            form.credential_required = true;
                            if let Some(credential) = credential {
                                form.credential.buffer.replace(None, &credential);
                            }
                            if let Some(node_id) = saved_identity {
                                form.filled_credential = Some(FilledCredential {
                                    node_id,
                                    revision: form.credential.buffer.revision,
                                });
                                form.remember_credential = true;
                            }
                            let input = cx.new(|cx| InputState::new(window, cx));
                            input.update(cx, |input, cx| input.focus(window, cx));
                            form.verification_code = Some(input);
                            form.notice = Some("请输入验证器上的有效验证码。".into());
                        }
                        Err(NodeOpenError::Other(error)) => {
                            if using_authorization {
                                shell.node_connection.target = None;
                                shell.search.clear();
                                shell.search.buffer.replace(None, &address);
                            }
                            if authenticating {
                                shell.node_connection.credential_required = true;
                                shell.node_connection.remember_credential |= from_saved;
                                shell.node_connection.notice = Some(if from_saved {
                                    "已保存的密码未能连接，请检查节点地址或重新输入密码。".into()
                                } else {
                                    "登录或加载项目失败，请检查密码与节点状态。".into()
                                });
                                shell.node_connection.credential.focus.focus(window);
                            } else {
                                shell.node_connection.notice = Some(error);
                                shell.search.focus.focus(window);
                            }
                        }
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn install_reconnected_node(
        &mut self,
        snapshot: crate::data::Snapshot,
        node: Node,
        cx: &mut Context<Self>,
    ) {
        self.cancel_node_catalog_refresh();
        self.replace_column_connection(node, cx);
        if self.snapshot.node_id.is_some() && self.snapshot.node_id == snapshot.node_id {
            self.snapshot.node = snapshot.node;
            self.snapshot.device_name = snapshot.device_name;
        }
        self.start_remote_health(cx);
        self.start_session_catalog(cx);
        self.rebind_session(cx);
        self.refresh_node_catalog(cx);
        cx.notify();
    }

    fn finish_node_connection(
        &mut self,
        target: Option<Entity<Shell>>,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let add_project = self
            .node_connection
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.add_project);
        self.cancel_node_connection(window, cx);
        if add_project {
            self.select_project_node(target.as_ref().map(Entity::downgrade), window, cx);
        } else if self.settings.open {
            self.node_connection.notice = Some(message);
            self.resume_node_settings(target, window, cx);
        } else {
            self.show_workbench_notice(message, Duration::from_secs(4), cx);
        }
        cx.notify();
    }

    pub(super) fn node_connection_form(&self, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let form = &self.node_connection;
        let busy = form.pending.is_some();
        let has_authorization = form.authorization.is_some();
        let needs_install = !self.node_client_ready() && !busy;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(needs_install, |body| {
                body.child(self.text(
                    self.tr(
                        "连接其他节点需要 rpi-node。",
                        "Connecting to other nodes requires rpi-node.",
                    ),
                    13.,
                    palette.muted,
                ))
                .children(self.node_client_install_error())
            })
            .when(has_authorization, |body| {
                body.child(self.text(
                    self.tr("确认一次性授权", "Confirm One-Time Authorization"),
                    14.0,
                    palette.text,
                ))
                .when_some(form.target.as_ref(), |body, (address, _)| {
                    body.child(self.text(address.clone(), 12.0, palette.muted).min_w_0())
                })
            })
            .when(!needs_install && !has_authorization && !busy, |body| {
                let visibility = if form.reveal_credential {
                    self.tr("隐藏", "Hide")
                } else {
                    self.tr("显示", "Show")
                };
                let address = match &form.reconnect {
                    Some(target) => self
                        .text(target.address.clone(), 13.0, palette.muted)
                        .into_any_element(),
                    None => self.search_input_element(cx).into_any_element(),
                };
                body.child(self.node_connection_field(self.tr("节点地址", "Node address"), address))
                    .child(
                        self.node_connection_field(
                            self.tr("节点密码", "Node password"),
                            div()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .child(self.node_credential_input(cx))
                                .child(
                                    self.button("node-credential-visibility", visibility)
                                        .tab_index(0)
                                        .focus(|button| button.bg(palette.hover))
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            shell.node_connection.reveal_credential =
                                                !shell.node_connection.reveal_credential;
                                            cx.notify();
                                        })),
                                ),
                        ),
                    )
                    .when_some(form.verification_code.as_ref(), |body, input| {
                        body.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(self.text(
                                    self.tr("动态验证码", "Verification code"),
                                    14.0,
                                    palette.text,
                                ))
                                .child(Input::new(input)),
                        )
                    })
                    .when(credentials::SUPPORTED, |body| {
                        body.child(
                            div().flex().child(
                                self.button("node-credential-remember", "")
                                    .gap_2()
                                    .px_0()
                                    .tab_index(0)
                                    .focus(|button| button.bg(palette.hover))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(16.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(palette.strong_line)
                                            .when(form.remember_credential, |check| {
                                                check
                                                    .bg(palette.text)
                                                    .child(icon("check", 12.0, palette.bg))
                                            }),
                                    )
                                    .child(self.text(
                                        self.tr("记住密码", "Remember password"),
                                        13.0,
                                        palette.text,
                                    ))
                                    .on_click(cx.listener(|shell, _, window, cx| {
                                        shell.toggle_remember_credential(window, cx);
                                    })),
                            ),
                        )
                    })
            })
            .when(busy, |body| {
                let status = if form.scanning {
                    self.tr("正在识别二维码…", "Reading QR code…")
                } else if form.forgetting_credential {
                    self.tr("正在清除已记住的密码…", "Removing the saved password…")
                } else {
                    self.tr("正在连接…", "Connecting…")
                };
                body.child(self.text(status, 13.0, palette.muted))
            })
            .when_some(form.notice.as_ref(), |body, notice| {
                body.child(self.text(notice.clone(), 13.0, palette.danger))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        self.dialog_button(
                            "cancel-node-connection",
                            self.tr("取消", "Cancel"),
                            true,
                            false,
                        )
                        .h(Self::FORM_ACTION_HEIGHT)
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.cancel_node_connection(window, cx)
                        })),
                    )
                    .when(needs_install, |actions| {
                        actions.child(
                            self.node_client_install_button(cx)
                                .h(Self::FORM_ACTION_HEIGHT),
                        )
                    })
                    .when(!needs_install && !busy, |actions| {
                        actions.child(
                            self.dialog_button(
                                "submit-node-connection",
                                if has_authorization {
                                    self.tr("授权并打开", "Authorize and Open")
                                } else {
                                    self.tr("连接", "Connect")
                                },
                                true,
                                true,
                            )
                            .h(Self::FORM_ACTION_HEIGHT)
                            .tab_index(0)
                            .on_click(cx.listener(
                                |shell, _, window, cx| shell.submit_node_connection(window, cx),
                            )),
                        )
                    }),
            )
    }

    fn node_connection_field(&self, label: &str, input: impl IntoElement) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.text(label.to_owned(), 14.0, self.palette.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(38.0))
                    .px_2()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(self.palette.strong_line)
                    .child(input),
            )
    }

    pub(super) fn node_credential_placeholder(&self) -> &'static str {
        if self.node_connection.credential_required {
            self.tr("输入此节点的密码", "Enter this node’s password")
        } else {
            self.tr("无需密码时留空", "Leave blank if no password is required")
        }
    }

    pub(super) fn node_connection_busy(&self) -> bool {
        self.node_connection.pending.is_some()
    }

    pub(super) fn node_connection_notice(&self) -> Option<&str> {
        self.node_connection.notice.as_deref()
    }
}
