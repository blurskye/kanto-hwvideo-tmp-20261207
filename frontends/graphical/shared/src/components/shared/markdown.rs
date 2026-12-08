//! Parsed Markdown nodes, including owned links, rather than opaque focusable HTML.
use crate::primitives::controls::{Anchor, Button, Div, Input};
use dioxus::prelude::*;
use kanto_frontend_shared::editor::link::{bare_links, EditorLink};
use pulldown_cmark::{
    Alignment, CodeBlockKind, Event as MarkdownEvent, HeadingLevel, Options, Parser, Tag,
};
use std::collections::HashMap;

pub(super) fn safe_link(url: &str) -> bool {
    let normalized = url.trim().to_ascii_lowercase();
    normalized.starts_with("https://")
        || normalized.starts_with("http://")
        || normalized.starts_with("mailto:")
        || normalized.starts_with('#')
        || normalized.starts_with('/')
}
struct Frame<'a> {
    tag: Tag<'a>,
    nodes: Vec<Element>,
    alt: String,
    linked_images: Vec<Element>,
    header: bool,
    align: Alignment,
}
pub(crate) fn render(content: &str) -> Element {
    let mut root = Vec::new();
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut footnotes = HashMap::<String, usize>::new();
    let mut column = 0;
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    for event in joined_text(Parser::new_ext(content, options)) {
        let prose = matches!(&event, MarkdownEvent::Text(_));
        let node = match event {
            MarkdownEvent::Start(tag) => {
                if matches!(tag, Tag::TableRow | Tag::TableHead) {
                    column = 0;
                }
                let header = stack.iter().any(|f| matches!(f.tag, Tag::TableHead));
                let align = if matches!(tag, Tag::TableCell) {
                    let alignment = stack
                        .iter()
                        .rev()
                        .find_map(|f| match &f.tag {
                            Tag::Table(align) => align.get(column).copied(),
                            _ => None,
                        })
                        .unwrap_or(Alignment::None);
                    column += 1;
                    alignment
                } else {
                    Alignment::None
                };
                stack.push(Frame {
                    tag,
                    nodes: Vec::new(),
                    alt: String::new(),
                    linked_images: Vec::new(),
                    header,
                    align,
                });
                continue;
            }
            MarkdownEvent::End(_) => {
                let Some(frame) = stack.pop() else { continue };
                // Pull images out of links even when wrapped in emphasis.
                // A nested image inside another image is only part of its alt content.
                if matches!(frame.tag, Tag::Image { .. }) {
                    if let Some(link) = stack
                        .iter_mut()
                        .rev()
                        .find(|parent| matches!(parent.tag, Tag::Link { .. } | Tag::Image { .. }))
                    {
                        if matches!(link.tag, Tag::Link { .. }) {
                            link.linked_images.push(element(frame, &mut footnotes));
                            continue;
                        }
                    }
                } else if frame.nodes.is_empty()
                    && matches!(frame.tag, Tag::Emphasis | Tag::Strong | Tag::Strikethrough)
                {
                    continue;
                }
                element(frame, &mut footnotes)
            }
            MarkdownEvent::Text(text)
            | MarkdownEvent::Html(text)
            | MarkdownEvent::InlineHtml(text) => {
                if let Some(image) = stack
                    .iter_mut()
                    .rev()
                    .find(|f| matches!(f.tag, Tag::Image { .. }))
                {
                    image.alt.push_str(&text);
                }
                if !prose
                    || stack.iter().any(|f| {
                        matches!(
                            f.tag,
                            Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)
                        )
                    })
                {
                    rsx! { "{text}" }
                } else {
                    autolinked(&text)
                }
            }
            MarkdownEvent::Code(text) => {
                if let Some(image) = stack
                    .iter_mut()
                    .rev()
                    .find(|f| matches!(f.tag, Tag::Image { .. }))
                {
                    image.alt.push_str(&text);
                }
                rsx! { code { "{text}" } }
            }
            MarkdownEvent::SoftBreak => rsx! { "\n" },
            MarkdownEvent::HardBreak => rsx! { br {} },
            MarkdownEvent::Rule => rsx! { hr {} },
            MarkdownEvent::TaskListMarker(checked) => {
                rsx! { Input { r#type: "checkbox", disabled: true, checked } " " }
            }
            MarkdownEvent::FootnoteReference(label) => {
                let next = footnotes.len() + 1;
                let number = *footnotes.entry(label.to_string()).or_insert(next);
                rsx! { sup { class: "footnote-reference", Anchor { href: "#{label}", "{number}" } } }
            }
            MarkdownEvent::InlineMath(text) | MarkdownEvent::DisplayMath(text) => rsx! { "{text}" },
        };
        if let Some(parent) = stack.last_mut() {
            parent.nodes.push(node);
        } else {
            root.push(node);
        }
    }
    rsx! {
        // Structural nodes use positional keys; image consent is separately
        // keyed by its exact URL so streamed edits cannot authorize a new URL.
        for (index, node) in root.into_iter().enumerate() {
            Fragment { key: "{index}", {node} }
        }
    }
}
fn element(frame: Frame<'_>, footnotes: &mut HashMap<String, usize>) -> Element {
    // A tbody must exist in the VDOM too; browser HTML parsing inserts one,
    // otherwise SSR/hydration and client trees disagree on table structure.
    let table = matches!(frame.tag, Tag::Table(_)).then(|| frame.nodes.clone());
    let has_nodes = !frame.nodes.is_empty();
    // Same positional identity as `render`: nodes are regenerated per parse.
    let nodes = rsx! {
        for (index, node) in frame.nodes.into_iter().enumerate() {
            Fragment { key: "{index}", {node} }
        }
    };
    match frame.tag {
        Tag::Paragraph => rsx! { p { {nodes} } },
        Tag::Heading { level, .. } => match level {
            HeadingLevel::H1 => rsx! { h1 { {nodes} } },
            HeadingLevel::H2 => rsx! { h2 { {nodes} } },
            HeadingLevel::H3 => rsx! { h3 { {nodes} } },
            HeadingLevel::H4 => rsx! { h4 { {nodes} } },
            HeadingLevel::H5 => rsx! { h5 { {nodes} } },
            HeadingLevel::H6 => rsx! { h6 { {nodes} } },
        },
        Tag::BlockQuote(_) => rsx! { blockquote { {nodes} } },
        Tag::CodeBlock(kind) => {
            let class = match kind {
                CodeBlockKind::Fenced(info) => info
                    .split_whitespace()
                    .next()
                    .map(|lang| format!("language-{lang}")),
                CodeBlockKind::Indented => None,
            };
            rsx! { pre { code { class, {nodes} } } }
        }
        Tag::List(Some(start)) => rsx! { ol { start: "{start}", {nodes} } },
        Tag::List(None) => rsx! { ul { {nodes} } },
        Tag::Item => rsx! { li { {nodes} } },
        Tag::FootnoteDefinition(label) => {
            let next = footnotes.len() + 1;
            let number = *footnotes.entry(label.to_string()).or_insert(next);
            rsx! { Div { class: "footnote-definition", id: label.to_string(), tabindex: "-1", sup { class: "footnote-definition-label", "{number}" } {nodes} } }
        }
        Tag::Table(_) => {
            let mut rows = table.unwrap_or_default().into_iter();
            let header = rows.next();
            // Table rows carry the same positional identity as the nodes above.
            rsx! { table { {header} tbody { for (index, row) in rows.enumerate() { Fragment { key: "{index}", {row} } } } } }
        }
        Tag::TableHead => rsx! { thead { tr { {nodes} } } },
        Tag::TableRow => rsx! { tr { {nodes} } },
        Tag::TableCell => {
            let style = match frame.align {
                Alignment::None => "",
                Alignment::Left => "text-align:left",
                Alignment::Center => "text-align:center",
                Alignment::Right => "text-align:right",
            };
            if frame.header {
                rsx! { th { style, {nodes} } }
            } else {
                rsx! { td { style, {nodes} } }
            }
        }
        Tag::Emphasis => rsx! { em { {nodes} } },
        Tag::Strong => rsx! { strong { {nodes} } },
        Tag::Strikethrough => rsx! { del { {nodes} } },
        Tag::Link {
            dest_url, title, ..
        } => {
            // An image may contain its own consent button. Keep it outside
            // the link and let the reader open the destination separately.
            let outside = frame.linked_images;
            let label = if !has_nodes && !outside.is_empty() {
                let label = if title.is_empty() {
                    "Open link"
                } else {
                    &title
                };
                rsx! { "{label}" }
            } else {
                nodes
            };
            // An editor link opens an Editor tab in the chat strip; it never navigates.
            let images = rsx! {
                for (index, image) in outside.into_iter().enumerate() {
                    Fragment { key: "{index}", {image} }
                }
            };
            if let (Some(link), Some(app)) = (
                EditorLink::parse(&dest_url),
                try_consume_context::<Signal<crate::models::AppState>>(),
            ) {
                return rsx! {
                    {images}
                    Anchor { href: "#", title: title.to_string(),
                        onclick: move |event: MouseEvent| {
                            event.prevent_default();
                            crate::features::projects::editor::open_link(app, link.clone());
                        },
                        {label}
                    }
                };
            }
            let href = if safe_link(&dest_url) {
                dest_url.to_string()
            } else {
                "#".to_owned()
            };
            rsx! { {images} Anchor { href, title: title.to_string(), {label} } }
        }
        Tag::Image {
            dest_url, title, ..
        } => rsx! {
            MarkdownImage {
                key: "{dest_url}",
                src: dest_url.to_string(),
                title: title.to_string(),
                alt: frame.alt,
            }
        },
        Tag::HtmlBlock => nodes,
        // These tags are not enabled above; keep content if parser options expand.
        Tag::DefinitionList => rsx! { dl { {nodes} } },
        Tag::DefinitionListTitle => rsx! { dt { {nodes} } },
        Tag::DefinitionListDefinition => rsx! { dd { {nodes} } },
        Tag::Superscript => rsx! { sup { {nodes} } },
        Tag::Subscript => rsx! { sub { {nodes} } },
        Tag::MetadataBlock(_) => nodes,
    }
}

/// The parser can split plain text at characters such as `&`. Adjacent text is one
/// piece, so a bare editor link is found whole.
fn joined_text<'a>(events: impl Iterator<Item = MarkdownEvent<'a>>) -> Vec<MarkdownEvent<'a>> {
    let mut events = events.peekable();
    let mut out = Vec::new();
    while let Some(event) = events.next() {
        match event {
            MarkdownEvent::Text(text) if matches!(events.peek(), Some(MarkdownEvent::Text(_))) => {
                let mut joined = text.into_string();
                while let Some(MarkdownEvent::Text(next)) =
                    events.next_if(|event| matches!(event, MarkdownEvent::Text(_)))
                {
                    joined.push_str(&next);
                }
                out.push(MarkdownEvent::Text(joined.into()));
            }
            event => out.push(event),
        }
    }
    out
}

