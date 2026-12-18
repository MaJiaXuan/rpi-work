//! Read-only WorkrPi App assistance for a native session.
use rpi_plugin_sdk::{
    PluginApi, StableToolSchema, StbString, StbStringRef, StepHandle, StepResult, ToolPartialCb,
    callbacks::free_string, handles::ToolHandles,
};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path, sync::atomic::Ordering};

const HELP_EN: &str = include_str!("app-docs.md");
const HELP_ZH: &str = include_str!("app-docs.zh-CN.md");
const DOCS: &str = "app-docs";
const TOOLS: &str = "app-tools";
const MAX_PREVIEW_BYTES: u64 = 1024 * 1024;

pub(super) fn scope(api: &PluginApi, name: &str, client: &str) -> bool {
    let Some(register) = api.register_tool_prompt else {
        return false;
    };
    let metadata = json!({"clientSurfaces":[client]}).to_string();
    register(
        StbStringRef::from_str(name),
        StbStringRef::from_str(&metadata),
    ) == 0
}

fn capabilities(host: &Value) -> Value {
    let mut actions = vec![
        json!({"id":"capabilities","description":"List the read-only actions and reported App features."}),
        json!({"id":"context","description":"Read the project and conversation for the running turn."}),
        json!({"id":"files.resolve","arguments":{"path":"project-relative file path","line":"optional positive source line"},
            "description":"Verify a project file and return a link for the user to open in WorkrPi App."}),
    ];
    // The version report was introduced with these features. Older App builds
    // omit it, so their exact UI capabilities are unknown.
    let features = host["clientVersion"].as_str().map(|_| {
        actions.push(json!({"id":"sessions.resolve","description":"Return an in-App link to the current conversation."}));
        ["markdownPreview", "sourceLineLinks", "sameFolderFileNavigation", "sessionLinks"]
    });
    json!({"appVersion":host["clientVersion"],"features":features,"actions":actions})
}

fn session_link(host: &Value, args: &Value) -> Result<Value, &'static str> {
    if host["clientVersion"].as_str().is_none() {
        return Err("This App did not report support for conversation links");
    }
    let id = host["sessionId"]
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        })
        .ok_or("The runtime has no conversation link for this turn")?;
    if args
        .get("sessionId")
        .is_some_and(|requested| requested.as_str() != Some(id))
    {
        return Err("Only the current conversation can be verified");
    }
    Ok(json!({"sessionId":id,"linkPath":format!("workrpi://session/{id}")}))
}

fn browseable(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains(['\\', ':'])
        && !path.contains(char::is_control)
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !matches!(
                    part.to_ascii_lowercase().as_str(),
                    ".git" | ".rpi" | "node_modules" | "target" | ".deploy"
                )
                && !part.to_ascii_lowercase().starts_with(".env")
        })
}

fn resolve(root: &Path, args: &Value) -> Result<Value, &'static str> {
    let path = args["path"]
        .as_str()
        .filter(|p| browseable(p))
        .ok_or("Expected a browsable project-relative path")?;
    let line = args
        .get("line")
        .map(|value| {
            value
                .as_u64()
                .filter(|line| *line > 0 && *line <= MAX_PREVIEW_BYTES)
                .ok_or("Invalid source line")
        })
        .transpose()?;
    let missing = |_| "Could not resolve this file in the current project";
    let root = root.canonicalize().map_err(missing)?;
    let actual = root.join(path).canonicalize().map_err(missing)?;
    let relative = actual
        .strip_prefix(&root)
        .ok()
        .and_then(Path::to_str)
        .map(|p| p.replace('\\', "/"))
        .filter(|p| browseable(p))
        .ok_or("File is outside the browsable project")?;
    let metadata = actual.metadata().map_err(missing)?;
    if !metadata.is_file() {
        return Err("Expected a regular file");
    }
    if let Some(line) = line {
        if metadata.len() > MAX_PREVIEW_BYTES {
            return Err("File is too large to check a source line");
        }
        let mut text = String::new();
        fs::File::open(&actual)
            .map_err(missing)?
            .take(MAX_PREVIEW_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|_| "Could not read source lines as UTF-8")?;
        if text.len() as u64 > MAX_PREVIEW_BYTES
            || text.lines().count() < line as usize
            || text.contains('\0')
        {
            return Err("Source line is unavailable");
        }
    }
    let mut link = String::new();
    use std::fmt::Write as _;
    for byte in relative.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            link.push(char::from(byte));
        } else {
            write!(link, "%{byte:02X}").expect("writing into a string succeeds");
        }
    }
    if let Some(line) = line {
        write!(link, "#L{line}").expect("writing into a string succeeds");
    }
    Ok(json!({"path":relative,"line":line,"linkPath":link}))
}

