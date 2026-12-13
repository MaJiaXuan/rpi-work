//! V1 peers strictly decode error codes and fields. Only these fixed messages
//! can cross the node boundary as conflict details. Never forward host text,
//! prompt content, filenames supplied by users or arbitrary peer diagnostics.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionConflict {
    SkillState,
    SkillFile,
    SkillFormat,
    SkillName,
    SkillSize,
    SavedModel,
    SavedSelection,
    ResourcesPending,
    Busy,
    Changed,
    Other,
}

impl SessionConflict {
    pub const fn message(self) -> &'static str {
        match self {
            Self::SkillState => {
                "Could not verify the session's loaded skills. Try again when the host is ready."
            }
            Self::SkillFile => "The selected skill could not be read as a bounded SKILL.md file.",
            Self::SkillFormat => "The selected SKILL.md has invalid YAML front matter.",
            Self::SkillName => "The name in SKILL.md does not match the requested skill.",
            Self::SkillSize => "The selected SKILL.md exceeds the 64 KiB limit.",
            Self::SavedModel => {
                "The saved provider or model is unavailable. Choose a model to continue."
            }
            Self::SavedSelection => "Could not read the saved session selection",
            Self::ResourcesPending => "Session resource changes are pending or blocked.",
            Self::Busy => "Session is busy",
            Self::Changed => "Session host changed while reading the transcript",
            Self::Other => "Session state conflict. Reload the conversation and check its history.",
        }
    }

    pub fn from_message(message: &str) -> Self {
        match message {
            "Native session is in use" => Self::Busy,
            "The host did not confirm the requested provider and model" => Self::SavedModel,
            "resource operation pending or blocked; retry the same operation explicitly" => {
                Self::ResourcesPending
            }
            _ => [
                Self::SkillState,
                Self::SkillFile,
                Self::SkillFormat,
                Self::SkillName,
                Self::SkillSize,
                Self::SavedModel,
                Self::SavedSelection,
                Self::ResourcesPending,
                Self::Busy,
                Self::Changed,
            ]
            .into_iter()
            .find(|reason| reason.message() == message)
            .unwrap_or(Self::Other),
        }
    }
}
