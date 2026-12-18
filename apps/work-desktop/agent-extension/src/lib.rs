//! Bundled `WorkrPi` workbench operations and offline help.
mod mobile;
mod tools;

use rpi_plugin_sdk::{
    StableToolSchema, StbString, StepHandle, StepResult, ToolPartialCb, callbacks::free_string,
    handles::ToolHandles,
};
use serde_json::{Value, json};

const TOOL: &str = "desktop-docs";
const GUIDE: &str = include_str!("desktop-docs.md");
const GUIDE_ZH: &str = include_str!("desktop-docs.zh-CN.md");
const MARKER: &str = "<rpi_work_desktop>";
const PROMPT: &str = "The user is working in WorkrPi Desktop. For questions about the desktop itself, call desktop-docs when available and give steps using the actual controls and menu names. Explain node- or platform-dependent features conditionally. Use the user's language.\n\
    Replies render as Markdown. Use headings, lists, modest tables and fenced code as needed. Link verified files using Markdown, e.g. [source](src/main.rs:42). Use paths relative to the initial project root. A shell cd does not change this root. For a different Git worktree use its verified absolute path, never shorten it to a same-named project file. When available, use desktop-tools files.resolve with the exact path and optional line, then use linkPath as the destination. Wrap destinations containing spaces or parentheses in angle brackets. Never use file:// or parent traversal. HTTP(S) links can open in the workbench browser. Supported HTTP(S) Markdown images can preview inline in assistant replies. Include alt text for unavailable images. Use fenced `mermaid` blocks for inline diagrams in assistant replies. Unsupported diagrams display their source. Use text to convey the essential result.\n\
    The current project and tools belong to the executing node. A path on that node may be remote from the desktop. Base claims about files, models and actions on observed results. For requested workbench actions, use desktop-tools capabilities and execute the matching action. Distinguish submitted or awaiting confirmation from completed changes. Continue ordinary coding work using the available tools and project instructions.";

fn guide_for(params: &str) -> &'static str {
    match serde_json::from_str::<Value>(params) {
        Ok(value) if value["language"] == "zh-CN" => GUIDE_ZH,
        _ => GUIDE,
    }
}

static CALLS: ToolHandles<&'static str> = ToolHandles::new();

rpi_plugin_sdk::execute_handler! {
    fn execute(_id, params) {
        CALLS.insert(guide_for(&params.to_string_lossy()))
    }
}

extern "C" fn poll(
    handle: StepHandle,
    _partial: Option<ToolPartialCb>,
    _data: *mut std::ffi::c_void,
) -> StepResult {
    rpi_plugin_sdk::guard_or(StepResult::err(StbString::empty()), || {
        let Some(call) = CALLS
            .get(handle)
            .filter(|call| !call.cancelled.load(std::sync::atomic::Ordering::Acquire))
        else {
            return StepResult::err(StbString::from_string("desktop-docs call ended".into()));
        };
        let guide = *call.lock();
        StepResult::done(StbString::from_string(
            json!({"content":[{"type":"text","text":guide}]}).to_string(),
        ))
    })
}

extern "C" fn cancel(handle: StepHandle) {
    CALLS.cancel(handle);
}

extern "C" fn destroy(handle: StepHandle) {
    drop(CALLS.remove(handle));
}

fn append_guidance(event: &str) -> Option<String> {
    let event: Value = serde_json::from_str(event).ok()?;
    let base = event.get("systemPrompt")?.as_str()?;
    if event["clientSurface"] == "app" {
        const APP_MARKER: &str = "<rpi_work_app>";
        return (!base.contains(APP_MARKER)).then(|| format!(
            "{base}\n\n{APP_MARKER}\nThis turn was sent from WorkrPi App. For App controls, use app-docs when available and name the actual controls. Use app-tools for project and conversation context and verified project-relative file and current-conversation links. Return Markdown links for the user to tap. Use the session's existing tools for normal project work.\n</rpi_work_app>"
        ));
    }
    (!base.contains(MARKER)).then(|| format!("{base}\n\n{MARKER}\n{PROMPT}\n</rpi_work_desktop>"))
}

rpi_plugin_sdk::string_handler! {
    fn before_agent_start(event, out, _owner) {
        if let Some(prompt) = append_guidance(event) {
            out.write(json!({"systemPrompt": prompt}).to_string());
        }
        0
    }
}

rpi_plugin_sdk::export_plugin!(|api| {
    let Some(register) = api.register_tool else {
        return 1;
    };
    let schema = StableToolSchema {
        name: StbString::from_string(TOOL.into()),
        description: StbString::from_string("Read the bundled WorkrPi Desktop guide for projects, conversations, drafts, attachments, approvals, review, settings, plugin installation and native dependencies, collaboration, and reply formatting. Call for help using the desktop UI and configuring plugin dependencies. Request zh-CN for Chinese questions.".into()),
        parameters: StbString::from_string(r#"{"type":"object","properties":{"language":{"type":"string","enum":["en","zh-CN"],"default":"en"}},"additionalProperties":false}"#.into()),
    };
    let status = register(
        &raw const schema,
        execute,
        poll,
        cancel,
        destroy,
        free_string,
    );
    if status != 0 {
        return status;
    }
    let schema = tools::schema();
    let status = register(
        &raw const schema,
        tools::EXECUTE,
        tools::poll,
        tools::cancel,
        tools::destroy,
        free_string,
    );
    if status != 0 {
        return status;
    }
    // Older hosts reject the new metadata field and keep their existing
    // desktop resource set. Do not register unscoped App tools there.
    if mobile::scope(api, TOOL, "default") && mobile::scope(api, "desktop-tools", "default") {
        let status = mobile::register(api);
        if status != 0 {
            return status;
        }
    }
    api.register_before_agent_start.map_or(0, |register| {
        register(before_agent_start, free_string, api.user_data)
    })
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_help_defaults_to_english_and_supports_chinese() {
        assert!(guide_for("{}").starts_with("# WorkrPi desktop help"));
        assert_eq!(guide_for(r#"{"language":"en"}"#), GUIDE);
        assert!(guide_for(r#"{"language":"zh-CN"}"#).starts_with("# WorkrPi 桌面使用说明"));
    }

    #[test]
    fn adds_desktop_guidance_once_and_keeps_the_existing_prompt() {
        let base = "User prompt\nProject instructions\nAnother extension's guidance";
        let event = json!({"systemPrompt":base, "prompt":"User message"});
        let appended = append_guidance(&event.to_string()).unwrap();
        assert!(appended.starts_with(base));
        assert!(appended.contains("desktop-docs"));
        assert_eq!(appended.matches(MARKER).count(), 1);
        assert!(append_guidance(&json!({"systemPrompt":appended}).to_string()).is_none());
        assert!(append_guidance(r#"{"prompt":"User message"}"#).is_none());
    }
}
