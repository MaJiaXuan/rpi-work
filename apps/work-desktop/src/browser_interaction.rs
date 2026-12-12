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

// Copy only operation-specific fields into the fixed script invocation. Value's
// Display uses JSON string escaping for every selector, fill and option value.
fn dom_arguments(args: &Value) -> Result<Value, String> {
    let kind = args["kind"].as_str().ok_or("Missing browser operation")?;
    let mut input = json!({"kind": kind});
    if let Some(selector) = args.get("selector") {
        let selector = selector
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 1024)
            .ok_or("A CSS selector must contain 1 to 1024 bytes")?;
        input["selector"] = json!(selector);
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
            Some("password_text") => "Never pass a password as a tool argument. Call browser.fill with the selector and omit text so the user can type or paste directly into the webpage.",
            Some("text_required") => "Ordinary fields require text. Only omit text for a visible, editable input[type=password].",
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
            "message":"请在本机网页的密码框中直接输入或粘贴密码，并自行提交。请勿将密码发送到聊天或工具。"
        })),
        (Some("fill"), "filled") if args["text"].is_string() => {
            Ok(json!({"status":status, "id":id}))
        }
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
    fn fill_distinguishes_manual_password_entry_from_clearing_text() {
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

        args["text"] = json!("");
        assert_eq!(dom_arguments(&args).unwrap(), args);
        assert!(dom_reply(7, &args, waiting).is_err());
        assert_eq!(dom_reply(7, &args, filled).unwrap()["status"], "filled");
        let error = dom_reply(7, &args, br#"{"error":"password_text"}"#).unwrap_err();
        assert!(error.contains("omit text"));
        args["text"] = Value::Null;
        assert!(dom_arguments(&args).is_err());
    }
}
