//! A small block-level disclosure syntax. Never interpret arbitrary HTML or attributes.
use super::{Event, Node, Options, Parser, Tag};
use std::borrow::Cow;

fn header(source: &str) -> Option<(bool, &str, &str)> {
    let (open, rest) = if let Some(rest) = source.strip_prefix("<details>") {
        (false, rest)
    } else {
        (true, source.strip_prefix("<details open>")?)
    };
    let rest = rest.trim_start().strip_prefix("<summary>")?;
    let (title, rest) = rest.split_once("</summary>")?;
    let title = title.trim();
    if title.is_empty() || title.contains(['\n', '\r', '<']) {
        return None;
    }
    Some((open, title, rest))
}

/// `CommonMark` treats everything up to the next blank line as raw HTML. Give
/// adjacent Markdown its own block even when the author omitted that blank line.
/// Only inspect actual HTML blocks, never tag examples in code or inline text.
pub(super) fn separate(source: &str, options: Options) -> Cow<'_, str> {
    if !source.contains("<details") {
        return Cow::Borrowed(source);
    }
    let mut visible = Cow::Borrowed(source);
    // When the entire section was a single HTML block, separating the header
    // first lets CommonMark distinguish the closing tag from fenced examples.
    for _ in 0..2 {
        let mut output = String::new();
        let mut cursor = 0;
        let mut split_header = false;
        let mut depth = 0;
        for (event, range) in Parser::new_ext(&visible, options)
            .into_offset_iter()
            .take(super::MAX_EVENTS)
        {
            match event {
                Event::Start(Tag::HtmlBlock) if depth == 0 => {}
                Event::Start(_) => {
                    depth += 1;
                    continue;
                }
                Event::End(_) => {
                    depth -= 1;
                    continue;
                }
                _ => continue,
            }
            depth += 1;
            let block = &visible[range.clone()];
            let closing = block.strip_prefix("</details>");
            let Some(rest) = closing.or_else(|| header(block).map(|(_, _, rest)| rest)) else {
                continue;
            };
            let Some((suffix, body)) = rest.split_once('\n') else {
                continue;
            };
            if suffix.trim().is_empty() && !body.is_empty() {
                let split = range.end - body.len();
                output.push_str(&visible[cursor..split]);
                output.push('\n');
                cursor = split;
                split_header |= closing.is_none();
            }
        }
        if cursor == 0 {
            break;
        }
        output.push_str(&visible[cursor..]);
        visible = Cow::Owned(output);
        if !split_header {
            break;
        }
    }
    visible
}

pub(super) fn marker(stack: &mut Vec<Node>, block: &str, offset: usize) -> bool {
    if block == "</details>" && matches!(stack.last(), Some(Node::Details { .. })) {
        let details = stack.pop().expect("matched details");
        super::push(stack, details);
        return true;
    }
    if let Some((open, summary, "")) = header(block) {
        stack.push(Node::Details {
            summary: summary.to_owned(),
            open,
            offset,
            children: Vec::new(),
        });
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::Node;
    use crate::conversation::markdown::{present, present_streaming};

    #[test]
    fn disclosure_keeps_the_code_and_surrounding_reply() {
        let lines = "codex/rpi-startup-logo\n".repeat(26);
        let source = format!(
            "前文\n\n<details>\n<summary>展开查看全部 26 个工作树</summary>\n\n```text\n{lines}```\n\n</details>\n后文"
        );
        for source in [
            source.clone(),
            source.replace('\n', "\r\n"),
            source.replace("\n\n", "\n"),
        ] {
            let view = present(&source);
            let [
                _,
                Node::Details {
                    summary,
                    open: false,
                    children,
                    ..
                },
                _,
            ] = view.nodes.as_slice()
            else {
                panic!("{view:?}")
            };
            assert_eq!(summary, "展开查看全部 26 个工作树");
            assert!(matches!(&children[..], [Node::CodeBlock {code, ..}] if code == &lines));
            assert_eq!(
                view.copy_text,
                format!("前文\n\n{summary}\n\n{lines}\n后文")
            );
        }
    }

    #[test]
    fn streaming_and_unterminated_details_preserve_body() {
        let start = "<details><summary>文件</summary>\n\n```text\n内容\n";
        let live = present_streaming(start);
        assert!(matches!(
            &live.nodes[..],
            [Node::Details { open: false, .. }]
        ));
        assert_eq!(live.copy_text, "文件\n\n内容");
        assert!(matches!(
            &present(start).nodes[..],
            [Node::Details { open: true, .. }]
        ));
        let complete = present(&format!("{start}```\n</details>"));
        assert!(matches!(
            &complete.nodes[..],
            [Node::Details { open: false, .. }]
        ));
        assert_eq!(complete.copy_text, live.copy_text);
    }

    #[test]
    fn nested_and_adjacent_disclosures_are_independent() {
        let view = present(
            "<details open><summary>One</summary>\n\n<details><summary>Two</summary>\n\n**body**\n\n</details>\n</details>\n\n<details><summary>Three</summary>\n\n3\n\n</details>",
        );
        let [
            Node::Details {
                open: true,
                children,
                ..
            },
            Node::Details { open: false, .. },
        ] = view.nodes.as_slice()
        else {
            panic!("{view:?}")
        };
        assert!(matches!(&children[..], [Node::Details { open: false, .. }]));
        assert_eq!(view.copy_text, "One\n\nTwo\n\nbody\n\nThree\n\n3");
    }

    #[test]
    fn code_samples_and_other_html_remain_literal() {
        let markup = "<details>\n<summary>标题</summary>\n\n正文\n\n</details>";
        assert_eq!(
            present(&format!("```html\n{markup}\n```")).copy_text,
            markup
        );
        for source in [
            "`<details><summary>例子</summary>`",
            "<details onclick='bad()'><summary>Title</summary>",
            "<details>\n<summary><script>bad()</script></summary>",
            "</details>",
        ] {
            let view = present(source);
            assert!(
                !view
                    .nodes
                    .iter()
                    .any(|node| matches!(node, Node::Details { .. }))
            );
            assert!(view.copy_text.contains("details>") || view.copy_text.contains("onclick"));
        }
    }
}
