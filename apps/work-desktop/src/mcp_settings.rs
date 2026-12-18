//! Local HTTP server configuration for the rpi-mcp-adapter extension.

#[cfg(test)]
use super::session_storage;
#[cfg(test)]
use std::fs;
use std::path::PathBuf;

use gpui::{
    ClipboardItem, Context, Div, Entity, EntityInputHandler, Focusable, Window, div, prelude::*,
};
use gpui_component::input::{Input, InputState};
use serde_json::{Map, Value, json};

use super::{
    Shell,
    mcp_config::{ConfigError, config_path, http_url, load, parse_endpoint, save},
};

#[derive(Default)]
pub(super) struct Panel {
    config: Option<(PathBuf, Value)>,
    editor: Option<Editor>,
    notice: Option<(String, bool)>,
}

impl Panel {
    pub(super) fn editing(&self) -> bool {
        self.editor.is_some()
    }

    fn finish_composition(&self, window: &mut Window, cx: &mut Context<Shell>) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            [&editor.name, &editor.url]
                .into_iter()
                .chain(
                    editor
                        .headers
                        .iter()
                        .flat_map(|row| [&row.name, &row.value]),
                )
                .any(|field| {
                    field.read(cx).focus_handle(cx).is_focused(window)
                        && field.update(cx, |input, cx| {
                            if input.marked_text_range(window, cx).is_none() {
                                return false;
                            }
                            input.unmark_text(window, cx);
                            cx.notify();
                            true
                        })
                })
        })
    }

    pub(super) fn leave(&mut self, cx: &gpui::App) {
        self.config = None;
        self.notice = None;
        self.editor.take_if(|editor| {
            let name = editor.name.read(cx).value();
            let url = editor.url.read(cx).value();
            !mcp_draft_changed(editor.original.as_ref(), &name, &url)
                && matches!(editor.header_changes(cx), Ok(None))
        });
    }
}

struct Editor {
    path: PathBuf,
    original: Option<(String, Value)>,
    name: Entity<InputState>,
    url: Entity<InputState>,
    headers: Vec<HeaderRow>,
}

impl Editor {
    fn header_changes(&self, cx: &gpui::App) -> Result<Option<Map<String, Value>>, ConfigError> {
        let mut headers = Map::new();
        for row in &self.headers {
            let name = row.name.read(cx).value();
            let value = row.value.read(cx).value();
            if name.is_empty() && value.is_empty() {
                continue;
            }
            if headers
                .insert(name.to_string(), json!(value.as_str()))
                .is_some()
            {
                return Err(ConfigError::Headers);
            }
        }
        let original = self
            .original
            .iter()
            .flat_map(|(_, server)| configured_headers(server));
        let original: Map<_, _> = original
            .map(|(name, value)| (name.to_owned(), json!(value)))
            .collect();
        Ok((headers != original).then_some(headers))
    }
}

struct HeaderRow {
    name: Entity<InputState>,
    value: Entity<InputState>,
}

impl HeaderRow {
    fn new(name: &str, value: &str, window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            name: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(name.to_owned())
                    .placeholder("Authorization")
            }),
            value: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_owned())
                    .masked(true)
            }),
        }
    }
}

fn configured_headers(server: &Value) -> impl Iterator<Item = (&str, &str)> {
    server["headers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.as_str(), value.as_str()?)))
}

fn mcp_draft_changed(original: Option<&(String, Value)>, name: &str, url: &str) -> bool {
    match original {
        Some((_, server)) => http_url(server) != Some(url),
        None => !name.is_empty() || !url.is_empty(),
    }
}

impl ConfigError {
    fn label(&self, shell: &Shell) -> &'static str {
        match self {
            Self::Directory => shell.tr(
                "找不到本机 rpi 配置目录。",
                "The local rpi configuration directory is unavailable.",
            ),
            Self::Read => shell.tr(
                "无法读取 mcp.json，请检查格式和访问权限。",
                "Could not read mcp.json. Check its format and permissions.",
            ),
            Self::Link => shell.tr(
                "mcp.json 是符号链接，请在原文件中编辑。",
                "mcp.json is a symbolic link. Edit the original file.",
            ),
            Self::Name => shell.tr(
                "名称需为 1–64 个字母、数字、短横线或下划线。",
                "Use 1–64 letters, numbers, hyphens, or underscores for the name.",
            ),
            Self::Url => shell.tr(
                "请输入有效的 HTTP(S) MCP URL，地址中不要包含用户名、密码或片段。",
                "Enter a valid HTTP(S) MCP URL without a username, password, or fragment.",
            ),
            Self::Headers => shell.tr(
                "请检查请求头名称和值。名称不能重复，也不能使用协议保留的请求头。",
                "Check the header names and values. Header names must be unique and cannot be reserved by the protocol.",
            ),
            Self::Duplicate => shell.tr(
                "同名服务器已存在，请更换名称。",
                "A server with this name already exists. Choose another name.",
            ),
            Self::Changed => shell.tr(
                "此服务器已在别处修改或移除。请取消编辑，再查看最新配置。",
                "This server was changed or removed elsewhere. Cancel editing to view the latest configuration.",
            ),
            Self::Write => shell.tr(
                "无法保存 mcp.json，请检查目录权限或稍后重试。",
                "Could not save mcp.json. Check directory permissions or try again.",
            ),
        }
    }
}

