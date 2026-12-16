use std::{
    collections::BTreeMap,
    io::Read as _,
    path::{Path, PathBuf},
    time::Duration,
};

use rpi_extcore::{host::HostSession, protocol::ApiCommand};
use serde_json::{Value, json};
use work_node_api::api::{
    NativeKind, NativeResource, NativeScope, SKILL_ENTRY_MAX_BYTES, SessionSlashCommands,
    SlashCommand, SlashCommandKind, is_slash_name, realtime::SessionConflict,
};

use super::{LocalError, LocalWorkspace, Service, WorkspaceError};

use super::resources::{conflict, invalid, plain_directory};

const GET_AVAILABLE_SKILLS: &str = "get_available_skills";
const MAX_EXPANDED_SKILL_PROMPT_BYTES: usize = 128 * 1024;

impl LocalWorkspace {
    pub async fn session_slash_commands(
        &self,
        id: &str,
    ) -> Result<SessionSlashCommands, WorkspaceError> {
        let lease = self.inner.lifecycle.read().await;
        super::local(self.lock().map(|_| ()))?;
        if self.contains_agent_session(id)? {
            return Ok(SessionSlashCommands::default());
        }
        let service = self.session_service(id)?;
        let _read = self.native_read(id).await?;
        let (_, host, _) = self.open_native_host(&service, id).await?;
        drop(lease);

        let reports_live_skills = host.supports_command(GET_AVAILABLE_SKILLS)
            || host.ready()["resourceState"]["enabled"] == true;
        let (extensions, packages, skills) = tokio::join!(
            command_list(
                &host,
                "get_commands",
                "execute_command",
                SlashCommandKind::Extension
            ),
            command_list(
                &host,
                "list_package_commands",
                "invoke_package_command",
                SlashCommandKind::Package
            ),
            self.skill_labels(&host, &service),
        );
        let skills_complete = reports_live_skills && skills.is_some();
        let incomplete =
            extensions.is_none() || packages.is_none() || reports_live_skills && !skills_complete;
        let mut catalog = SessionSlashCommands {
            commands: extensions
                .into_iter()
                .flatten()
                .chain(packages.into_iter().flatten())
                .collect(),
            incomplete,
            skills_complete,
            ..Default::default()
        };
        for (name, description) in skills.unwrap_or_default() {
            if reports_live_skills {
                catalog.commands.push(SlashCommand {
                    name: format!("skill:{name}"),
                    description,
                    kind: SlashCommandKind::Skill,
                    required_args: Vec::new(),
                });
            } else {
                if !description.is_empty() {
                    catalog.skill_descriptions.insert(name.clone(), description);
                }
                catalog.skill_suggestions.push(name);
            }
        }
        Ok(catalog)
    }

    pub(super) async fn expand_skill_command(
        &self,
        host: &HostSession,
        service: &Service,
        command: &mut ApiCommand,
    ) -> Result<bool, WorkspaceError> {
        let Some(text) = skill_prompt_text(command) else {
            return Ok(false);
        };
        let Some((name, instructions)) = text.as_str().and_then(parse_skill_invocation) else {
            return Ok(false);
        };
        let path = if host.ready()["resourceState"]["enabled"] == true {
            let state = host
                .resource_state()
                .await
                .map_err(|_| conflict(SessionConflict::SkillState.message()))?;
            state.body["loadedSkills"]
                .as_array()
                .and_then(|skills| skills.iter().find(|skill| skill["name"] == name))
                .and_then(|skill| skill["path"].as_str())
                .map(PathBuf::from)
        } else {
            // Older ordinary hosts do not report active skill paths.
            let catalog = self.catalog_for(service).await?;
            catalog
                .resources
                .iter()
                .filter(|resource| catalog_skill(resource) && resource.name == name)
                .max_by_key(|resource| resource.scope == NativeScope::Project)
                .and_then(|resource| resource.facts["path"].as_str())
                .map(|path| Path::new(path).join("SKILL.md"))
        };
        let Some(path) = path else {
            return Ok(false);
        };
        *text = Value::String(format_skill_prompt(name, &path, instructions)?);
        Ok(true)
    }

