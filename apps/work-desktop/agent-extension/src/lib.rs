//! Bundled `WorkrPi` workbench operations and offline help.
mod tools;

use rpi_plugin_sdk::{
    StableToolSchema, StbString, StepHandle, StepResult, ToolPartialCb, callbacks::free_string,
    handles::ToolHandles,
};
use serde_json::{Value, json};

const TOOL: &str = "desktop-docs";
const GUIDE: &str = include_str!("desktop-docs.md");
const GUIDE_ZH: &str = include_str!("desktop-docs.zh-CN.md");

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
    status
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
}