fn query(params: &str) -> Result<Value, &'static str> {
    let input: Value = serde_json::from_str(params).map_err(|_| "Invalid App tool input")?;
    let host = &input[rpi_plugin_sdk::HOST_CONTEXT_KEY];
    match input["action"].as_str() {
        Some("capabilities") => Ok(capabilities(host)),
        Some("context") => Ok(
            json!({"client":"app","transport":"app-https","appVersion":host["clientVersion"],"projectPath":host["cwd"],"sessionId":host["sessionId"]}),
        ),
        Some("sessions.resolve") => session_link(host, &input["arguments"]),
        Some("files.resolve") => {
            let cwd = host["cwd"]
                .as_str()
                .filter(|path| Path::new(path).is_absolute())
                .ok_or("The session has no project directory")?;
            resolve(Path::new(cwd), &input["arguments"])
        }
        _ => Err("Unknown App action"),
    }
}

static CALLS: ToolHandles<Result<String, &'static str>> = ToolHandles::new();

rpi_plugin_sdk::execute_handler! {
    fn docs(_id, params) {
        let language = serde_json::from_str::<Value>(&params.to_string_lossy()).ok();
        let help = if language.as_ref().is_some_and(|args| args["language"] == "zh-CN") { HELP_ZH } else { HELP_EN };
        CALLS.insert(Ok(help.into()))
    }
}

rpi_plugin_sdk::execute_handler! {
    fn tools(_id, params) {
        CALLS.insert(query(&params.to_string_lossy()).map(|value| value.to_string()))
    }
}

extern "C" fn poll(
    handle: StepHandle,
    _: Option<ToolPartialCb>,
    _: *mut std::ffi::c_void,
) -> StepResult {
    rpi_plugin_sdk::guard_or(StepResult::err(StbString::empty()), || {
        let Some(call) = CALLS
            .get(handle)
            .filter(|call| !call.cancelled.load(Ordering::Acquire))
        else {
            return StepResult::err(StbString::from_string("App tool call ended".into()));
        };
        match &*call.lock() {
            Ok(text) => StepResult::done(StbString::from_string(
                json!({"content":[{"type":"text","text":text}]}).to_string(),
            )),
            Err(message) => StepResult::err(StbString::from_string((*message).into())),
        }
    })
}
extern "C" fn cancel(handle: StepHandle) {
    CALLS.cancel(handle);
}
extern "C" fn destroy(handle: StepHandle) {
    drop(CALLS.remove(handle));
}

pub(super) fn register(api: &PluginApi) -> i32 {
    let Some(register) = api.register_tool else {
        return 1;
    };
    for (name, description, parameters, run) in [
        (
            DOCS,
            "Read the bundled WorkrPi App guide. Use zh-CN for Chinese questions.",
            r#"{"type":"object","properties":{"language":{"type":"string","enum":["en","zh-CN"]}},"additionalProperties":false}"#,
            docs as rpi_plugin_sdk::ToolExecuteFn,
        ),
        (
            TOOLS,
            "Read App capabilities and current project/session context, or return verified project-file and current-conversation links. Call capabilities for actions and arguments.",
            r#"{"type":"object","required":["action"],"properties":{"action":{"type":"string","enum":["capabilities","context","files.resolve","sessions.resolve"]},"arguments":{"type":"object"}},"additionalProperties":false}"#,
            tools as rpi_plugin_sdk::ToolExecuteFn,
        ),
    ] {
        let schema = StableToolSchema {
            name: StbString::from_string(name.into()),
            description: StbString::from_string(description.into()),
            parameters: StbString::from_string(parameters.into()),
        };
        let status = register(&raw const schema, run, poll, cancel, destroy, free_string);
        if status != 0 {
            return status;
        }
        if !scope(api, name, "app") {
            return 1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announces_session_links_only_for_reporting_clients() {
        let old = json!({"sessionId":"conversation-1"});
        assert!(capabilities(&old)["features"].is_null());
        assert!(session_link(&old, &Value::Null).is_err());
        let current = json!({"sessionId":"conversation-1","clientVersion":"0.1.67"});
        assert_eq!(capabilities(&current)["appVersion"], "0.1.67");
        assert_eq!(
            session_link(&current, &Value::Null).unwrap()["linkPath"],
            "workrpi://session/conversation-1"
        );
        assert!(session_link(&current, &json!({"sessionId":"other"})).is_err());
    }

    #[test]
    fn resolves_encoded_links_and_rejects_restricted_files() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("a #.md"), "title\nbody\n").unwrap();
        let link = resolve(project.path(), &json!({"path":"a #.md","line":2})).unwrap();
        assert_eq!(link["linkPath"], "a%20%23.md#L2");
        assert!(resolve(project.path(), &json!({"path":"a #.md","line":3})).is_err());
        for path in [
            "../a #.md",
            ".env.local",
            ".git/config",
            "/tmp/file",
            "target/out",
        ] {
            assert!(
                resolve(project.path(), &json!({"path":path})).is_err(),
                "{path}"
            );
        }
        #[cfg(unix)]
        {
            let outside = tempfile::NamedTempFile::new().unwrap();
            std::os::unix::fs::symlink(outside.path(), project.path().join("escape")).unwrap();
            assert!(resolve(project.path(), &json!({"path":"escape"})).is_err());
        }
    }
}