    async fn skill_labels(
        &self,
        host: &HostSession,
        service: &Service,
    ) -> Option<BTreeMap<String, String>> {
        let available = host.supports_command(GET_AVAILABLE_SKILLS);
        if available || host.ready()["resourceState"]["enabled"] == true {
            let (state, field) = if available {
                (
                    host.command(GET_AVAILABLE_SKILLS, json!({}), Duration::from_secs(3))
                        .await
                        .ok()?,
                    "skills",
                )
            } else {
                (host.resource_state().await.ok()?.body, "loadedSkills")
            };
            return Some(
                state[field]
                    .as_array()?
                    .iter()
                    .filter_map(|skill| {
                        let name = skill.as_str().or_else(|| skill["name"].as_str())?;
                        is_slash_name(name)
                            .then(|| (name.to_owned(), label_from_facts(skill).unwrap_or_default()))
                    })
                    .collect(),
            );
        }
        // Older ordinary hosts only expose the node's project and global inventory.
        let catalog = self.catalog_for(service).await.ok()?;
        tokio::task::spawn_blocking(move || catalog_skill_labels(catalog.resources))
            .await
            .ok()
    }
}

fn label(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(240)
            .collect()
    })
}

fn label_from_facts(facts: &Value) -> Option<String> {
    ["msg", "description"]
        .into_iter()
        .find_map(|key| facts[key].as_str().and_then(label))
}

fn catalog_skill_labels(resources: Vec<NativeResource>) -> BTreeMap<String, String> {
    // Resolve the same project override as expand_skill_command, even if its
    // metadata is missing. Never show the shadowed global skill's description.
    let mut selected = BTreeMap::new();
    for resource in resources.into_iter().filter(catalog_skill) {
        if is_slash_name(&resource.name)
            && (resource.scope == NativeScope::Project || !selected.contains_key(&resource.name))
        {
            selected.insert(resource.name, resource.facts);
        }
    }
    selected
        .into_iter()
        .map(|(name, facts)| {
            let description = label_from_facts(&facts).or_else(|| {
                let path = Path::new(facts["path"].as_str()?).join("SKILL.md");
                let source = read_skill(&path).ok()?;
                let (metadata, _) = parse_skill(&name, &source).ok()?;
                ["msg", "description"]
                    .into_iter()
                    .find_map(|key| metadata[key].as_str().and_then(label))
            });
            (name, description.unwrap_or_default())
        })
        .collect()
}

fn catalog_skill(resource: &NativeResource) -> bool {
    resource.kind == NativeKind::Skill
        && resource.facts["observed"]["files"]
            .as_array()
            .is_some_and(|files| files.iter().any(|file| file["path"] == "SKILL.md"))
}

fn skill_prompt_text(command: &mut ApiCommand) -> Option<&mut Value> {
    if !matches!(command.kind.as_str(), "prompt" | "queue_message") {
        return None;
    }
    if command.payload.contains_key("contentBlocks") {
        let first = command
            .payload
            .get_mut("contentBlocks")?
            .as_array_mut()?
            .first_mut()?;
        return (first["type"] == "text")
            .then(|| first.get_mut("text"))
            .flatten();
    }
    command.payload.get_mut("message")
}

fn parse_skill_invocation(text: &str) -> Option<(&str, &str)> {
    let input = text.trim_start().strip_prefix("/skill:")?;
    let boundary = input.find(char::is_whitespace).unwrap_or(input.len());
    let (name, instructions) = input.split_at(boundary);
    (name.len() <= 128 && !name.contains(':') && is_slash_name(name))
        .then_some((name, instructions.trim_start()))
}

