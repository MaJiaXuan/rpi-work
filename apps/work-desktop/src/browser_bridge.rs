//! Panel calls use the same dispatcher as desktop-tools. The host supplies the tab and session.
use super::{Action, Request, Shell};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{Context, Window};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    action: String,
    #[serde(default)]
    arguments: serde_json::Map<String, Value>,
}

fn bound_request(
    capability: &str,
    payload: Value,
    id: u64,
    session: &str,
    origin: &str,
) -> Result<Request, String> {
    let mut call: Call =
        serde_json::from_value(payload).map_err(|_| "Expected action and optional arguments")?;
    let action = Action::parse(&call.action).ok_or("Unknown browser action")?;
    use Action::*;
    let required = match action {
        Info => "desktop.browser.observe",
        ReadText | Elements | WaitFor => "desktop.browser.read",
        Click | ClickElement | Fill | SelectOption | SetChecked | Focus | Scroll
        | ScrollIntoView | Submit | Hover | Drag | Press => "desktop.browser.interact",
        Navigate | Reload => "desktop.browser.navigate",
        Screenshot => "desktop.browser.capture",
        UploadFile | UploadImage | UploadStatus => "desktop.browser.upload",
        Download | DownloadStatus => "desktop.browser.download",
        _ => return Err("Action unavailable to browser panels".into()),
    };
    if required != capability
        || call
            .arguments
            .keys()
            .any(|k| matches!(k.as_str(), "id" | "path" | "paths"))
    {
        return Err("Browser capability mismatch or forbidden target/file argument".into());
    }
    if action == Navigate {
        let url = call
            .arguments
            .get("url")
            .and_then(Value::as_str)
            .and_then(|v| reqwest::Url::parse(v).ok())
            .ok_or("Invalid URL")?;
        if !matches!(url.scheme(), "http" | "https") || url.origin().ascii_serialization() != origin
        {
            return Err("Panel navigation must stay on the bound origin".into());
        }
    }
    call.arguments.insert("id".into(), json!(id));
    let args = Value::Object(call.arguments);
    action.validate(&args)?;
    Ok(Request::new(session, action.id(), args))
}

impl Shell {
    pub(in crate::shell) fn panel_browser_request(
        &mut self,
        capability: &str,
        payload: Value,
        token: Arc<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<tokio::sync::oneshot::Receiver<desktop_tools_protocol::Reply>, String> {
        let id = self
            .plugin_browser_tab()
            .filter(|&id| self.plugin_browser_bound(id))
            .ok_or("Reopen the panel from the target webpage toolbar or menu")?;
        if self.browser.paused || !self.live_inspector(&token, window) {
            return Err("Browser automation paused or panel unavailable".into());
        }
        self.check_visible_browser(id, window)?;
        let session = self
            .session
            .and_then(|i| self.snapshot.sessions.get(i))
            .ok_or("Select a local conversation first")?;
        let request = bound_request(
            capability,
            payload,
            id,
            &session.id,
            &self
                .browser_origin(id)
                .ok_or("Open an HTTP(S) page first")?,
        )?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.dispatch_workbench_request(
            request,
            Some(token),
            move |reply| {
                let _ = tx.send(reply);
            },
            window,
            cx,
        );
        Ok(rx)
    }
}

// Interactive panels have a 64 KiB response budget, independent of the agent image budget.
pub(in crate::shell) fn preview(mut reply: Value) -> Result<Value, String> {
    let data = STANDARD
        .decode(
            reply["image"]["data"]
                .as_str()
                .ok_or("Missing screenshot")?,
        )
        .map_err(|e| e.to_string())?;
    let image = image::load_from_memory(&data).map_err(|e| e.to_string())?;
    for size in [720, 480, 320, 200] {
        let small = image.thumbnail(size, size);
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 70)
            .encode_image(&small)
            .map_err(|e| e.to_string())?;
        if bytes.len() <= 46 * 1024 {
            reply["image"]["data"] = json!(STANDARD.encode(bytes));
            reply["previewWidth"] = json!(small.width());
            reply["previewHeight"] = json!(small.height());
            return Ok(reply);
        }
    }
    Err("Screenshot exceeds panel size limit".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_cannot_redirect_a_request_or_reuse_an_agent_folder_grant() {
        let request = |cap, args| bound_request(cap, args, 8, "local", "https://example.org");
        let read = "desktop.browser.read";
        let valid = request(read, json!({"action":"browser.elements"})).unwrap();
        assert_eq!(valid.arguments, json!({"id":8}));
        for args in [
            json!({"action":"browser.elements","arguments":{"id":2}}),
            json!({"action":"browser.click"}),
            json!({"action":"commands.run"}),
            json!({"action":"browser.elements","session":"other"}),
        ] {
            assert!(request(read, args).is_err());
        }
        for args in [json!({"path":"secret"}), json!({"paths":["secret"]})] {
            assert!(
                request(
                    "desktop.browser.upload",
                    json!({"action":"browser.upload_file","arguments":args})
                )
                .is_err()
            );
        }
        for url in [
            "https://example.org.evil.test/",
            "http://example.org/",
            "https://example.org:444/",
        ] {
            assert!(
                request(
                    "desktop.browser.navigate",
                    json!({"action":"browser.navigate","arguments":{"url":url}})
                )
                .is_err()
            );
        }
    }
}
