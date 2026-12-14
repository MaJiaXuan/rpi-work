//! Browser coordinates are logical pixels in the visible page, excluding workbench chrome.
use base64::{Engine, engine::general_purpose::STANDARD};
use desktop_tools_protocol::Reply;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;

pub(super) type Sender = oneshot::Sender<Result<Vec<u8>, String>>;

pub(in crate::shell) enum Interaction {
    Screenshot,
    ConsoleErrors,
    Dom(Value),
    Click { x: u32, y: u32 },
    Scroll { dx: i32, dy: i32 },
}

pub(in crate::shell) enum Pending {
    Loading(u64),
    Query {
        bytes: oneshot::Receiver<Result<Vec<u8>, String>>,
        action: Interaction,
        id: u64,
        width: u32,
        height: u32,
    },
}

impl Pending {
    pub(super) fn start(
        surface: &super::Surface,
        id: u64,
        action: Interaction,
    ) -> Result<Self, String> {
        let size = surface.page_size();
        if matches!(&action, Interaction::Dom(args) if args["kind"] == "wait_for")
            && !size.is_some_and(|(w, h)| w > 0 && h > 0)
        {
            return Ok(Self::Loading(id));
        }
        let (width, height) = size.ok_or("The webpage must be visible and loaded")?;
        if width == 0 || height == 0 {
            return Err("The webpage has no visible area".into());
        }
        let (tx, bytes) = oneshot::channel();
        let gesture = |args: Value, tx| {
            let script = format!("{}({args})", include_str!("browser_gesture.js").trim());
            surface.gesture(&script, tx)
        };
        match &action {
            Interaction::ConsoleErrors => surface.console(tx)?,
            Interaction::Dom(args) => {
                let args = dom_arguments(args)?;
                let script = format!("{}({args})", include_str!("browser_dom.js").trim());
                surface.page_operation(&script, tx)?;
            }
            Interaction::Screenshot => {
                if u64::from(width) * u64::from(height) > 8_000_000 {
                    return Err("Reduce the browser viewport before taking a screenshot".into());
                }
                surface.screenshot(tx)?;
            }
            Interaction::Click { x, y } => {
                if *x >= width || *y >= height {
                    return Err("Click is outside the webpage viewport".into());
                }
                gesture(
                    json!({"kind":"click","x":x,"y":y,"width":width,"height":height}),
                    tx,
                )?;
            }
            Interaction::Scroll { dx, dy } => {
                gesture(json!({"kind":"scroll","dx":dx,"dy":dy}), tx)?
            }
        }
        Ok(Self::Query {
            bytes,
            action,
            id,
            width,
            height,
        })
    }

    pub(in crate::shell) async fn finish(self) -> Reply {
        let (bytes, action, id, w, h) = match self {
            Self::Loading(id) => return Ok(json!({"status":"waiting", "id":id})),
            Self::Query {
                bytes,
                action,
                id,
                width,
                height,
            } => (bytes, action, id, width, height),
        };
        let data = bytes
            .await
            .map_err(|_| "Browser tab closed during the operation")??;
        match action {
            Interaction::ConsoleErrors => console_reply(id, &data),
            Interaction::Dom(args) => dom_reply(id, &args, &data),
            Interaction::Screenshot => {
                let jpeg = viewport_jpeg(data, w, h)?;
                Ok(json!({"status":"captured","id":id,"width":w,"height":h,
                    "image":{"type":"image","mimeType":"image/jpeg","data":STANDARD.encode(jpeg)}}))
            }
            Interaction::Click { x, y } => Ok(json!({"status":"clicked","id":id,"x":x,"y":y})),
            Interaction::Scroll { .. } => Ok(json!({"status":"scroll_dispatched","id":id})),
        }
    }
}

fn dom_selector(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 1024 && !s.contains('\0'))
        .ok_or_else(|| "A CSS selector must contain 1 to 1024 bytes without NUL".into())
}