fn read_skill(path: &Path) -> Result<String, WorkspaceError> {
    let bad_file = || conflict(SessionConflict::SkillFile.message());
    let too_large = || conflict(SessionConflict::SkillSize.message());
    let directory = path
        .parent()
        .filter(|_| path.is_absolute() && path.ends_with("SKILL.md"))
        .ok_or_else(bad_file)?;
    plain_directory(directory, false).map_err(|_| bad_file())?;
    let metadata = std::fs::symlink_metadata(path).map_err(|_| bad_file())?;
    if !metadata.is_file() {
        return Err(bad_file());
    }
    if metadata.len() > SKILL_ENTRY_MAX_BYTES as u64 {
        return Err(too_large());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(bad_file());
        }
    }
    let mut source = String::new();
    std::fs::File::open(path)
        .map_err(|_| bad_file())?
        .take(SKILL_ENTRY_MAX_BYTES as u64 + 1)
        .read_to_string(&mut source)
        .map_err(|_| bad_file())?;
    if source.len() > SKILL_ENTRY_MAX_BYTES {
        return Err(too_large());
    }
    Ok(source.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}

fn parse_skill<'a>(
    name: &str,
    source: &'a str,
) -> Result<(yaml_serde::Value, &'a str), WorkspaceError> {
    let bad_format = || conflict(SessionConflict::SkillFormat.message());
    let (header, body) = source
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .ok_or_else(bad_format)?;
    let metadata: yaml_serde::Value = yaml_serde::from_str(header).map_err(|_| bad_format())?;
    if metadata["name"].as_str() != Some(name) {
        return Err(conflict(SessionConflict::SkillName.message()));
    }
    Ok((metadata, body.trim()))
}

fn format_skill_prompt(
    name: &str,
    path: &Path,
    instructions: &str,
) -> Result<String, WorkspaceError> {
    let source = read_skill(path)?;
    let (_, body) = parse_skill(name, &source)?;
    let directory = path
        .parent()
        .ok_or_else(|| conflict(SessionConflict::SkillFile.message()))?;
    let location = path
        .display()
        .to_string()
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut prompt = format!(
        "<skill name=\"{name}\" location=\"{location}\">\nReferences are relative to {}.\n\n{}\n</skill>",
        directory.display(),
        body
    );
    if !instructions.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(instructions);
    }
    if prompt.len() > MAX_EXPANDED_SKILL_PROMPT_BYTES {
        return Err(invalid(
            "The skill and additional instructions exceed the prompt text limit.",
        ));
    }
    Ok(prompt)
}

async fn command_list(
    host: &HostSession,
    read: &str,
    execute: &str,
    kind: SlashCommandKind,
) -> Option<Vec<SlashCommand>> {
    if !host.supports_command(read) || !host.supports_command(execute) {
        return Some(Vec::new());
    }
    let data = host
        .command(read, json!({}), Duration::from_secs(3))
        .await
        .ok()?;
    Some(
        data["commands"]
            .as_array()?
            .iter()
            .filter_map(|entry: &Value| {
                let name = entry["name"].as_str()?.trim_start_matches('/');
                if !is_slash_name(name)
                    || kind == SlashCommandKind::Package && entry["kind"] != "prompt"
                {
                    return None;
                }
                let required_args = entry["args"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, schema)| schema["required"] == true)
                    .map(|(name, _)| name.clone())
                    .collect();
                Some(SlashCommand {
                    name: name.into(),
                    description: entry["description"].as_str().unwrap_or_default().into(),
                    kind,
                    required_args,
                })
            })
            .collect(),
    )
}

pub(super) fn validate_invocation(kind: &str, payload: &Value) -> Result<(), LocalError> {
    let valid = payload.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|key| matches!(key.as_str(), "type" | "id" | "command" | "args"))
            && payload["command"].as_str().is_some_and(is_slash_name)
            && fields.get("args").is_none_or(|args| {
                if kind == "execute_command" {
                    args.is_string()
                } else {
                    args.as_object()
                        .is_some_and(|args| args.values().all(Value::is_string))
                }
            })
    });
    if valid {
        Ok(())
    } else {
        Err(LocalError::InvalidInput(
            "invalid slash command invocation".into(),
        ))
    }
}

#[cfg(test)]
mod skill_invocation_tests {
    use super::*;

