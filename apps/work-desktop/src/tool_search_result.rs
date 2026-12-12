use std::borrow::Cow;

use gpui::{Context, Div, div, prelude::*, px};
use serde_json::Value;
use work_viewmodel::conversation::markdown::safe_href;

use super::{Shell, ToolOutput};
use crate::shell::{
    rich_text::CODE_FONT,
    tool_files::{FileButton, FileLocation, parse_grep_line},
};

struct Hit<'a> {
    title: &'a str,
    location: Option<FileLocation>,
    url: Option<String>,
    excerpt: &'a str,
    context: bool,
}

fn grep_hit(line: &str) -> Option<Hit<'_>> {
    let (path, number, excerpt, context) = parse_grep_line(line)?;
    Some(Hit {
        title: path,
        location: Some(FileLocation {
            path: path.to_owned(),
            line: Some(number),
        }),
        url: None,
        excerpt,
        context,
    })
}

fn web_hits(value: &Value) -> Option<Vec<Hit<'_>>> {
    value["results"]
        .as_array()?
        .iter()
        .map(|item| {
            let title = item["title"]
                .as_str()
                .filter(|text| !text.trim().is_empty())?;
            let url = item["url"].as_str()?;
            Some(Hit {
                title,
                location: None,
                url: safe_href(url),
                excerpt: item["snippet"].as_str().unwrap_or_default(),
                context: false,
            })
        })
        .collect()
}

fn web_text(raw: &str) -> Option<Vec<Hit<'_>>> {
    let (heading, remainder) = raw.split_once('\n').unwrap_or((raw, ""));
    let (count, _) = heading
        .strip_prefix("Found ")?
        .split_once(" web reference(s) for ")?;
    let count = count.parse::<usize>().ok()?;
    let hits: Option<Vec<_>> = remainder
        .trim()
        .split("\n\n- ")
        .filter(|chunk| !chunk.is_empty())
        .map(|chunk| {
            let mut lines = chunk.strip_prefix("- ").unwrap_or(chunk).splitn(3, '\n');
            let (_, title) = lines.next()?.strip_prefix('[')?.split_once("] ")?;
            let url = safe_href(lines.next()?.trim())?;
            Some(Hit {
                title,
                location: None,
                url: Some(url),
                excerpt: lines.next().unwrap_or_default().trim(),
                context: false,
            })
        })
        .collect();
    hits.filter(|hits| hits.len() == count)
}

fn file_hits(text: &str) -> Option<Vec<Hit<'_>>> {
    if text == "No files found matching pattern" {
        return Some(Vec::new());
    }
    text.lines()
        .map(|path| {
            if path.trim().is_empty() || path.contains(char::is_control) || path.starts_with('[') {
                return None;
            }
            Some(Hit {
                title: path,
                location: (!path.ends_with('/')).then(|| FileLocation {
                    path: path.to_owned(),
                    line: None,
                }),
                url: None,
                excerpt: "",
                context: false,
            })
        })
        .collect()
}

fn code_hits(value: &Value) -> Option<Vec<Hit<'_>>> {
    value
        .as_array()
        .or_else(|| value["results"].as_array())?
        .iter()
        .map(|item| {
            let title = item["name"].as_str()?;
            let path = item["file"].as_str().or_else(|| item["path"].as_str())?;
            let line = item["line"]
                .as_u64()
                .and_then(|line| u32::try_from(line).ok())
                .filter(|&line| line > 0);
            Some(Hit {
                title,
                location: Some(FileLocation {
                    path: path.to_owned(),
                    line,
                }),
                url: None,
                excerpt: item["kind"].as_str().unwrap_or_default(),
                context: false,
            })
        })
        .collect()
}