// A single named key with optional modifiers. No literal text or shortcut sequences.
fn valid_dom_key(key: &str) -> bool {
    let mut parts = key.rsplit('+');
    if !matches!(
        parts.next(),
        Some(
            "Enter"
                | "Escape"
                | "Tab"
                | "Space"
                | "Backspace"
                | "Delete"
                | "ArrowUp"
                | "ArrowDown"
                | "ArrowLeft"
                | "ArrowRight"
                | "Home"
                | "End"
                | "PageUp"
                | "PageDown"
        )
    ) {
        return false;
    }
    let mut modifiers = [false; 4];
    for part in parts {
        let index = match part {
            "Alt" => 0,
            "Control" => 1,
            "Meta" => 2,
            "Shift" => 3,
            _ => return false,
        };
        if modifiers[index] {
            return false;
        }
        modifiers[index] = true;
    }
    true
}

// Copy only operation-specific fields into the fixed script invocation. Value's
// Display uses JSON string escaping for every selector, fill and option value.
fn dom_arguments(args: &Value) -> Result<Value, String> {
    let kind = args["kind"].as_str().ok_or("Missing browser operation")?;
    let mut input = json!({"kind": kind});
    if let Some(selector) = args.get("selector") {
        input["selector"] = json!(dom_selector(selector)?);
    } else if !matches!(kind, "elements" | "read_text") {
        return Err("A CSS selector is required".into());
    }
    match kind {
        "elements" => {
            let limit = match args.get("limit") {
                Some(v) => v
                    .as_u64()
                    .filter(|n| (1..=100).contains(n))
                    .ok_or("Element limit must be 1 to 100")?,
                None => 50,
            };
            input["limit"] = json!(limit);
        }
        "fill" if args.get("text").is_none() => (), // Focus a password input for local entry.
        "fill" | "select_option" => {
            let field = if kind == "fill" { "text" } else { "value" };
            let text = args[field]
                .as_str()
                .filter(|s| s.len() <= 8192)
                .ok_or_else(|| format!("{field} must be a string of at most 8192 bytes"))?;
            input[field] = json!(text);
        }
        "press" => {
            let key = args["key"]
                .as_str()
                .filter(|s| s.len() <= 40 && valid_dom_key(s))
                .ok_or("Expected one named navigation or editing key, optionally prefixed with Alt+, Control+, Meta+ or Shift+")?;
            input["key"] = json!(key);
        }
        "drag" => input["target"] = json!(dom_selector(&args["target"])?),
        "hover" => (),
        "set_checked" => {
            input["checked"] = json!(
                args["checked"]
                    .as_bool()
                    .ok_or("checked must be a boolean")?
            )
        }
        "read_text" | "click_element" | "focus" | "wait_for" | "scroll_into_view" | "submit" => (),
        _ => return Err("Unknown browser operation".into()),
    }
    Ok(input)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DomElement {
    selector: String,
    tag: String,
    role: String,
    name: String,
    label: String,
    #[serde(rename = "type")]
    element_type: String,
    text: String,
    disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    checked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<Vec<DomOption>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    options_truncated: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DomOption {
    value: String,
    label: String,
}

fn dom_reply(id: u64, args: &Value, data: &[u8]) -> Reply {
    const INVALID: &str = "The webpage returned an invalid DOM response";
    if data.len() > 64 * 1024 {
        return Err("Browser DOM response exceeded 64 KiB".into());
    }
    let mut result: Value = serde_json::from_slice(data).map_err(|_| INVALID)?;
    if let Some(error) = result.get("error") {
        return Err(match error.as_str() {
            Some("selector") => "Invalid CSS selector",
            Some("missing") => "No element matched the selector",
            Some("ambiguous") => "The selector must match exactly one element",
            Some("visibility") => "The element must be visible in the viewport",
            Some("disabled") => "The element is disabled or inert",
            Some("covered") => "The element cannot receive pointer events at a visible point",
            Some("unsupported") => "This operation is unsupported for the selected element",
            Some("text_required") => "Ordinary fields require text. Only omit text for a visible, editable input[type=password].",
            Some("same_target") => "Drag source and target must be different elements",
            Some("drag_cancelled") => "The page cancelled dragstart",
            Some("drop_refused") => "The target did not accept dragover. No drop was dispatched.",
            Some("option") => "Expected one enabled option matching the supplied value",
            Some("validation") => "Form submission was blocked by field validation",
            Some("rejected") => "The control did not accept the requested change",
            _ => "The webpage could not complete the DOM operation",
        }
        .into());
    }
    let status = result["status"].as_str().ok_or(INVALID)?;
    match (args["kind"].as_str(), status) {
        (Some("elements"), "elements") => {
            let truncated = result["truncated"].as_bool().ok_or(INVALID)?;
            let elements: Vec<DomElement> =
                serde_json::from_value(result["elements"].take()).map_err(|_| INVALID)?;
            if elements.len() as u64 > args["limit"].as_u64().unwrap_or(50)
                || elements.iter().any(|e| {
                    e.selector.is_empty()
                        || e.selector.len() > 1024
                        || e.tag.len() > 256
                        || e.role.len() > 256
                        || e.element_type.len() > 64
                        || e.text.len() > 960
                        || e.name.len() > 640
                        || e.label.len() > 640
                        || e.checked.is_some()
                            && !(e.tag == "input"
                                && matches!(e.element_type.as_str(), "checkbox" | "radio"))
                        || e.options.is_some() != e.options_truncated.is_some()
                        || e.options.as_ref().is_some_and(|options| {
                            e.tag != "select"
                                || options.len() > 32
                                || options
                                    .iter()
                                    .any(|o| o.value.len() > 512 || o.label.len() > 512)
                        })
                })
            {
                return Err(INVALID.into());
            }
            Ok(json!({"status":"elements", "id":id, "elements":elements, "truncated":truncated}))
        }
        (Some("read_text"), "text") => {
            let text = result["text"]
                .as_str()
                .filter(|s| s.len() <= 32 * 1024)
                .ok_or(INVALID)?;
            let truncated = result["truncated"].as_bool().ok_or(INVALID)?;
            Ok(json!({"status":"text", "id":id, "text":text, "truncated":truncated}))
        }
        (Some("fill"), "awaiting_user_input") if args.get("text").is_none() => Ok(json!({
            "status":status, "id":id,
            "message":"密码框已聚焦。请核对网址，在本机网页输入或粘贴密码后自行提交。"
        })),
        (Some("fill"), "filled") if args["text"].is_string() => {
            Ok(json!({"status":status, "id":id}))
        }
        (Some("press"), "press_dispatched") => Ok(json!({
            "status":status, "id":id,
            "message":"Synthetic keydown and keyup sent. Native editing, focus traversal and submission are not guaranteed."
        })),
        (Some("hover"), "hover_dispatched") => Ok(json!({
            "status":status, "id":id,
            "message":"Synthetic hover events sent. The pointer did not move and CSS :hover may not apply."
        })),
        (Some("drag"), "drag_dispatched") => Ok(json!({
            "status":status, "id":id,
            "message":"Synthetic HTML drag and drop events sent. Verify the page result. No native pointer movement or file transfer."
        })),
        (Some("click_element"), "clicked")
        | (Some("select_option"), "selected")
        | (Some("set_checked"), "checked")
        | (Some("wait_for"), "waiting" | "visible")
        | (Some("scroll_into_view"), "scrolled_into_view")
        | (Some("submit"), "submit_requested")
        | (Some("focus"), "focused") => Ok(json!({"status":status, "id":id})),
        _ => Err(INVALID.into()),
    }
}

#[derive(Deserialize, Serialize)]
struct ConsoleErrors {
    errors: Vec<ConsoleError>,
    dropped: u64,
}

#[derive(Deserialize, Serialize)]
struct ConsoleError {
    kind: ErrorKind,
    message: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ErrorKind {
    #[serde(rename = "console.error")]
    ConsoleError,
    Exception,
    Resource,
    #[serde(rename = "unhandledrejection")]
    UnhandledRejection,
}

fn console_reply(id: u64, data: &[u8]) -> Reply {
    if data.len() > 256 * 1024 {
        return Err("Browser console response is too large".into());
    }
    let result: ConsoleErrors = serde_json::from_slice(data)
        .map_err(|_| "The webpage console returned an invalid response")?;
    if result.errors.len() > 40 || result.errors.iter().any(|entry| entry.message.len() > 4000) {
        return Err("Browser console exceeded its capture limits".into());
    }
    Ok(json!({"id": id, "errors": result.errors, "dropped": result.dropped}))
}

// Native backends normally supply an already encoded JPEG of the right size.
// Only decode if display scaling or the transport limit requires another pass.
fn viewport_jpeg(data: Vec<u8>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    const MAX_JPEG: usize = 4 * 1024 * 1024;
    let reader =
        image::ImageReader::with_format(std::io::Cursor::new(&data), image::ImageFormat::Jpeg);
    if data.len() <= MAX_JPEG && reader.into_dimensions().ok() == Some((width, height)) {
        return Ok(data);
    }
    let image = image::load_from_memory(&data).map_err(|_| "Invalid native browser snapshot")?;
    let pixels = image
        .resize_exact(width, height, image::imageops::FilterType::Triangle)
        .into_rgb8();
    for quality in [80, 58, 36] {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality)
            .encode_image(&pixels)
            .map_err(|_| "Could not encode browser snapshot")?;
        if jpeg.len() <= MAX_JPEG {
            return Ok(jpeg);
        }
    }
    Err("Reduce the viewport before taking a screenshot of this page".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_actions_only_forward_valid_fields() {
        for key in ["Enter", "Shift+Tab", "Alt+Meta+Control+Shift+ArrowRight"] {
            let args = json!({"kind":"press", "selector":"#field", "key":key});
            assert_eq!(dom_arguments(&args).unwrap(), args);
        }
        for key in [
            "",
            "a",
            "Control+v",
            "Shift",
            "Shift+Shift+Tab",
            "+Enter",
            "Enter\n",
            "F12",
        ] {
            assert!(
                dom_arguments(&json!({"kind":"press", "selector":"#field", "key":key})).is_err()
            );
        }
        for kind in ["press", "hover", "drag"] {
            assert!(dom_arguments(&json!({"kind":kind, "target":"#b", "key":"Enter"})).is_err());
        }
        for target in [
            Value::Null,
            json!(1),
            json!(" "),
            json!("a\0b"),
            json!("界".repeat(342)),
        ] {
            assert!(
                dom_arguments(&json!({"kind":"drag", "selector":"#a", "target":target})).is_err()
            );
        }
        let mut args = json!({"kind":"drag", "selector":"#a", "target":"[title='b']"});
        assert_eq!(dom_arguments(&args).unwrap(), args);
        args["kind"] = json!("hover");
        assert_eq!(
            dom_arguments(&args).unwrap(),
            json!({"kind":"hover", "selector":"#a"})
        );
    }

    #[test]
    fn synthetic_status_is_bound_to_action_and_omits_page_data() {
        for kind in ["press", "hover", "drag"] {
            let args = json!({"kind":kind});
            let status = format!("{kind}_dispatched");
            let data = json!({"status":status, "value":"PRIVATE", "message":"PRIVATE"});
            let reply = dom_reply(7, &args, data.to_string().as_bytes()).unwrap();
            assert_eq!(reply["status"], status);
            assert_eq!(reply["id"], 7);
            assert!(reply["message"].is_string());
            assert!(!reply.to_string().contains("PRIVATE"));
            assert!(dom_reply(7, &args, br#"{"status":"clicked"}"#).is_err());
        }
    }

    #[test]
    fn fill_distinguishes_local_entry_from_writing_and_clearing() {
        let mut args = json!({"kind":"fill", "selector":"#field"});
        let waiting = br#"{"status":"awaiting_user_input","value":"PRIVATE"}"#;
        let filled = br#"{"status":"filled"}"#;
        assert_eq!(dom_arguments(&args).unwrap(), args);
        let reply = dom_reply(7, &args, waiting).unwrap();
        assert_eq!(reply["status"], "awaiting_user_input");
        assert_eq!(reply["id"], 7);
        assert!(reply["message"].is_string());
        assert!(!reply.to_string().contains("PRIVATE"));
        assert!(dom_reply(7, &args, filled).is_err());

        for text in ["PRIVATE", ""] {
            args["text"] = json!(text);
            assert_eq!(dom_arguments(&args).unwrap(), args);
            assert!(dom_reply(7, &args, waiting).is_err());
            let response = br#"{"status":"filled","value":"PRIVATE"}"#;
            assert_eq!(
                dom_reply(7, &args, response).unwrap(),
                json!({"id":7,"status":"filled"})
            );
        }
        args["text"] = Value::Null;
        assert!(dom_arguments(&args).is_err());
    }
}
