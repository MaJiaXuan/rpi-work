use desktop_tools_protocol::{Call, ENV, Request, TIMEOUT};
use rpi_plugin_sdk::{
    StableToolSchema, StbString, StepHandle, StepResult, ToolPartialCb, handles::ToolHandles,
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::atomic::Ordering, time::Instant};

pub(super) fn schema() -> StableToolSchema {
    StableToolSchema {
        name: StbString::from_string("desktop-tools".into()),
        description: StbString::from_string("Operate the current WorkrPi workbench. Call capabilities first for the action catalog, arguments, command IDs, and settings sections. Use files.list, files.read and files.search for saved project files, git.status, git.diff and git.history for read-only Git queries. Use files.resolve to verify a project or Git worktree file and get linkPath for replies. Use files.open or files.open_history to show files, sessions.info for session metadata, sessions.resources to open resource controls, and plugins.panels before plugins.open_panel. Use browser.create_profile to create a named account container, browser.profiles and browser.open to choose an existing container, browser.tile with count 1-9 and optional ordered profiles to arrange containers (1 for single view), browser.elements to discover visible controls and CSS selectors, browser.wait_for, browser.fill and browser.click_element to interact with the selected tab, browser.screenshot for its viewport, browser.info for page metadata and browser.permissions for local automation status. Stop on manual takeover. Use browser.upload_image or browser.upload_file only for user-authorized files and site. Supply path or paths for project files, omit both for local selection. Respect local input and confirmation, poll browser.upload_status without repeating the upload. Files may upload immediately. Use browser.download for a same-origin link then browser.download_status. Use resources.install for an installation review, and mcp.add to save a local HTTP MCP server. For a visible password field, browser.fill accepts text when the user explicitly authorizes filling it for the selected site and account. Tool arguments may be recorded. Do not solicit secrets or echo them. Omit text for local entry and pause on awaiting_user_input. Filling does not submit. Report returned status accurately.".into()),
        parameters: StbString::from_string(json!({"type":"object","required":["action"],"properties":{"action":{"type":"string","description":"capabilities, or an action ID returned by capabilities"},"arguments":{"type":"object","description":"Named arguments from the action catalog"}},"additionalProperties":false}).to_string())
    }
}

fn tool_content(mut value: Value, screenshot: bool) -> Value {
    let image = if screenshot {
        value
            .as_object_mut()
            .and_then(|fields| fields.remove("image"))
    } else {
        None
    };
    let mut content = vec![json!({"type":"text","text":value.to_string()})];
    content.extend(image);
    json!({"content":content})
}

struct Pending {
    screenshot: bool,
    call: Call,
    deadline: Instant,
}
static CALLS: ToolHandles<Result<Pending, String>> = ToolHandles::new();
fn submit(params: &str) -> Result<Pending, String> {
    let params: Value = serde_json::from_str(params).map_err(|_| "Invalid desktop tool input")?;
    let session = params[rpi_plugin_sdk::HOST_CONTEXT_KEY]["sessionId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("The runtime did not supply a desktop session ID")?;
    let action = params["action"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Missing action")?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err("arguments must be an object".into());
    }
    let root = std::env::var_os(ENV)
        .map(PathBuf::from)
        .ok_or("This session is not connected to a WorkrPi desktop window")?;
    // A reused Host may be rebound to a new desktop. Pin this entire call,
    // including reply polling and cleanup, to the inbox that accepted it.
    #[cfg(unix)]
    let root = root
        .canonicalize()
        .map_err(|_| "WorkrPi desktop is unavailable")?;
    let call = Call::submit(&root, &Request::new(session, action, args))
        .map_err(|_| "WorkrPi desktop is unavailable")?;
    Ok(Pending {
        screenshot: action == "browser.screenshot",
        call,
        deadline: Instant::now() + TIMEOUT,
    })
}
rpi_plugin_sdk::execute_handler! {
    fn execute(_id, params) { CALLS.insert(submit(&params.to_string_lossy())) }
}
pub(super) const EXECUTE: rpi_plugin_sdk::ToolExecuteFn = execute;
pub(super) extern "C" fn poll(
    handle: StepHandle,
    _: Option<ToolPartialCb>,
    _: *mut std::ffi::c_void,
) -> StepResult {
    rpi_plugin_sdk::guard_or(StepResult::err(StbString::empty()), || {
        let result = (|| {
            let entry = CALLS.get(handle).ok_or("Unknown desktop call")?;
            if entry.cancelled.load(Ordering::Acquire) {
                return Err("Desktop call cancelled".to_string());
            }
            let state = entry.lock();
            let pending = state.as_ref().map_err(Clone::clone)?;
            match pending
                .call
                .reply()
                .map_err(|_| "Could not read desktop response")?
            {
                Some(reply) => reply.map(|value| Some(tool_content(value, pending.screenshot))),
                None if Instant::now() >= pending.deadline => Err(
                    "No desktop receipt. Check the open session before retrying a change.".into(),
                ),
                None => Ok(None),
            }
        })();
        match result {
            Ok(Some(value)) => StepResult::done(StbString::from_string(value.to_string())),
            Ok(None) => StepResult::pending(StbString::empty()),
            Err(error) => StepResult::err(StbString::from_string(error)),
        }
    })
}
pub(super) extern "C" fn cancel(handle: StepHandle) {
    CALLS.cancel(handle);
    drop(CALLS.remove(handle));
}
pub(super) extern "C" fn destroy(handle: StepHandle) {
    drop(CALLS.remove(handle));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screenshot_emits_one_image_block_and_text_metadata() {
        let image = json!({"type":"image","mimeType":"image/jpeg","data":"abcd"});
        let data = tool_content(json!({"width":390,"image":image}), true);
        let blocks = data["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1], image);
        let metadata: Value = serde_json::from_str(blocks[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(metadata, json!({"width":390}));
    }
}