    #[test]
    fn suggestions_prefer_project_skill_metadata_without_exposing_body_or_path() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let skill = |scope, name: &str| NativeResource {
            name: name.into(),
            reference: String::new(),
            scope,
            kind: NativeKind::Skill,
            facts: json!({"path":root.path(), "observed":{"files":[{"path":"SKILL.md"}]}}),
        };
        let mut global = skill(NativeScope::Global, "review");
        global.facts["description"] = json!("global");
        let project = skill(NativeScope::Project, "review");
        let path = root.path().join("SKILL.md");
        std::fs::write(&path,"---\nname: review\nmsg: |\n  检查\n  代码\ndescription: fallback\n---\nPrivate instructions.").unwrap();
        for resources in [
            vec![global.clone(), project.clone()],
            vec![project.clone(), global.clone()],
        ] {
            let labels = catalog_skill_labels(resources);
            assert_eq!(labels.len(), 1);
            assert_eq!(labels["review"], "检查 代码");
        }
        std::fs::write(
            &path,
            "---\nname: review\nmsg: '  '\ndescription: 代码审查\n---\nPrivate instructions.",
        )
        .unwrap();
        assert_eq!(
            catalog_skill_labels(vec![project.clone()])["review"],
            "代码审查"
        );
        std::fs::write(
            &path,
            "---\nname: other\nmsg: wrong skill\n---\nPrivate instructions.",
        )
        .unwrap();
        assert!(catalog_skill_labels(vec![project, global])["review"].is_empty());
        assert_eq!(
            label_from_facts(&json!({"msg":"  说明 ","description":"fallback"})).as_deref(),
            Some("说明")
        );
    }

    #[test]
    fn recognizes_only_a_leading_skill_name_and_preserves_internal_whitespace() {
        assert_eq!(
            parse_skill_invocation(" /skill:review\nfirst\n\n  second"),
            Some(("review", "first\n\n  second"))
        );
        assert_eq!(
            parse_skill_invocation("/skill:review"),
            Some(("review", ""))
        );
        for input in [
            "/skill:",
            "/skill:../review",
            "/skill:review:extra",
            "See /skill:review",
        ] {
            assert_eq!(parse_skill_invocation(input), None);
        }
    }

    #[test]
    fn only_targets_the_leading_ordered_text_or_native_queue_message() {
        let mut prompt: ApiCommand = serde_json::from_value(json!({"type":"prompt", "contentBlocks":[
            {"type":"text","text":"/skill:review notes"}, {"type":"text","text":"original attachment caption"}
        ]})).unwrap();
        *skill_prompt_text(&mut prompt).unwrap() = json!("expanded");
        assert_eq!(
            prompt.payload["contentBlocks"][1]["text"],
            "original attachment caption"
        );
        let mut queue: ApiCommand = serde_json::from_value(
            json!({"type":"queue_message","message":"/skill:review","deliverAs":"followUp"}),
        )
        .unwrap();
        assert_eq!(skill_prompt_text(&mut queue).unwrap(), "/skill:review");
    }

    #[test]
    fn expands_skill_body_and_rejects_a_mismatched_name_or_oversized_file() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let path = root.path().join("SKILL.md");
        std::fs::write(
            &path,
            "\u{feff}---\r\nname: review\r\ndescription: fixture\r\n---\r\nBody.\r\n",
        )
        .unwrap();
        let expanded = format_skill_prompt("review", &path, "one\n  two").unwrap();
        assert!(expanded.starts_with("<skill name=\"review\""));
        assert!(expanded.contains("References are relative to "));
        assert!(expanded.ends_with("Body.\n</skill>\n\none\n  two"));
        let rejects = |name, reason: SessionConflict| {
            let error = format_skill_prompt(name, &path, "").unwrap_err();
            assert!(
                matches!(error, WorkspaceError::Local(LocalError::Service {message, ..}) if message == reason.message())
            );
        };
        rejects("other", SessionConflict::SkillName);
        std::fs::write(&path, "no front matter").unwrap();
        rejects("review", SessionConflict::SkillFormat);
        std::fs::write(&path, "x".repeat(SKILL_ENTRY_MAX_BYTES + 1)).unwrap();
        rejects("review", SessionConflict::SkillSize);
        std::fs::remove_file(&path).unwrap();
        rejects("review", SessionConflict::SkillFile);
    }
}