impl Shell {
    fn mcp_config_is_local(&self) -> bool {
        self.node.as_ref().is_some_and(crate::data::Node::is_local)
    }

    pub(super) fn read_mcp_config(&mut self, cx: &mut Context<Self>) {
        if !self.mcp_config_is_local() {
            self.mcp_settings = Panel::default();
            return;
        }
        match config_path().and_then(|path| load(&path).map(|config| (path, config))) {
            Ok(config) => {
                self.mcp_settings.config = Some(config);
                self.mcp_settings.notice = None;
            }
            Err(error) => {
                self.mcp_settings.config = None;
                self.mcp_settings.notice = Some((error.label(self).into(), true));
            }
        }
        cx.notify();
    }

    fn edit_mcp_server(
        &mut self,
        server: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.mcp_config_is_local() {
            return;
        }
        let Some((path, config)) = &self.mcp_settings.config else {
            return;
        };
        let original = if let Some(name) = server {
            let Some(value) = config["mcpServers"].get(&name) else {
                return;
            };
            if http_url(value).is_none() {
                return;
            }
            Some((name, value.clone()))
        } else {
            None
        };
        let name = original
            .as_ref()
            .map_or("", |(name, _)| name.as_str())
            .to_owned();
        let url = original
            .as_ref()
            .and_then(|(_, value)| http_url(value))
            .unwrap_or_default()
            .to_owned();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(name)
                .placeholder("docs")
        });
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(url)
                .placeholder("https://example.com/mcp")
        });
        let headers = original
            .iter()
            .flat_map(|(_, server)| configured_headers(server))
            .map(|(name, value)| HeaderRow::new(name, value, window, cx))
            .collect();
        if original.is_some() {
            url.update(cx, |input, cx| input.focus(window, cx));
        } else {
            name.update(cx, |input, cx| input.focus(window, cx));
        }
        self.mcp_settings.editor = Some(Editor {
            path: path.clone(),
            original,
            name,
            url,
            headers,
        });
        self.mcp_settings.notice = None;
        cx.notify();
    }

    fn save_mcp_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mcp_config_is_local() {
            return;
        }
        let Some(editor) = &self.mcp_settings.editor else {
            return;
        };
        let path = editor.path.clone();
        let (name, original) = editor.original.as_ref().map_or_else(
            || (editor.name.read(cx).value().trim().to_owned(), None),
            |(name, value)| (name.clone(), Some(value)),
        );
        let url = editor.url.read(cx).value();
        let result = editor
            .header_changes(cx)
            .and_then(|headers| save(&path, &name, &url, original, headers.as_ref()));
        match result {
            Ok(config) => {
                self.mcp_settings.config = Some((path, config));
                self.mcp_settings.editor = None;
                self.focus_settings_title(window);
                self.mcp_settings.notice = Some((
                    self.tr("已保存 MCP 服务器。", "MCP server saved.").into(),
                    false,
                ));
            }
            Err(error) => {
                let field = match error {
                    ConfigError::Name | ConfigError::Duplicate if editor.original.is_none() => {
                        Some(&editor.name)
                    }
                    ConfigError::Url => Some(&editor.url),
                    _ => None,
                };
                if let Some(field) = field {
                    field.update(cx, |input, cx| input.focus(window, cx));
                }
                self.mcp_settings.notice = Some((error.label(self).into(), true));
            }
        }
        cx.notify();
    }

    pub(super) fn cancel_mcp_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.mcp_editor_visible() {
            return false;
        }
        self.mcp_settings.editor = None;
        self.read_mcp_config(cx);
        self.focus_settings_title(window);
        true
    }

    pub(super) fn mcp_feature_settings(&self, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let panel = &self.mcp_settings;
        let card = div().flex().flex_col().min_w_0().gap_3();
        if !self.mcp_config_is_local() {
            return card
                .debug_selector(|| "mcp-requires-local".into())
                .child(self.text(
                    if self.node.is_none() {
                        self.tr(
                            "打开本机工作区后即可配置 MCP 服务器。",
                            "Open the local workspace to configure MCP servers.",
                        )
                    } else {
                        self.tr(
                            "请在运行 rpi 的节点电脑上配置 MCP 服务器。",
                            "Configure MCP servers on the computer running this node.",
                        )
                    },
                    13.0,
                    palette.muted,
                ));
        }
        card.when_some(panel.config.as_ref().filter(|_| panel.editor.is_none()), |card, (path, config)| {
                let servers = config["mcpServers"].as_object().expect("loaded MCP servers map");
                card.child(div().flex().items_center().justify_between().gap_2().flex_wrap()
                    .child(self.text(self.tr("本机服务器", "Local Servers"), 15., palette.text))
                    .child(self.setting_choice("mcp-add", self.tr("添加 MCP 服务器", "Add MCP Server"), false)
                        .on_click(cx.listener(|shell, _, window, cx| shell.edit_mcp_server(None, window, cx)))))
                .children(servers.iter().map(|(name, server)| {
                    let endpoint = http_url(server);
                    let parsed_url = endpoint.and_then(parse_endpoint);
                    let enabled = server["enabled"].as_bool() != Some(false);
                    let can_use = parsed_url.is_some() && enabled;
                    let mut label = if let Some(mut url) = parsed_url {
                        url.set_query(None);
                        url.to_string()
                    } else if endpoint.is_some() {
                        self.tr("无效的 HTTP URL", "Invalid HTTP URL").into()
                    } else if server["command"].as_str().is_some_and(|command| !command.trim().is_empty()) {
                        self.tr("本地命令", "Local command").into()
                    } else {
                        self.tr("无效的服务器配置", "Invalid server configuration").into()
                    };
                    if !enabled {
                        label.push_str(self.tr(" · 已停用", " · Disabled"));
                    }
                    let name = name.clone();
                    let args = path.to_str().map(|path| json!({"configPath": path, "server": name}));
                    let copy_id = gpui::SharedString::from(format!("mcp-copy-{name}"));
                    div().flex().flex_col().gap_1().pt_2().border_t_1().border_color(palette.line)
                        .child(self.text(name.clone(), 13.0, palette.text).truncate())
                        .child(self.text(label, 12.0, palette.muted).truncate())
                        .child(div().flex().flex_wrap().gap_2().when(endpoint.is_some(), |row| row.child(
                            self.setting_choice(gpui::SharedString::from(format!("mcp-edit-{name}")), self.tr("编辑服务器", "Edit Server"), false)
                                .on_click(cx.listener(move |shell, _, window, cx| shell.edit_mcp_server(Some(name.clone()), window, cx)))
                        )).when_some(args.filter(|_| can_use), |row, args| row.child(
                            self.setting_choice(copy_id, self.tr("复制会话用法", "Copy Session Instructions"), false)
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    let prompt = shell.tr("请用 mcp_list 查看这个 MCP 服务器提供的工具。参数为", "Use mcp_list to discover this MCP server’s tools with these arguments:");
                                    cx.write_to_clipboard(ClipboardItem::new_string(format!("{prompt} {args}")));
                                }))
                        )))
                }))
            })
            .when_some(panel.editor.as_ref(), |card, editor| card.child(div().flex().flex_col().gap_2()
                .capture_action(cx.listener(|shell, _: &gpui_component::input::Escape, window, cx| {
                    if shell.mcp_settings.finish_composition(window, cx) {
                        cx.stop_propagation();
                    } else {
                        cx.propagate();
                    }
                }))
                .child(self.text(self.tr("服务器名称", "Server Name"), 13.0, palette.text))
                .child(Input::new(&editor.name).disabled(editor.original.is_some()))
                .child(self.text(self.tr("Streamable HTTP URL", "Streamable HTTP URL"), 13.0, palette.text))
                .child(Input::new(&editor.url))
                .child(self.mcp_header_fields(editor, cx))
                .child(div().flex().gap_2()
                    .child(self.setting_choice("mcp-save", self.tr("保存", "Save"), true)
                        .on_click(cx.listener(|shell, _, window, cx| shell.save_mcp_server(window, cx))))
                    .child(self.setting_choice("mcp-cancel", self.tr("取消", "Cancel"), false)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.cancel_mcp_editor(window, cx);
                        }))))))
            .when(panel.editor.is_none() && panel.config.as_ref().is_some_and(|(_, config)| {
                config["mcpServers"].as_object().is_some_and(|servers| !servers.is_empty())
            }) || self.extension_downloading("rpi-mcp-adapter"), |card| {
                card.children(self.extension_guide(super::settings::Integration::Mcp, cx))
            })
            .when_some(panel.notice.as_ref(), |card, (message, error)| card.child(self.text(message.clone(), 13.0, if *error { palette.danger } else { palette.muted })))
    }

    fn mcp_header_fields(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.text(
                self.tr("请求头（可选）", "Request Headers (Optional)"),
                13.0,
                self.palette.text,
            ))
            .children(editor.headers.iter().map(|row| {
                let id = row.name.entity_id();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&row.name)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&row.value).mask_toggle()),
                    )
                    .child(
                        self.setting_choice(
                            ("mcp-remove-header", id),
                            self.tr("移除", "Remove"),
                            false,
                        )
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if let Some(editor) = &mut shell.mcp_settings.editor {
                                editor.headers.retain(|row| row.name.entity_id() != id);
                                cx.notify();
                            }
                        })),
                    )
            }))
            .child(
                div().child(
                    self.setting_choice(
                        "mcp-add-header",
                        self.tr("添加请求头", "Add Header"),
                        false,
                    )
                    .on_click(cx.listener(|shell, _, window, cx| {
                        if let Some(editor) = &mut shell.mcp_settings.editor {
                            let row = HeaderRow::new("", "", window, cx);
                            row.name.update(cx, |input, cx| input.focus(window, cx));
                            editor.headers.push(row);
                            cx.notify();
                        }
                    })),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_mcp_inputs_are_kept_as_window_drafts() {
        assert!(!mcp_draft_changed(None, "", ""));
        assert!(mcp_draft_changed(None, "docs", ""));
        assert!(mcp_draft_changed(None, "", "http://localhost/mcp"));
        let original = ("docs".to_owned(), json!({"url":"https://old.example/mcp"}));
        assert!(!mcp_draft_changed(
            Some(&original),
            "docs",
            "https://old.example/mcp"
        ));
        assert!(mcp_draft_changed(Some(&original), "docs", ""));
        assert!(mcp_draft_changed(
            Some(&original),
            "docs",
            "https://new.example/mcp"
        ));
    }

    #[test]
    fn editing_an_http_endpoint_preserves_existing_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mcp.json");
        let original = json!({
            "url": "https://old.example/mcp", "headers": {"X-Test": "fixture"}, "timeout": 25,
            "enabled": false, "toolPolicy": {"allow": ["search"]}
        });
        let stdio = json!({"command": "fixture", "args": ["--stdio"]});
        session_storage::write(
            &path,
            &json!({
                "metadata": {"retain": true}, "mcpServers": {"docs": original, "local": stdio}
            }),
        )
        .unwrap();
        let saved = save(
            &path,
            "docs",
            "https://new.example/mcp",
            Some(&original),
            None,
        )
        .unwrap();
        assert_eq!(saved["mcpServers"]["local"], stdio);
        assert_eq!(saved["metadata"]["retain"], true);
        let mut expected = original.clone();
        expected["url"] = json!("https://new.example/mcp");
        assert_eq!(saved["mcpServers"]["docs"], expected);
        assert_eq!(load(&path), Ok(saved));
        assert_eq!(
            save(
                &path,
                "docs",
                "https://stale.example/mcp",
                Some(&original),
                None
            ),
            Err(ConfigError::Changed)
        );
        assert_eq!(
            save(&path, "docs", "https://duplicate.example/mcp", None, None),
            Err(ConfigError::Duplicate)
        );
    }

    #[test]
    fn saving_validates_input_and_never_replaces_a_malformed_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mcp.json");
        for url in [
            "file:///etc/config",
            "ws://localhost/mcp",
            "https://user:password@localhost/mcp",
            "https://localhost/mcp#section",
        ] {
            assert_eq!(save(&path, "docs", url, None, None), Err(ConfigError::Url));
        }
        assert_eq!(
            save(&path, "bad.name", "http://127.0.0.1:8931/mcp", None, None),
            Err(ConfigError::Name)
        );
        assert!(!path.exists());
        let saved = save(&path, "local-docs", "http://127.0.0.1:8931/mcp", None, None).unwrap();
        assert_eq!(
            saved["mcpServers"]["local-docs"]["url"],
            "http://127.0.0.1:8931/mcp"
        );
        fs::write(&path, b"{\"mcpServers\":[]}").unwrap();
        assert_eq!(
            save(&path, "docs", "https://example.com/mcp", None, None),
            Err(ConfigError::Read)
        );
        assert_eq!(fs::read(&path).unwrap(), b"{\"mcpServers\":[]}");
    }
}
