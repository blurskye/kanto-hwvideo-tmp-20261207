//! HTML tokenization uses the already-locked parser for entities and raw text.
use html5ever::tokenizer::{
    states::RawKind, BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
};
use std::cell::RefCell;
use url::Url;

/// Converted text is bounded by the same size as the fetched body. A page can
/// otherwise expand each empty link into the full page URL, without limit.
const OUTPUT_LIMIT: usize = 10 * 1024 * 1024;

struct Text {
    output: String,
    hidden: Option<String>,
    pre: bool,
    link: Option<String>,
    document_base: Option<Url>,
    charset: Option<String>,
    overflow: bool,
}
impl Text {
    fn line(&mut self) {
        while self.output.ends_with(' ') {
            self.output.pop();
        }
        if !self.output.is_empty() && !self.output.ends_with('\n') {
            self.output.push('\n');
        }
    }
    fn append(&mut self, value: &str) {
        if self.pre {
            self.output.push_str(value);
        } else {
            for c in value.chars() {
                if c.is_whitespace() {
                    if !self.output.is_empty() && !self.output.ends_with([' ', '\n']) {
                        self.output.push(' ');
                    }
                } else {
                    self.output.push(c);
                }
            }
        }
    }
}
struct Sink<'a> {
    base: &'a Url,
    text: RefCell<Text>,
}
impl TokenSink for Sink<'_> {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut text = self.text.borrow_mut();
        // Once over the bound the result is an error, so later tokens need no work.
        if text.output.len() > OUTPUT_LIMIT {
            text.overflow = true;
            return TokenSinkResult::Continue;
        }
        match token {
            Token::CharacterTokens(value) if text.hidden.is_none() => text.append(&value),
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                let start = tag.kind == TagKind::StartTag;
                if let Some(hidden) = &text.hidden {
                    if !start && name == hidden {
                        text.hidden = None;
                    }
                    return TokenSinkResult::Continue;
                }
                if start && matches!(name, "script" | "style") {
                    text.hidden = Some(name.to_owned());
                    return TokenSinkResult::RawData(if name == "script" {
                        RawKind::ScriptData
                    } else {
                        RawKind::Rawtext
                    });
                }
                match name {
                    "p" | "div" | "section" | "article" | "header" | "footer" | "blockquote"
                    | "br" | "hr" | "ul" | "ol" | "tr" | "table" => text.line(),
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        text.line();
                        if start {
                            for _ in 0..(name.as_bytes()[1] - b'0') {
                                text.output.push('#');
                            }
                            text.output.push(' ');
                        }
                    }
                    "li" => {
                        text.line();
                        if start {
                            text.output.push_str("- ");
                        }
                    }
                    "td" | "th" => text.append(" "),
                    "pre" => {
                        text.line();
                        text.output.push_str("```\n");
                        text.pre = start;
                    }
                    "code" if !text.pre => text.output.push('`'),
                    "meta" if start && text.charset.is_none() => {
                        let attr = |name: &str| -> Option<&str> {
                            tag.attrs
                                .iter()
                                .find(|attr| attr.name.local.as_ref() == name)
                                .map(|attr| attr.value.as_ref())
                        };
                        text.charset = attr("charset")
                            .or_else(|| {
                                let pragma = attr("http-equiv")?;
                                if pragma.trim().eq_ignore_ascii_case("content-type") {
                                    attr("content").and_then(super::charset)
                                } else {
                                    None
                                }
                            })
                            .map(str::to_owned);
                    }
                    "base" if start && text.document_base.is_none() => {
                        text.document_base = tag
                            .attrs
                            .iter()
                            .find(|attr| attr.name.local.as_ref() == "href")
                            .and_then(|attr| self.base.join(&attr.value).ok())
                            .filter(|url| matches!(url.scheme(), "http" | "https"));
                    }
                    "a" if start => {
                        text.link = tag
                            .attrs
                            .iter()
                            .find(|attr| attr.name.local.as_ref() == "href")
                            .and_then(|attr| {
                                text.document_base
                                    .as_ref()
                                    .unwrap_or(self.base)
                                    .join(&attr.value)
                                    .ok()
                            })
                            .filter(|url| matches!(url.scheme(), "http" | "https"))
                            .map(|url| url.to_string());
                    }
                    "a" => {
                        if let Some(link) = text.link.take() {
                            text.output.push_str(&format!(" ({link})"));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

pub(super) fn text(
    mut html: &str,
    base: &Url,
    checkpoint: impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<(String, Option<String>)> {
    let input = BufferQueue::default();
    let tokenizer = Tokenizer::new(
        Sink {
            base,
            text: RefCell::new(Text {
                output: String::new(),
                hidden: None,
                pre: false,
                link: None,
                document_base: None,
                charset: None,
                overflow: false,
            }),
        },
        Default::default(),
    );
    // Check between input chunks even if the page contains one huge token.
    while !html.is_empty() {
        checkpoint()?;
        let mut end = html.len().min(8 * 1024);
        while !html.is_char_boundary(end) {
            end -= 1;
        }
        let (chunk, rest) = html.split_at(end);
        input.push_back(chunk.into());
        let _ = tokenizer.feed(&input);
        html = rest;
    }
    checkpoint()?;
    tokenizer.end();
    checkpoint()?;
    let text = tokenizer.sink.text.into_inner();
    anyhow::ensure!(
        !text.overflow && text.output.len() <= OUTPUT_LIMIT,
        "Converted page text exceeds 10 MiB; no partial page returned."
    );
    Ok((text.output.trim().to_owned(), text.charset))
}