fn editor_link_pieces(text: &str) -> Vec<(String, Option<EditorLink>)> {
    let mut pieces = Vec::new();
    let mut from = 0;
    for (range, link) in bare_links(text) {
        if range.start > from {
            pieces.push((text[from..range.start].to_owned(), None));
        }
        from = range.end;
        pieces.push((text[range].to_owned(), Some(link)));
    }
    if from < text.len() {
        pieces.push((text[from..].to_owned(), None));
    }
    pieces
}

fn autolinked(text: &str) -> Element {
    let pieces = editor_link_pieces(text);
    if pieces.iter().all(|(_, link)| link.is_none()) {
        return rsx! { "{text}" };
    }
    let Some(app) = try_consume_context::<Signal<crate::models::AppState>>() else {
        return rsx! { "{text}" };
    };
    rsx! {
        for (index, (piece, link)) in pieces.into_iter().enumerate() {
            Fragment { key: "{index}", {
                match link {
                    Some(link) => rsx! {
                        Anchor { href: "#", title: piece.clone(),
                            onclick: move |event: MouseEvent| {
                                event.prevent_default();
                                crate::features::projects::editor::open_link(app, link.clone());
                            },
                            "{piece}"
                        }
                    },
                    None => rsx! { "{piece}" },
                }
            } }
        }
    }
}

