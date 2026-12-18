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

fn capabilities() -> Value {
    json!({"actions":[
        {"id":"capabilities","description":"List read-only App actions and supported parameters."},
        {"id":"context","description":"Read the project and conversation for the running turn."},
        {"id":"files.resolve","arguments":{"path":"project-relative file path","line":"optional positive source line"},
         "description":"Verify a file in this project and return a link for the user to open in WorkrPi App."}
    ]})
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
        Some("capabilities") => Ok(capabilities()),
        Some("context") => Ok(
            json!({"client":"app","transport":"app-https","projectPath":host["cwd"],"sessionId":host["sessionId"]}),
        ),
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
            "Read App capabilities and current project/session context, or verify a project file and return its link. Call capabilities for actions and arguments.",
            r#"{"type":"object","required":["action"],"properties":{"action":{"type":"string","enum":["capabilities","context","files.resolve"]},"arguments":{"type":"object"}},"additionalProperties":false}"#,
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