fn message_hits(text: &str) -> Option<Vec<Hit<'_>>> {
    let mut lines = text.lines();
    let header = lines.next()?;
    let (count, _) = header
        .split_once(" messages contain ")
        .or_else(|| header.split_once(" message contains "))?;
    count.parse::<usize>().ok()?;
    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (id, _) = line.trim_start().split_once(" (in ")?;
            id.parse::<u64>().ok()?;
            let (_, excerpt) = line.split_once(" · ")?;
            Some(Hit {
                title: id,
                location: None,
                url: None,
                excerpt,
                context: false,
            })
        })
        .collect()
}

fn search_root(arguments: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(arguments).ok()?;
    Some(value["path"].as_str().unwrap_or(".").to_owned())
}

fn destination(path: &str, root: &str) -> Option<String> {
    if matches!(root, "." | "" | "./")
        || path.starts_with('/')
        || path.as_bytes().get(1) == Some(&b':')
    {
        return Some(path.to_owned());
    }
    // A grep root may name a file. Only resolve nested results when the
    // caller explicitly supplied a directory; preserve ambiguous hits as text.
    root.ends_with(['/', '\\']).then(|| format!("{root}{path}"))
}

pub(super) fn render(shell: &Shell, output: ToolOutput<'_>, cx: &Context<Shell>) -> Option<Div> {
    let text = output.text.trim();
    let (body, notice) = text
        .rsplit_once("\n\n")
        .filter(|(_, note)| {
            note.starts_with('[') && note.ends_with(']') && note.contains("limit reached")
        })
        .map_or((text, None), |(body, note)| (body, Some(note)));
    let root = search_root(output.arguments);
    let json = (matches!(output.name, "codegraph_search" | "web_search" | "websearch")
        && text.len() < 1024 * 1024
        && text.starts_with(['{', '[']))
    .then(|| serde_json::from_str::<Value>(text).ok())
    .flatten();
    let details = output
        .details
        .filter(|details| !details.is_null())
        .or(json.as_ref());
    let hits = match output.name {
        "grep" | "rg" if body == "No matches found" => Vec::new(),
        "grep" | "rg" => body.lines().map(grep_hit).collect::<Option<Vec<_>>>()?,
        "find" | "glob" => file_hits(body)?,
        "codegraph_search" => code_hits(details?)?,
        "websearch" | "web_search" => details.and_then(web_hits).or_else(|| web_text(text))?,
        "search" => details
            .and_then(web_hits)
            .or_else(|| details.and_then(code_hits))
            .or_else(|| message_hits(body))
            .or_else(|| body.lines().map(grep_hit).collect::<Option<Vec<_>>>())?,
        _ => return None,
    };
    if body.is_empty() && details.is_none() {
        return None;
    }
    let palette = shell.palette;
    if hits.is_empty() {
        return Some(shell.text(shell.tr("没有匹配结果", "No matches"), 12.0, palette.muted));
    }
    let remaining = hits.len().saturating_sub(60);
    let rows = hits.into_iter().take(60).enumerate().map(|(i, hit)| {
        let path = hit.location.as_ref().map(|location| {
            location
                .line
                .map_or(Cow::Borrowed(location.path.as_str()), |line| {
                    Cow::Owned(format!("{}:{line}", location.path))
                })
        });
        let label = path.as_deref().unwrap_or(hit.title);
        let clickable = hit.location.as_ref().and_then(|location| {
            let path = match output.name {
                "codegraph_search"
                    if !location.path.starts_with('/')
                        && location.path.as_bytes().get(1) != Some(&b':') =>
                {
                    return None;
                }
                "codegraph_search" => location.path.clone(),
                "find" => {
                    let root = root.as_deref()?;
                    let directory = if root.is_empty() {
                        ".".to_owned()
                    } else {
                        format!("{}/", root.trim_end_matches(['/', '\\']))
                    };
                    destination(&location.path, &directory)?
                }
                _ => destination(&location.path, root.as_deref()?)?,
            };
            shell.tool_file_button(
                ("result-path", i),
                &FileLocation {
                    path,
                    line: location.line,
                },
                FileButton::ProjectLocation,
                cx,
            )
        });
        let heading = if let Some(url) = hit.url {
            let button = shell.navigation_control(
                shell
                    .button(("search-link", i), "")
                    .h(px(24.0))
                    .px_0()
                    .justify_start()
                    .gap_1()
                    .min_w_0(),
                shell.layout.overlay.is_none(),
            );
            shell
                .navigation_tooltip(button, url.clone())
                .on_click(move |_, _, cx| cx.open_url(&url))
                .child(
                    shell
                        .text(hit.title.to_owned(), 13.0, palette.info)
                        .min_w_0()
                        .line_clamp(1)
                        .truncate(),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .when(
                    hit.title
                        != hit
                            .location
                            .as_ref()
                            .map_or(hit.title, |location| location.path.as_str()),
                    |row| row.child(shell.text(hit.title.to_owned(), 13.0, palette.text)),
                )
                .child(clickable.map_or_else(
                    || {
                        shell
                            .text(
                                label.to_owned(),
                                12.0,
                                if hit.context {
                                    palette.muted
                                } else {
                                    palette.text
                                },
                            )
                            .font_family(CODE_FONT)
                            .min_w_0()
                            .truncate()
                            .into_any_element()
                    },
                    IntoElement::into_any_element,
                ))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .px_2()
            .py_1()
            .when(i != 0, |row| row.border_t_1().border_color(palette.line))
            .child(heading)
            .when(!hit.excerpt.trim().is_empty(), |row| {
                row.child(
                    shell
                        .text(
                            hit.excerpt.to_owned(),
                            12.0,
                            if hit.context {
                                palette.muted
                            } else {
                                palette.text
                            },
                        )
                        .when(hit.location.is_some(), |text| text.font_family(CODE_FONT)),
                )
            })
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(palette.line)
                    .bg(palette.subtle)
                    .children(rows),
            )
            .children(notice.map(|note| shell.text(note.to_owned(), 11.0, palette.muted)))
            .when(remaining > 0, |view| {
                view.child(shell.text(
                    format!("+{remaining} · {}", shell.tr("原始输出", "Raw output")),
                    11.0,
                    palette.muted,
                ))
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_grep_context_and_windows_drive_are_preserved() {
        let hit = grep_hit("C:\\work\\src\\lib.rs:42: let value = 1;").unwrap();
        assert_eq!(hit.location.unwrap().line, Some(42));
        assert_eq!(hit.excerpt, "let value = 1;");
        assert!(grep_hit("src/lib.rs-41- fn task() {").unwrap().context);
        let context = grep_hit("src/lib.rs-41- see README.md:99: example").unwrap();
        assert!(context.context);
        assert_eq!(context.title, "src/lib.rs");
        assert_eq!(context.location.unwrap().line, Some(41));
        assert_eq!(context.excerpt, "see README.md:99: example");
        assert!(grep_hit("No matches found").is_none());
        assert!(destination("lib.rs", "src/lib.rs").is_none());
        assert_eq!(destination("lib.rs", "src/").as_deref(), Some("src/lib.rs"));
    }

    #[test]
    fn web_links_require_safe_urls_and_legacy_text_preserves_snippets() {
        let value = serde_json::json!({"results":[{"title":"Search result","url":"file:///private","snippet":"Some text"}]});
        assert!(web_hits(&value).unwrap()[0].url.is_none());
        let hits = web_text("Found 1 web reference(s) for \"rpi\":\n\n- [wikipedia] Workbench\n  https://example.test/help\n  Read more\n").unwrap();
        assert_eq!(hits[0].excerpt, "Read more");
        assert!(
            web_text("Found 0 web reference(s) for \"rpi\":")
                .unwrap()
                .is_empty()
        );
        let history =
            message_hits("1 message contains \"plan\"\n42 (in 32+16) · 2026-01-01 · plan details")
                .unwrap();
        assert_eq!(history[0].title, "42");
    }
}