fn safe_image_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !authority.is_empty()
        && !authority.contains('@')
        && !url.contains('\\')
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Markdown is untrusted text, not authorized attachment custody. Do not fetch
/// even an ordinary HTTP image until the user chooses to contact that URL.
#[component]
fn MarkdownImage(src: String, title: String, alt: String) -> Element {
    let mut loaded = use_signal(|| None::<String>);
    let allowed = safe_image_url(&src);
    let confirmed = loaded.read().as_ref() == Some(&src);
    rsx! {
        span { class: "inline-flex max-w-full flex-col gap-1 text-sm text-kanto-secondary [overflow-wrap:anywhere]",
            if !allowed {
                span { if alt.is_empty() { "Image unavailable" } else { "{alt} (image unavailable)" } }
            } else if confirmed {
                img { src, title, alt, referrerpolicy: "no-referrer" }
            } else {
                if !alt.is_empty() { span { "{alt}" } }
                span { class: "text-xs text-kanto-muted", "Loading this image contacts {src}" }
                Button { r#type: "button", class: "kanto-button min-h-11 self-start", aria_label: "Load external image",
                    onclick: move |_| loaded.set(Some(src.clone())), "Load image" }
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod autolink_tests {
    use super::*;

    #[test]
    fn bare_editor_links_are_found_whole_and_keep_punctuation_outside() {
        let pieces = editor_link_pieces("Open kanto://editor?project=p&path=a.rs, then.");
        assert_eq!(pieces[0].0, "Open ");
        assert!(pieces[0].1.is_none());
        assert_eq!(pieces[1].0, "kanto://editor?project=p&path=a.rs");
        assert_eq!(pieces[1].1.as_ref().unwrap().path.as_deref(), Some("a.rs"));
        assert_eq!(pieces[2].0, ", then.");
    }

    #[test]
    fn a_word_that_only_contains_the_address_and_an_invalid_address_stay_text() {
        let pieces = editor_link_pieces("xkanto://editor?project=p and kanto://editor?path=a.rs");
        assert_eq!(pieces.len(), 1);
        assert!(pieces[0].1.is_none());
    }

    #[test]
    fn a_valid_address_after_a_skipped_one_is_linked() {
        let pieces = editor_link_pieces("xkanto://editor?project=p and kanto://editor?project=q");
        let linked: Vec<_> = pieces
            .iter()
            .filter_map(|(_, link)| link.as_ref())
            .collect();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].project, "q");
    }
}
