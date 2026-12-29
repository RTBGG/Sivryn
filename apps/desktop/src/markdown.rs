//! Render a small subset of Markdown as native text. Never interpret HTML,
//! fetch Markdown images or hide the destination of a link behind a label.
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;

#[derive(Default, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub class: String,
    pub literal: bool,
}

#[derive(Default, Debug, PartialEq)]
pub struct Block {
    pub class: &'static str,
    pub runs: Vec<Run>,
    pub code: Option<(String, String)>,
}

impl Block {
    fn push(&mut self, text: &str, class: &str, literal: bool) {
        if let Some((_, body)) = &mut self.code {
            body.push_str(text);
            return;
        }
        if let Some(run) = self.runs.last_mut()
            && run.class == class
            && run.literal == literal
        {
            run.text.push_str(text);
        } else {
            self.runs.push(Run { text: text.to_owned(), class: class.to_owned(), literal });
        }
    }
    fn finish(&mut self, out: &mut Vec<Block>) {
        if !self.runs.is_empty() || self.code.is_some() {
            out.push(std::mem::take(self));
        }
    }
}

pub fn blocks(body: &str) -> Vec<Block> {
    let mut out = vec![];
    let mut block = Block::default();
    let mut styles = Vec::new();
    let mut lists = Vec::new();
    let mut quote = 0;
    let mut link = None;
    for event in Parser::new_ext(body, Options::ENABLE_STRIKETHROUGH) {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                block.finish(&mut out);
                let label = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").chars().take(32).collect()
                    }
                    _ => String::new(),
                };
                block.code = Some((label, String::new()));
            }
            Event::Start(Tag::Strong) => styles.push("md-bold"),
            Event::Start(Tag::Emphasis) => styles.push("md-italic"),
            Event::Start(Tag::Strikethrough) => styles.push("md-strike"),
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                styles.pop();
            }
            Event::Start(Tag::Heading { .. }) => block.class = "md-title",
            Event::Start(Tag::BlockQuote(_)) => quote += 1,
            Event::End(TagEnd::BlockQuote(_)) => quote -= 1,
            Event::Start(Tag::Paragraph) if quote > 0 => block.class = "md-quote",
            Event::Start(Tag::List(start)) => {
                block.finish(&mut out);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                if let Some(Some(n)) = lists.last_mut() {
                    block.push(&format!("{n}. "), "", false);
                    *n = n.saturating_add(1);
                } else {
                    block.push("• ", "", false);
                }
            }
            Event::End(
                TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::HtmlBlock,
            ) => block.finish(&mut out),
            Event::Start(Tag::Link { dest_url, .. }) => link = Some(dest_url),
            Event::End(TagEnd::Link) => {
                if let Some(url) = link.take()
                    && (url.starts_with("https://") || url.starts_with("http://"))
                    && !block.runs.last().is_some_and(|run| run.text.ends_with(url.as_ref()))
                {
                    block.push(&format!(" ({url})"), "", false);
                }
            }
            Event::Text(text) => {
                // Nested styles only need one instance of each class.
                let class = if styles.len() <= 3 { styles.join(" ") } else { "md-bold".into() };
                block.push(&text, &class, false);
            }
            Event::SoftBreak | Event::HardBreak => block.push("\n", "", false),
            Event::Code(code) => block.push(&code, "md-code", true),
            Event::Html(text) | Event::InlineHtml(text) => block.push(&text, "", true),
            Event::Rule => block.push("────", "", true),
            _ => {}
        }
    }
    block.finish(&mut out);
    out
}

/// The same parser determines which parts can contain emoji, mentions and previews.
fn code_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    Parser::new(text)
        .into_offset_iter()
        .filter_map(|(event, range)| matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))).then_some(range))
}

pub fn map_text(text: &str, mut change: impl FnMut(&str) -> String) -> String {
    if !text.contains(['`', '~']) && !text.contains("    ") {
        return change(text);
    }
    let mut from = 0;
    let mut out = String::new();
    for range in code_ranges(text) {
        out.push_str(&change(&text[from..range.start]));
        out.push_str(&text[range.clone()]);
        from = range.end;
    }
    out.push_str(&change(&text[from..]));
    out
}

pub fn typing_code(text: &str) -> bool {
    if !text.contains(['`', '~']) {
        return false;
    }
    let mut from = 0;
    for range in code_ranges(text) {
        if range.end == text.len() {
            return true;
        }
        from = range.end;
    }
    text[from..].matches('`').count() % 2 == 1
}

pub fn outside_code(text: &str) -> Vec<&str> {
    if !text.contains(['`', '~']) && !text.contains("    ") {
        return vec![text];
    }
    let mut out = vec![];
    let mut from = 0;
    for range in code_ranges(text) {
        out.push(&text[from..range.start]);
        from = range.end;
    }
    out.push(&text[from..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_text_and_literal_code() {
        let parsed = blocks("**Hallo** *hier* ~~weg~~ `x*y`\n\n~~~rust\nlet a = 1;\n~~~\n> Zitat");
        assert_eq!(parsed[0].runs[0].class, "md-bold");
        assert_eq!(parsed[0].runs[2].class, "md-italic");
        assert_eq!(parsed[0].runs[4].class, "md-strike");
        assert!(parsed[0].runs[6].literal);
        assert_eq!(parsed[1].code, Some(("rust".into(), "let a = 1;\n".into())));
        assert_eq!(parsed[2].class, "md-quote");
        assert!(blocks("<script>bad()</script>")[0].runs[0].literal);
    }
    #[test]
    fn examples_are_not_expanded_or_previewed() {
        let body = "~~~txt\n:smile: https://example.net\n~~~\n:smile: https://example.org";
        assert_eq!(crate::preview::first_link(body), Some("https://example.org"));
        assert_eq!(crate::emoji::expand(body), "~~~txt\n:smile: https://example.net\n~~~\n😄 https://example.org");
        assert!(typing_code("~~~rust\n:sm"));
        assert!(typing_code("```\n:sm"));
        assert!(!typing_code("`done` :sm"));
    }
}
