//! Bounded, renderer-independent Markdown presentation. Never emit HTML strings,
//! remote image sources, arbitrary attributes or platform/file actions. This is
//! public answer formatting, not message identity or execution state.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde::Serialize;

use super::code_tokens;

mod details;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_EVENTS: usize = 32_768;
const MAX_DEPTH: usize = 48;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownView {
    pub nodes: Vec<Node>,
    pub copy_text: String,
    /// Complexity fallback preserves the entire original as escaped plain text.
    pub plain: bool,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Node {
    Text {
        text: String,
    },
    Element {
        tag: Element,
        children: Vec<Self>,
        #[serde(skip_serializing_if = "Option::is_none")]
        start: Option<u64>,
    },
    Link {
        /// An explicit HTTP(S) destination, safe to hand to a browser.
        href: Option<String>,
        /// An untrusted file reference, possibly absolute. The node decides
        /// whether the file exists and is browsable.
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        children: Vec<Self>,
    },
    Image {
        alt: String,
        #[serde(skip)]
        href: Option<String>,
        /// Only an explicit document renderer may resolve an image inside a project.
        #[serde(skip)]
        project_path: Option<String>,
    },
    Details {
        summary: String,
        open: bool,
        #[serde(skip)]
        offset: usize,
        children: Vec<Self>,
    },
    CodeBlock {
        code: String,
        language: String,
        tokens: Vec<CodeToken>,
    },
    Task {
        checked: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Element {
    Div,
    P,
    H1,
    H2,
    H3,
    H4,
    H5,
    H6,
    Blockquote,
    Ul,
    Ol,
    Li,
    Em,
    Strong,
    Del,
    Code,
    Span,
    Br,
    Hr,
    Table,
    Thead,
    Tbody,
    Tr,
    Th,
    Td,
}

#[derive(Debug, Serialize)]
pub struct CodeToken {
    pub text: String,
    pub class: &'static str,
}

impl Node {
    fn element(tag: Element) -> Self {
        Self::Element {
            tag,
            children: Vec::new(),
            start: None,
        }
    }

    fn children_mut(&mut self) -> Option<&mut Vec<Self>> {
        match self {
            Self::Element { children, .. }
            | Self::Details { children, .. }
            | Self::Link { children, .. } => Some(children),
            _ => None,
        }
    }
}

/// Only explicit HTTP(S) links may navigate, on a user gesture. Relative paths,
/// credentials, controls, backslashes and external application schemes cannot
/// gain file/platform capabilities by appearing inside an answer.
#[must_use]
pub fn safe_href(value: &str) -> Option<String> {
    if value.contains('\\') || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && value.split_once("://").is_some_and(|(scheme, authority)| {
            scheme.eq_ignore_ascii_case(url.scheme()) && !authority.starts_with('/')
        })
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

/// Strict relative paths for callers that cannot resolve checkout references.
#[must_use]
pub fn safe_project_path(value: &str) -> Option<String> {
    if value.is_empty() || value.len() > 4096 {
        return None;
    }
    if value.contains(['\\', ':', '#'])
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
        || value.starts_with('/')
    {
        return None;
    }
    value
        .split('/')
        .all(|part| !part.is_empty() && part != "." && part != ".." && !hidden(part))
        .then(|| value.to_owned())
}

/// A message can suggest a location, never authorize it. Absolute references
/// must go through the executing node's checkout-aware reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReference {
    pub path: String,
    pub line: Option<u32>,
}

impl FileReference {
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        if value.len() > 4096
            || value.contains(char::is_control)
            || value.starts_with('~')
            || value.starts_with(".//")
        {
            return None;
        }
        let (path, line) = match value.rsplit_once("#L").or_else(|| value.rsplit_once(':')) {
            Some((path, n)) if n.bytes().all(|b| b.is_ascii_digit()) => {
                (path, Some(n.parse::<u32>().ok().filter(|n| *n > 0)?))
            }
            _ => (value, None),
        };
        let windows = path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && (path.get(1..3) == Some(":/") || path.get(1..3) == Some(":\\"));
        let path = if windows {
            path.replace('\\', "/")
        } else {
            path.strip_prefix("./").unwrap_or(path).to_owned()
        };
        let relative = if windows {
            &path[3..]
        } else {
            path.strip_prefix('/').unwrap_or(&path)
        };
        if relative.contains([':', '#', '?', '\\', '<', '>'])
            || relative
                .split('/')
                .any(|part| part.is_empty() || part.ends_with(['.', ' ']) || hidden(part))
        {
            return None;
        }
        Some(Self { path, line })
    }

    /// Infer file references from chat text or an inline code span.
    #[must_use]
    pub fn infer(value: &str) -> Option<Self> {
        if value.len() > 512 {
            return None;
        }
        let file = Self::parse(value)?;
        if !file.absolute() && file.path.contains(char::is_whitespace) {
            return None;
        }
        let name = file.path.rsplit('/').next()?;
        let file_name = matches!(
            name,
            "Makefile" | "Dockerfile" | "Gemfile" | "Rakefile" | "LICENSE"
        ) || name.rsplit_once('.').is_some_and(|(_, extension)| {
            !extension.is_empty() && extension.chars().all(char::is_alphanumeric)
        });
        (file_name && (file.line.is_some() || file.path.contains('/'))).then_some(file)
    }

    #[must_use]
    pub fn absolute(&self) -> bool {
        self.path.starts_with('/') || self.path.as_bytes().get(1) == Some(&b':')
    }

    #[must_use]
    pub fn target(&self) -> String {
        self.line
            .map_or_else(|| self.path.clone(), |n| format!("{}:{n}", self.path))
    }
}

fn file_destination(value: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .ok()?;
    FileReference::parse(&decoded).map(|f| f.target())
}

fn hidden(name: &str) -> bool {
    // Match the node's project browsing policy so a link cannot reach entries
    // the file tree deliberately hides.
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".git" | ".rpi" | "node_modules" | "target" | ".deploy"
    ) || name.starts_with(".env")
}

fn heading(level: HeadingLevel) -> Element {
    match level {
        HeadingLevel::H1 => Element::H1,
        HeadingLevel::H2 => Element::H2,
        HeadingLevel::H3 => Element::H3,
        HeadingLevel::H4 => Element::H4,
        HeadingLevel::H5 => Element::H5,
        HeadingLevel::H6 => Element::H6,
    }
}

fn start_node(tag: Tag<'_>, stack: &[Node]) -> Node {
    let element = match tag {
        Tag::Paragraph | Tag::HtmlBlock => Element::P,
        Tag::Heading { level, .. } => heading(level),
        Tag::BlockQuote(_) => Element::Blockquote,
        Tag::List(start) => {
            return Node::Element {
                tag: if start.is_some() {
                    Element::Ol
                } else {
                    Element::Ul
                },
                children: Vec::new(),
                start,
            };
        }
        Tag::Item => Element::Li,
        Tag::Emphasis => Element::Em,
        Tag::Strong => Element::Strong,
        Tag::Strikethrough => Element::Del,
        Tag::Link { dest_url, .. } => {
            let href = safe_href(&dest_url);
            let path = href
                .is_none()
                .then(|| file_destination(&dest_url))
                .flatten();
            return Node::Link {
                href,
                path,
                children: Vec::new(),
            };
        }
        Tag::Image { dest_url, .. } => {
            // Keep the destination until the closing tag, when the alt text is available.
            return Node::Link {
                href: Some(dest_url.into_string()),
                path: None,
                children: Vec::new(),
            };
        }
        Tag::CodeBlock(kind) => {
            let language = match kind {
                CodeBlockKind::Fenced(info) => info
                    .split_ascii_whitespace()
                    .next()
                    .filter(|s| s.len() <= 32 && s.is_ascii())
                    .unwrap_or("text")
                    .to_owned(),
                CodeBlockKind::Indented => "text".into(),
            };
            return Node::CodeBlock {
                code: String::new(),
                language,
                tokens: Vec::new(),
            };
        }
        Tag::Table(_) => Element::Table,
        Tag::TableHead => Element::Thead,
        Tag::TableRow => Element::Tr,
        Tag::TableCell => {
            if stack.iter().any(|node| {
                matches!(
                    node,
                    Node::Element {
                        tag: Element::Thead,
                        ..
                    }
                )
            }) {
                Element::Th
            } else {
                Element::Td
            }
        }
        // Other extension tags are not enabled; future text stays escaped.
        _ => Element::Span,
    };
    Node::element(element)
}

fn finish_node(
    mut node: Node,
    end: TagEnd,
    resolve_image: &impl Fn(&str) -> Option<String>,
) -> Node {
    if end == TagEnd::Image
        && let Node::Link { href, children, .. } = node
    {
        let source = href.as_deref().unwrap_or_default();
        let href = safe_href(source);
        let project_path = if href.is_none() {
            resolve_image(source)
        } else {
            None
        };
        return Node::Image {
            alt: copy_children(&children),
            href,
            project_path,
        };
    }
    if let Node::CodeBlock {
        code,
        language,
        tokens,
    } = &mut node
    {
        *tokens = code_tokens::tokenize(code, language)
            .into_iter()
            .map(|token| CodeToken {
                text: token.text.to_owned(),
                class: token.class,
            })
            .collect();
    }
    if let Node::Element { tag, children, .. } = &mut node {
        if *tag == Element::Thead {
            *children = vec![Node::Element {
                tag: Element::Tr,
                children: std::mem::take(children),
                start: None,
            }];
        } else if *tag == Element::Table {
            let mut head = Vec::new();
            let mut body = Vec::new();
            for child in std::mem::take(children) {
                if matches!(
                    &child,
                    Node::Element {
                        tag: Element::Thead,
                        ..
                    }
                ) {
                    head.push(child);
                } else {
                    body.push(child);
                }
            }
            head.push(Node::Element {
                tag: Element::Tbody,
                children: body,
                start: None,
            });
            *children = head;
        }
    }
    node
}

fn push(stack: &mut [Node], node: Node) {
    if let Some(children) = stack.last_mut().and_then(Node::children_mut) {
        children.push(node);
    }
}

fn fallback(source: &str) -> MarkdownView {
    MarkdownView {
        nodes: vec![Node::Text {
            text: source.to_owned(),
        }],
        copy_text: source.to_owned(),
        plain: true,
    }
}

/// `CommonMark` plus tables, strikethrough and read-only task markers. No HTML
/// renderer, heading attributes, math, diagrams, embeds or executable extensions.
/// Excess complexity falls back to the full source, not truncated output.
pub fn present(source: &str) -> MarkdownView {
    parse(source, false, |_| None)
}

/// Resolve non-web image destinations only for an explicitly opened project document.
/// Normal hyperlinks always go through `safe_href`.
pub fn present_document(
    source: &str,
    resolve_image: impl Fn(&str) -> Option<String>,
) -> MarkdownView {
    parse(source, false, resolve_image)
}

/// Keep unfinished block delimiters from briefly taking up a line during a reply.
#[must_use]
pub fn present_streaming(source: &str) -> MarkdownView {
    parse(source, true, |_| None)
}

fn parse(
    source: &str,
    streaming: bool,
    resolve_image: impl Fn(&str) -> Option<String>,
) -> MarkdownView {
    if source.len() > MAX_BYTES {
        return fallback(source);
    }
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut stack = vec![Node::element(Element::Div)];
    let mut fence = None;
    let tail = streaming
        .then(|| source.rsplit_once('\n'))
        .flatten()
        .filter(|(_, line)| !line.trim().is_empty());
    let visible = if let Some((before, line)) = tail
        && line
            .trim()
            .chars()
            .all(|ch| matches!(ch, '|' | '-' | ':' | ' ' | '\t'))
        && before
            .rsplit('\n')
            .next()
            .is_some_and(|row| row.contains('|'))
        && !Parser::new_ext(source, options)
            .into_offset_iter()
            .any(|(event, range)| {
                matches!(event, Event::Start(Tag::CodeBlock(_)))
                    && range.contains(&(before.len() + 1))
            }) {
        // An unfinished separator can switch a paragraph to a table more than once.
        &source[..=before.len()]
    } else {
        source
    };
    let visible = details::separate(visible, options);
    // Entity decoding and escapes can split one visible URL into several text events.
    for (count, (event, range)) in pulldown_cmark::TextMergeWithOffset::new(
        Parser::new_ext(&visible, options).into_offset_iter(),
    )
    .enumerate()
    {
        if count >= MAX_EVENTS {
            return fallback(source);
        }
        match event {
            Event::Start(tag) => {
                if stack.len() >= MAX_DEPTH {
                    return fallback(source);
                }
                if streaming && matches!(tag, Tag::CodeBlock(CodeBlockKind::Fenced(_))) {
                    fence = visible[range].trim_start().chars().next();
                }
                let node = start_node(tag, &stack);
                stack.push(node);
            }
            Event::End(end) => {
                let Some(node) = stack.pop() else {
                    return fallback(source);
                };
                if end == TagEnd::CodeBlock {
                    fence = None;
                }
                if end == TagEnd::HtmlBlock
                    && (stack.len() == 1 || matches!(stack.last(), Some(Node::Details { .. })))
                    && details::marker(&mut stack, visible[range.clone()].trim(), range.start)
                {
                    continue;
                }
                push(&mut stack, finish_node(node, end, &resolve_image));
            }
            Event::Text(text) => {
                if let Some(Node::CodeBlock { code, .. }) = stack.last_mut() {
                    if let Some(marker) = fence
                        && range.end == visible.len()
                        && let Some((_, line)) = tail
                        && line.trim().chars().all(|ch| ch == marker)
                    {
                        if let Some((complete, _)) = text.rsplit_once('\n') {
                            code.push_str(complete);
                            code.push('\n');
                        }
                    } else {
                        code.push_str(&text);
                    }
                } else {
                    push(
                        &mut stack,
                        Node::Text {
                            text: text.into_string(),
                        },
                    );
                }
            }
            Event::Html(text)
            | Event::InlineHtml(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text) => {
                push(
                    &mut stack,
                    Node::Text {
                        text: text.into_string(),
                    },
                );
            }
            Event::Code(text) => push(
                &mut stack,
                Node::Element {
                    tag: Element::Code,
                    children: vec![Node::Text {
                        text: text.into_string(),
                    }],
                    start: None,
                },
            ),
            Event::SoftBreak => push(&mut stack, Node::Text { text: "\n".into() }),
            Event::HardBreak => push(&mut stack, Node::element(Element::Br)),
            Event::Rule => push(&mut stack, Node::element(Element::Hr)),
            Event::TaskListMarker(checked) => push(&mut stack, Node::Task { checked }),
            Event::FootnoteReference(text) => push(
                &mut stack,
                Node::Text {
                    text: format!("[^{text}]"),
                },
            ),
        }
    }
    // Keep the disclosure stable as tokens arrive. A missing closing tag in a
    // finished reply must never hide the remainder of the message by default.
    while let Some(Node::Details { open, .. }) = stack.last_mut() {
        *open |= !streaming;
        let details = stack.pop().expect("matched details");
        push(&mut stack, details);
    }
    let Some(Node::Element {
        children: nodes, ..
    }) = stack.pop()
    else {
        return fallback(source);
    };
    let copy_text = copy_children(&nodes);
    MarkdownView {
        nodes,
        copy_text,
        plain: false,
    }
}

fn block(node: &Node) -> bool {
    matches!(
        node,
        Node::CodeBlock { .. }
            | Node::Details { .. }
            | Node::Element {
                tag: Element::P
                    | Element::H1
                    | Element::H2
                    | Element::H3
                    | Element::H4
                    | Element::H5
                    | Element::H6
                    | Element::Blockquote
                    | Element::Ul
                    | Element::Ol
                    | Element::Table
                    | Element::Hr,
                ..
            }
    )
}

fn copy_children(nodes: &[Node]) -> String {
    let mut output = String::new();
    write_children(nodes, &mut output);
    output
}

fn write_children(nodes: &[Node], output: &mut String) {
    for (index, node) in nodes.iter().enumerate() {
        if index > 0 && (block(node) || block(&nodes[index - 1])) {
            output.push_str("\n\n");
        }
        write_node(node, output);
    }
}

/// Readable answer text only: no header, author, copy controls or tool output.
/// Paragraphs use blank lines, lists/rows newlines, table cells tabs. Code-copy
/// retains the parsed code exactly; answer-copy omits its final block newline.
fn write_node(node: &Node, output: &mut String) {
    match node {
        Node::Text { text } => output.push_str(text),
        Node::Details {
            summary, children, ..
        } => {
            output.push_str(summary);
            if !children.is_empty() {
                output.push_str("\n\n");
                write_children(children, output);
            }
        }
        Node::CodeBlock { code, .. } => output.push_str(code.trim_end_matches('\n')),
        Node::Image { alt, .. } => {
            output.push_str("图片（未加载）：");
            output.push_str(alt);
        }
        Node::Task { checked } => output.push_str(if *checked { "[x] " } else { "[ ] " }),
        Node::Link { children, .. } => write_children(children, output),
        Node::Element { tag, children, .. } => match tag {
            Element::Br => output.push('\n'),
            Element::Hr => output.push_str("---"),
            Element::Ul
            | Element::Ol
            | Element::Table
            | Element::Thead
            | Element::Tbody
            | Element::Tr => {
                let separator = if *tag == Element::Tr { '\t' } else { '\n' };
                for (index, child) in children.iter().enumerate() {
                    if index != 0 {
                        output.push(separator);
                    }
                    write_node(child, output);
                }
            }
            _ => write_children(children, output),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn view(text: &str) -> Value {
        serde_json::to_value(present(text)).unwrap()
    }

    #[test]
    fn structured_blocks_inline_and_copy_are_renderer_independent() {
        let output = view(
            "## Heading\n\nHello **strong**, *em*, ~~gone~~ and `code`.\n\n- a\n- b\n\n> quote\n\n3. third\n4. fourth",
        );
        assert_eq!(
            output["copyText"],
            "Heading\n\nHello strong, em, gone and code.\n\na\nb\n\nquote\n\nthird\nfourth"
        );
        assert_eq!(output["nodes"][0]["tag"], "h2");
        assert_eq!(output["nodes"][4]["tag"], "ol");
        assert_eq!(output["nodes"][4]["start"], 3);
    }

    #[test]
    fn table_has_valid_head_body_rows_and_read_only_tasks() {
        let output = view("| A | B |\n| - | - |\n| one | two |\n\n- [x] done\n- [ ] todo");
        let table = &output["nodes"][0];
        assert_eq!(table["tag"], "table");
        assert_eq!(table["children"][0]["tag"], "thead");
        assert_eq!(table["children"][0]["children"][0]["tag"], "tr");
        assert_eq!(
            table["children"][0]["children"][0]["children"][0]["tag"],
            "th"
        );
        assert_eq!(table["children"][1]["tag"], "tbody");
        assert_eq!(output["copyText"], "A\tB\none\ttwo\n\n[x] done\n[ ] todo");
    }

    #[test]
    fn code_reuses_bounded_rust_tokens_and_keeps_code_payload() {
        let output = view("```rust extra-info\nfn main() { println!(\"<script>\"); }\n```\n");
        let code = &output["nodes"][0];
        assert_eq!(code["language"], "rust");
        assert_eq!(code["code"], "fn main() { println!(\"<script>\"); }\n");
        assert_eq!(
            code["tokens"][0],
            json!({"class":"code-token-keyword","text":"fn"})
        );
        let joined: String = code["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["text"].as_str().unwrap())
            .collect();
        assert_eq!(joined, code["code"].as_str().unwrap());
    }

    #[test]
    fn unclosed_streamed_fence_and_unknown_language_keep_text() {
        for text in [
            "```unrecognized\nstreaming <img>\n",
            "```rust\nlet value = \"incomplete",
        ] {
            let output = view(text);
            assert_eq!(output["nodes"][0]["kind"], "codeBlock");
            assert!(output["copyText"].as_str().unwrap().contains(
                if text.contains("unrecognized") {
                    "streaming <img>"
                } else {
                    "let value"
                }
            ));
        }
    }

    #[test]
    fn a_partial_closing_fence_does_not_add_a_live_code_line() {
        for marker in ["`", "~"] {
            let opening = format!("{marker}{marker}{marker}rust\nlet x = 1;\n");
            for length in 0..=3 {
                let source = format!("{opening}{}", marker.repeat(length));
                let output = present_streaming(&source);
                assert!(matches!(
                    output.nodes.as_slice(),
                    [Node::CodeBlock { code, .. }] if code == "let x = 1;\n"
                ));
            }
            let literal = present(&format!("{opening}{marker}"));
            assert!(literal.copy_text.ends_with(marker));
        }
    }

    #[test]
    fn a_streamed_table_separator_waits_for_the_end_of_its_line() {
        let header = "| Item | Result |\n";
        for separator in ["|", "| -", "| --- | --- |"] {
            let live = present_streaming(&format!("{header}{separator}"));
            assert_eq!(live.copy_text.trim(), header.trim());
            assert!(matches!(
                live.nodes.as_slice(),
                [Node::Element {
                    tag: Element::P,
                    ..
                }]
            ));
        }
        let complete = present_streaming(&format!("{header}| --- | --- |\n"));
        assert!(matches!(
            complete.nodes.as_slice(),
            [Node::Element {
                tag: Element::Table,
                ..
            }]
        ));
        let code = present_streaming(&format!("```text\n{header}| --- | --- |"));
        assert!(code.copy_text.contains("| --- | --- |"));
    }

    #[test]
    fn only_explicit_credential_free_http_links_navigate() {
        for href in [
            "https://example.org/path?q=1#part",
            "http://127.0.0.1:3030/",
            "HTTPS://example.org/",
        ] {
            assert!(safe_href(href).is_some(), "{href}");
        }
        for href in [
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///tmp/a",
            "rpi://execute",
            "mailto:a@example.org",
            "//example.org",
            "src/main.rs",
            "#part",
            "https://",
            "https:example.org",
            "https:///example.org",
            "https://user:secret@example.org",
            "https://x\\@evil.org",
            "https://x\n.test",
            " https://example.org",
        ] {
            assert!(safe_href(href).is_none(), "{href}");
        }
    }

    #[test]
    fn escaped_query_stays_in_one_visible_text_node() {
        let output = present("地址：https://example.org/a_b?a=1&amp;b=2。");
        assert_eq!(output.copy_text, "地址：https://example.org/a_b?a=1&b=2。");
        let [Node::Element { children, .. }] = output.nodes.as_slice() else {
            panic!("expected paragraph");
        };
        assert!(matches!(children.as_slice(), [Node::Text { text }] if text == &output.copy_text));
    }

    #[test]
    fn project_relative_file_links_stay_read_only_and_inside_the_project() {
        for path in ["docs/article.md", "a/b/c.zip", "README.md", "Makefile"] {
            assert_eq!(safe_project_path(path).as_deref(), Some(path), "{path}");
        }
        for path in [
            "",
            "/etc/passwd",
            "//example.org/a",
            "../secret",
            "docs/../../secret",
            "./README.md",
            "docs//a.md",
            "docs/",
            "C:/Windows/win.ini",
            "file:///tmp/a",
            "docs\\a.md",
            "docs/a.md#part",
            "#part",
            ".git/config",
            ".rpi/settings.json",
            "node_modules/pkg/index.js",
            "target/debug/rpi",
            ".env",
            "docs/a b.md",
        ] {
            assert!(safe_project_path(path).is_none(), "{path}");
        }
    }

    #[test]
    fn file_references_keep_checkout_names_and_line_numbers() {
        let output = view("[src](</work/other tree/同名 (1).rs#L42>) [space](docs/a%20b.md:7)");
        let children = &output["nodes"][0]["children"];
        assert_eq!(children[0]["path"], "/work/other tree/同名 (1).rs:42");
        assert_eq!(children[2]["path"], "docs/a b.md:7");
        assert_eq!(
            FileReference::parse(r"C:\repo\src\a.rs:7")
                .unwrap()
                .target(),
            "C:/repo/src/a.rs:7"
        );
        for path in [
            "./../x",
            "//host/x",
            "file:///tmp/a",
            "/a/.git/x",
            "a/../x",
            "a%2f..%2fx",
            "%2eenv",
            "a%00b",
            "docs/x:0",
            "a#L-2",
            "x:9999999999999",
            "src/a#part",
        ] {
            assert!(file_destination(path).is_none(), "{path}");
        }
    }

    #[test]
    fn table_file_links_become_project_paths_not_external_hrefs() {
        let output = view(
            "| 文件 | 用途 |\n|---|---|\n| [素材包](docs/social/workrpi-wechat-beta.zip) | 下载 |\n| [外链](https://example.org/a) | 网页 |\n| [越界](../secret.md) | 拦截 |",
        );
        let rows = output["nodes"][0]["children"][1]["children"]
            .as_array()
            .unwrap();
        let cell = &rows[0]["children"][0]["children"][0];
        assert_eq!(cell["path"], "docs/social/workrpi-wechat-beta.zip");
        assert!(cell["href"].is_null());
        let external = &rows[1]["children"][0]["children"][0];
        assert_eq!(external["href"], "https://example.org/a");
        assert!(external.get("path").is_none());
        let blocked = &rows[2]["children"][0]["children"][0];
        assert!(blocked["href"].is_null());
        assert!(blocked.get("path").is_none());
    }

    #[test]
    fn entity_encoded_scheme_cannot_bypass_safe_links() {
        let output = view("[bad](jav&#97;script:alert%281%29) [ok](https://example.org)");
        let children = output["nodes"][0]["children"].as_array().unwrap();
        assert!(children[0]["href"].is_null());
        assert_eq!(children[2]["href"], "https://example.org/");
        assert_eq!(output["copyText"], "bad ok");
    }

    #[test]
    fn raw_html_is_only_text_and_images_never_expose_sources() {
        let output = view(
            "<script>alert(1)</script>\n\n<img src=\"https://example.org/track\" onerror=\"bad()\">\n\n![alt **bold**](https://example.org/secret-tracker)",
        );
        let serialized = output.to_string();
        assert!(!serialized.contains("secret-tracker"));
        assert_eq!(
            output["nodes"][2]["children"][0],
            json!({"kind":"image","alt":"alt bold"})
        );
        assert!(
            output["copyText"]
                .as_str()
                .unwrap()
                .contains("<script>alert(1)</script>")
        );
    }

    #[test]
    fn byte_depth_and_event_limits_preserve_full_plain_source() {
        for source in [
            "界".repeat(MAX_BYTES / 3 + 1),
            format!("{}text", "> ".repeat(MAX_DEPTH + 1)),
            "a\n\n".repeat(MAX_EVENTS),
        ] {
            let output = present(&source);
            assert!(output.plain);
            assert_eq!(output.copy_text, source);
            assert!(matches!(&output.nodes[0], Node::Text { text } if text == &source));
        }
    }

    #[test]
    fn literal_html_entities_and_unicode_are_text_not_double_escaped() {
        assert_eq!(
            present("Unicode 中文 &amp; &lt;b&gt; \\*literal\\*").copy_text,
            "Unicode 中文 & <b> *literal*"
        );
        assert_eq!(present("").copy_text, "");
        assert!(!present("").plain);
    }
}
