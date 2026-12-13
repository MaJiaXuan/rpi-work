//! Display the command that the node expanded for the model. Never rewrite history.
use std::borrow::Cow;
use work_core::api::is_slash_name;

fn header(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text
        .strip_prefix("<skill name=\"")?
        .split_once("\" location=\"")?;
    (name.len() <= 128 && !name.contains(':') && is_slash_name(name)).then_some((name, rest))
}

/// Match the node's `format_skill_prompt` envelope only in the first user text block.
pub(super) fn invocation(text: &str) -> Option<String> {
    let (name, rest) = header(text)?;
    let (location, rest) = rest.split_once("\">\nReferences are relative to ")?;
    let (directory, "SKILL.md") = location.rsplit_once(['/', '\\'])? else {
        return None;
    };
    let directory = directory
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let body = rest.strip_prefix(&directory)?.strip_prefix(".\n\n")?;
    let (_, suffix) = body.split_once("\n</skill>")?;
    if suffix.is_empty() {
        return Some(format!("/skill:{name}"));
    }
    let instructions = suffix.strip_prefix("\n\n")?;
    Some(format!("/skill:{name} {instructions}"))
}

/// The node can truncate question and queue previews inside the location attribute.
#[must_use]
pub fn preview(text: &str) -> Cow<'_, str> {
    match header(text) {
        Some((name, _)) => Cow::Owned(invocation(text).unwrap_or_else(|| format!("/skill:{name}"))),
        None => Cow::Borrowed(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_full_native_envelopes_are_collapsed_in_messages() {
        let prompt = "<skill name=\"router\" location=\"/a&amp;b/router/SKILL.md\">\nReferences are relative to /a&b/router.\n\n# Private instructions\n</skill>";
        assert_eq!(invocation(prompt).as_deref(), Some("/skill:router"));
        assert_eq!(
            invocation(&format!("{prompt}\n\none\n  two\n\n</skill>")).as_deref(),
            Some("/skill:router one\n  two\n\n</skill>")
        );
        assert_eq!(
            preview("<skill name=\"router\" location=\"/home/…"),
            "/skill:router"
        );
        for text in [
            format!("quote {prompt}"),
            format!("{prompt} example"),
            prompt.replace("</skill>", ""),
            prompt.replace("SKILL.md", "notes.md"),
            prompt.replace("/a&b", "/other"),
            prompt.replace("router", "bad:name"),
        ] {
            assert_eq!(invocation(&text), None);
        }
    }
}
