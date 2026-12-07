//! Markdown for assistant and thinking text: paragraphs, headings, lists, block
//! quotes, code blocks, emphasis and inline code. Raw HTML and images show as
//! plain text, links keep their text, and nothing in the text executes.

use crate::theme::px;
use crate::theme::Theme;
use gpui::{
    div, prelude::*, AnyElement, App, Font, FontFeatures, FontStyle, FontWeight, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, StyledText,
    TextRun, UnderlineStyle, Window,
};
use kanto_frontend_shared::{
    conversations::chips::ChipKind,
    editor::link::{bare_links, EditorLink},
};
use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

const INLINE_CODE_PAD: char = '\u{a0}';

/// What a click on an editor link does.
pub type LinkOpener = Rc<dyn Fn(EditorLink, &mut Window, &mut App)>;

/// The app's own links written bare, such as `kanto://editor?project=p&path=a.rs`. Markdown leaves
/// them as text, so each paragraph finds them. Links, code, image alt text and
/// literal HTML are not prose and cannot contribute to bare addresses.
fn bare_app_links(inline: &Inline) -> Vec<(Range<usize>, EditorLink)> {
    let mut taken: Vec<Range<usize>> = inline
        .links
        .iter()
        .map(|(range, _)| range.clone())
        .chain(
            inline
                .highlights
                .iter()
                .filter(|(_, mark)| *mark == Mark::Code)
                .map(|(range, _)| range.clone()),
        )
        .chain(inline.non_prose.iter().cloned())
        .collect();
    taken.sort_unstable_by_key(|range| range.start);
    let end = inline.text.len();
    let mut start = 0;
    let mut found = Vec::new();
    for excluded in taken.into_iter().chain(std::iter::once(end..end)) {
        if start < excluded.start {
            found.extend(
                bare_links(&inline.text[start..excluded.start])
                    .map(|(range, link)| (start + range.start..start + range.end, link)),
            );
        }
        start = start.max(excluded.end);
    }
    found
}

/// Marks the app's bare addresses as links, so they look and act like linked text.
fn mark_bare_links(inline: &mut Inline) -> Vec<(Range<usize>, EditorLink)> {
    let links = bare_app_links(inline);
    for (range, _) in &links {
        inline.highlights.push((range.clone(), Mark::Link));
    }
    links
}

#[cfg(test)]
mod bare_link_tests {
    use super::*;

    #[test]
    fn a_bare_address_is_a_link_without_the_punctuation_after_it() {
        let inline = Inline {
            text: "Open KANTO://editor?project=p&path=日本語.rs, then.".to_owned(),
            ..Inline::default()
        };
        let found = bare_app_links(&inline);
        assert_eq!(found.len(), 1);
        assert_eq!(
            &inline.text[found[0].0.clone()],
            "KANTO://editor?project=p&path=日本語.rs"
        );
        assert_eq!(found[0].1.path.as_deref(), Some("日本語.rs"));
    }

    #[test]
    fn a_bare_address_in_a_code_span_or_inside_a_word_is_not_linked() {
        let mut inline = Inline {
            text: "xkanto://editor?project=p and kanto://editor?project=q".to_owned(),
            ..Inline::default()
        };
        let second = inline.text.find("kanto://editor?project=q").unwrap();
        inline
            .highlights
            .push((second..inline.text.len(), Mark::Code));
        assert!(bare_app_links(&inline).is_empty());
    }

    #[test]
    fn a_bare_address_is_styled_as_a_link() {
        let mut inline = Inline {
            text: "Open kanto://editor?project=p.".to_owned(),
            ..Inline::default()
        };
        let links = mark_bare_links(&mut inline);
        assert_eq!(links.len(), 1);
        let (range, _) = links[0].clone();
        assert!(inline.highlights.contains(&(range, Mark::Link)));
    }
}

/// `color` is the text color the markdown inherits. Runs set their color
/// explicitly, so a muted parent, such as thinking text, passes it in.
pub fn render(source: &str, theme: Theme, color: Hsla, on_link: LinkOpener) -> AnyElement {
    build(Builder::new(theme, color, on_link), source)
}

pub(super) fn answer(
    source: &str,
    theme: Theme,
    on_link: LinkOpener,
    answer: AnswerRender,
) -> AnyElement {
    let mut builder = Builder::new(theme, theme.text, on_link);
    builder.answer = Some(answer);
    build(builder, source)
}

/// A thought: the same markdown with its prose in italics. Code stays upright.
pub fn render_italic(source: &str, theme: Theme, color: Hsla, on_link: LinkOpener) -> AnyElement {
    let mut builder = Builder::new(theme, color, on_link);
    builder.italic = true;
    build(builder, source)
}

// Quotes and lists nest native elements. Each list level includes its item wrapper.
const MAX_BLOCK_DEPTH: usize = 24;

fn build(mut builder: Builder, source: &str) -> AnyElement {
    let mut events = Parser::new_ext(
        source,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES,
    )
    .into_offset_iter();
    let mut depth = 0;
    while let Some((event, range)) = events.next() {
        match &event {
            Event::Start(Tag::BlockQuote(_) | Tag::List(_)) if depth == MAX_BLOCK_DEPTH => {
                // Render the entire deeper block as text, then resume at its next sibling.
                builder.flush();
                let text = &source[range];
                let element = builder.paragraph(
                    Inline {
                        text: text.to_owned(),
                        ..Inline::default()
                    },
                    None,
                    None,
                );
                builder.push_block(element);
                let mut open = 1;
                for (event, _) in events.by_ref() {
                    match event {
                        Event::Start(_) => open += 1,
                        Event::End(_) => {
                            open -= 1;
                            if open == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                continue;
            }
            Event::Start(Tag::BlockQuote(_) | Tag::List(_)) => depth += 1,
            Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_)) => depth -= 1,
            _ => {}
        }
        builder.event(event);
    }
    builder.finish()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Emphasis,
    Strong,
    Link,
    Code,
}

/// Text of one paragraph or heading, with styled ranges.
#[derive(Default)]
struct Inline {
    text: String,
    highlights: Vec<(Range<usize>, Mark)>,
    /// Links with their text ranges and addresses.
    links: Vec<(Range<usize>, String)>,
    non_prose: Vec<Range<usize>>,
    image_starts: Vec<usize>,
    /// Marks still open, with the text offset where each began.
    open: Vec<(Mark, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContainerKind {
    Root,
    Quote,
    Item,
    /// One table cell: its inline text and nothing around it.
    Cell,
}

/// A table being read: its column alignments and each row's cells.
#[derive(Default)]
struct Table {
    alignments: Vec<Alignment>,
    rows: Vec<Vec<AnyElement>>,
    current: Vec<AnyElement>,
}

struct Container {
    kind: ContainerKind,
    children: Vec<AnyElement>,
}

struct List {
    ordered: Option<u64>,
    next: u64,
    items: Vec<AnyElement>,
}

struct Builder {
    theme: Theme,
    /// The text color the markdown inherits.
    color: Hsla,
    prose_features: FontFeatures,
    next_id: Cell<usize>,
    inline: Inline,
    heading: Option<HeadingLevel>,
    code: Option<String>,
    /// Open block containers, outermost first.
    blocks: Vec<Container>,
    /// Open lists, innermost last.
    lists: Vec<List>,
    /// The table being read, if the events are inside one.
    table: Option<Table>,
    on_link: LinkOpener,
    /// The addresses of the links still open, innermost last.
    link_urls: Vec<String>,
    /// Prose is set in italics.
    italic: bool,
    answer: Option<AnswerRender>,
}

impl Builder {
    fn new(theme: Theme, color: Hsla, on_link: LinkOpener) -> Self {
        Self {
            theme,
            color,
            prose_features: crate::theme::font_features(),
            next_id: Cell::new(0),
            on_link,
            link_urls: Vec::new(),
            italic: false,
            answer: None,
            inline: Inline::default(),
            heading: None,
            code: None,
            blocks: vec![Container {
                kind: ContainerKind::Root,
                children: Vec::new(),
            }],
            lists: Vec::new(),
            table: None,
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => match self.code.as_mut() {
                Some(code) => code.push_str(&text),
                None => self.inline.text.push_str(&text),
            },
            Event::Code(text) => {
                // The web's chip pads its code by 0.35em on each side. A no-break space on each
                // side takes that room in the line, and the chip is drawn around the spaces too.
                self.inline.text.push(INLINE_CODE_PAD);
                let start = self.inline.text.len();
                self.inline.text.push_str(&text);
                let end = self.inline.text.len();
                self.inline.text.push(INLINE_CODE_PAD);
                self.inline.highlights.push((start..end, Mark::Code));
            }
            Event::SoftBreak => self.inline.text.push(' '),
            Event::HardBreak => self.inline.text.push('\n'),
            Event::Html(text) | Event::InlineHtml(text) => {
                let start = self.inline.text.len();
                self.inline.text.push_str(&text);
                self.inline.non_prose.push(start..self.inline.text.len());
            }
            Event::Rule => {
                self.flush();
                let rule = div()
                    .h(px(1.))
                    .w_full()
                    .bg(self.theme.line)
                    .into_any_element();
                self.push_block(rule);
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some(level);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.blocks.push(Container {
                    kind: ContainerKind::Quote,
                    children: Vec::new(),
                });
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(List {
                    ordered: start,
                    next: start.unwrap_or(1),
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.flush();
                self.blocks.push(Container {
                    kind: ContainerKind::Item,
                    children: Vec::new(),
                });
            }
            Tag::Table(alignments) => {
                self.table = Some(Table {
                    alignments,
                    ..Table::default()
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    table.current.clear();
                }
            }
            Tag::TableCell => self.blocks.push(Container {
                kind: ContainerKind::Cell,
                children: Vec::new(),
            }),
            Tag::Emphasis => self.open(Mark::Emphasis),
            Tag::Strong => self.open(Mark::Strong),
            Tag::Image { .. } => self.inline.image_starts.push(self.inline.text.len()),
            Tag::Link { dest_url, .. } => {
                self.link_urls.push(dest_url.to_string());
                self.open(Mark::Link);
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(_) => {
                let level = self.heading.take();
                let mut inline = std::mem::take(&mut self.inline);
                mark_bare_links(&mut inline);
                let size = heading_size(level);
                let element = self.paragraph(inline, Some(size), Some(FontWeight::SEMIBOLD));
                self.push_block(element);
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                let children = self.pop_container();
                let quote = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pl_3()
                    .border_l_2()
                    .border_color(self.theme.line)
                    .children(children)
                    .into_any_element();
                self.push_block(quote);
            }
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                let element = code_block(
                    &code,
                    self.theme,
                    self.answer.as_ref().map(AnswerRender::fragment),
                );
                self.push_block(element);
            }
            TagEnd::List(_) => {
                self.flush();
                if let Some(list) = self.lists.pop() {
                    let element = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(list.items)
                        .into_any_element();
                    self.push_block(element);
                }
            }
            TagEnd::Item => {
                self.flush();
                let children = self.pop_container();
                let number = match self.lists.last_mut() {
                    Some(list) if list.ordered.is_some() => {
                        let number = list.next;
                        list.next += 1;
                        Some(format!("{number}."))
                    }
                    _ => None,
                };
                // A bullet is a 4px disc whose centre sits on the first line. A number is
                // right-aligned. Both take the 28px the web's list indent leaves for them.
                let marker = match number {
                    Some(number) => div()
                        .w(px(28.))
                        .flex_shrink_0()
                        .pr(px(8.))
                        .text_right()
                        .text_color(self.theme.muted)
                        .child(number),
                    None => div().w(px(28.)).flex_shrink_0().relative().child(
                        div()
                            .absolute()
                            .left(px(9.))
                            .top(px(9.2))
                            .size(px(4.))
                            .rounded_full()
                            .bg(self.theme.muted),
                    ),
                };
                let item = div()
                    .flex()
                    .flex_row()
                    .child(marker)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(children),
                    )
                    .into_any_element();
                match self.lists.last_mut() {
                    Some(list) => list.items.push(item),
                    None => self.push_block(item),
                }
            }
            TagEnd::TableCell => {
                self.flush();
                let cell = div().children(self.pop_container()).into_any_element();
                if let Some(table) = self.table.as_mut() {
                    table.current.push(cell);
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    let row = std::mem::take(&mut table.current);
                    if !row.is_empty() {
                        table.rows.push(row);
                    }
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    let element = table_element(table, self.theme, self.next_id());
                    self.push_block(element);
                }
            }
            TagEnd::Emphasis => self.close(Mark::Emphasis),
            TagEnd::Strong => self.close(Mark::Strong),
            TagEnd::Image => {
                if let Some(start) = self.inline.image_starts.pop() {
                    self.inline.non_prose.push(start..self.inline.text.len());
                }
            }
            TagEnd::Link => {
                let url = self.link_urls.pop().unwrap_or_default();
                if let Some(range) = self.close_range(Mark::Link) {
                    self.inline.links.push((range, url));
                }
            }
            _ => {}
        }
    }

    fn next_id(&self) -> usize {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    fn open(&mut self, mark: Mark) {
        self.inline.open.push((mark, self.inline.text.len()));
    }

    fn close(&mut self, mark: Mark) {
        self.close_range(mark);
    }

    /// Ends the mark's span, and returns its text range if it has any text.
    fn close_range(&mut self, mark: Mark) -> Option<Range<usize>> {
        let position = self
            .inline
            .open
            .iter()
            .rposition(|(open, _)| *open == mark)?;
        let (_, start) = self.inline.open.remove(position);
        let end = self.inline.text.len();
        if end > start {
            let range = start..end;
            self.inline.highlights.push((range.clone(), mark));
            return Some(range);
        }
        None
    }

    /// One paragraph or heading. Its runs carry every style: GPUI's highlight
    /// styles cannot change the font family, and inline code needs the monospace one.
    fn paragraph(
        &self,
        inline: Inline,
        size: Option<Pixels>,
        weight: Option<FontWeight>,
    ) -> AnyElement {
        let mut inline = inline;
        let mut actions = mark_bare_links(&mut inline);
        let runs = self.runs(&inline.text, &inline.highlights, weight);
        let spans = inline
            .highlights
            .iter()
            .filter(|(_, mark)| *mark == Mark::Code)
            .map(|(range, _)| range.clone())
            .collect::<Vec<_>>();
        let mut styled = StyledText::new(SharedString::from(inline.text));
        if !runs.is_empty() {
            styled = styled.with_runs(runs);
        }
        actions.extend(
            inline
                .links
                .into_iter()
                .filter_map(|(range, url)| Some((range, EditorLink::parse(&url)?))),
        );
        let has_links = !actions.is_empty();
        // Code is 0.88em of the paragraph text, with the web's 0.35em and 0.12em padding.
        let code = size.unwrap_or(px(14.)) * 0.88;
        let content = CodeChips {
            text: styled,
            spans,
            color: self.theme.raised,
            radius: px(5.),
            pad_x: code * 0.35,
            box_h: code * 1.5,
            links: actions,
            link_id: has_links.then(|| self.next_id()),
            on_link: self.on_link.clone(),
            sent_faces: None,
            answer: self.answer.as_ref().map(AnswerRender::fragment),
        };
        let mut element = div().child(content);
        if has_links {
            // Clicks find a link in the left-aligned layout, so the text is left-aligned to match,
            // even inside a centered or right-aligned table cell.
            element = element.text_left();
        }
        if let Some(size) = size {
            element = element.text_size(size);
        }
        element.into_any_element()
    }

    /// Text runs for a paragraph. Marks can overlap, such as a link inside
    /// emphasis, so each run takes its style from every mark that covers it.
    fn runs(
        &self,
        text: &str,
        marks: &[(Range<usize>, Mark)],
        weight: Option<FontWeight>,
    ) -> Vec<TextRun> {
        let mut edges = vec![0, text.len()];
        for (range, _) in marks {
            edges.push(range.start);
            edges.push(range.end);
        }
        edges.sort_unstable();
        edges.dedup();
        edges
            .windows(2)
            .filter(|pair| pair[0] < pair[1])
            .map(|pair| {
                let covering: Vec<Mark> = marks
                    .iter()
                    .filter(|(range, _)| range.start <= pair[0] && pair[1] <= range.end)
                    .map(|(_, mark)| *mark)
                    .collect();
                self.run(pair[1] - pair[0], &covering, weight)
            })
            .collect()
    }

    fn run(&self, len: usize, marks: &[Mark], weight: Option<FontWeight>) -> TextRun {
        let marked = |mark: Mark| marks.contains(&mark);
        let code = marked(Mark::Code);
        let mut run = TextRun {
            len,
            font: Font {
                family: if code {
                    self.theme.mono.into()
                } else {
                    self.theme.sans.into()
                },
                features: if code {
                    FontFeatures::default()
                } else {
                    self.prose_features.clone()
                },
                fallbacks: None,
                weight: weight.unwrap_or_default(),
                style: FontStyle::Normal,
            },
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        if marked(Mark::Strong) {
            run.font.weight = FontWeight::BOLD;
        }
        if marked(Mark::Emphasis) || self.italic {
            run.font.style = FontStyle::Italic;
        }
        if marked(Mark::Link) {
            run.color = self.theme.accent;
            run.underline = Some(UnderlineStyle {
                color: None,
                thickness: px(1.),
                wavy: false,
            });
        }
        if code {
            run.font.style = FontStyle::Normal;
        }
        run
    }

    /// Close the pending paragraph, if it has visible text.
    fn flush(&mut self) {
        let mut inline = std::mem::take(&mut self.inline);
        if inline.text.trim().is_empty() {
            return;
        }
        mark_bare_links(&mut inline);
        let element = self.paragraph(inline, None, None);
        self.push_block(element);
    }

    fn push_block(&mut self, element: AnyElement) {
        if let Some(container) = self.blocks.last_mut() {
            container.children.push(element);
        }
    }

    fn pop_container(&mut self) -> Vec<AnyElement> {
        match self.blocks.pop() {
            Some(container) if container.kind != ContainerKind::Root => container.children,
            Some(container) => {
                self.blocks.push(container);
                Vec::new()
            }
            None => Vec::new(),
        }
    }

    fn finish(mut self) -> AnyElement {
        self.flush();
        while self.blocks.len() > 1 {
            let children = self.pop_container();
            let element = div()
                .flex()
                .flex_col()
                .gap_3()
                .children(children)
                .into_any_element();
            self.push_block(element);
        }
        let root = self
            .blocks
            .pop()
            .map(|container| container.children)
            .unwrap_or_default();
        let body = div().flex().flex_col().gap_3().children(root);
        if let Some(answer) = self.answer {
            answer.wrap(body, self.theme)
        } else {
            body.into_any_element()
        }
    }
}

fn heading_size(level: Option<HeadingLevel>) -> Pixels {
    match level {
        Some(HeadingLevel::H1) => px(22.),
        Some(HeadingLevel::H2) => px(19.),
        Some(HeadingLevel::H3) => px(17.),
        _ => px(15.),
    }
}

/// A code block as the web draws it: monospace at the code size, in a bordered box. The
/// monospace face is set on the text itself, as inline code sets it.
fn code_block(code: &str, theme: Theme, answer: Option<AnswerFragment>) -> AnyElement {
    let text = code.trim_end_matches('\n').to_owned();
    let run = TextRun {
        len: text.len(),
        font: Font {
            family: theme.mono.into(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: FontWeight::default(),
            style: FontStyle::Normal,
        },
        color: theme.text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.line)
        .bg(theme.code)
        .px(px(16.))
        .py(px(12.))
        .text_size(gpui::px(theme.code_size))
        .line_height(gpui::px(theme.code_size * 1.55))
        .child(CodeChips {
            text: StyledText::new(SharedString::from(text)).with_runs(vec![run]),
            spans: Vec::new(),
            color: theme.code,
            radius: px(0.),
            pad_x: px(0.),
            box_h: px(0.),
            links: Vec::new(),
            link_id: None,
            on_link: Rc::new(|_, _, _| {}),
            sent_faces: None,
            answer,
        })
        .into_any_element()
}

/// A table as the web draws it. Each column is a stack as wide as its widest cell, so the
/// headers never wrap inside their column. Cells take their column's alignment, and a rule runs
/// under every row.
fn table_element(table: Table, theme: Theme, index: usize) -> AnyElement {
    let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut stacks: Vec<Vec<AnyElement>> = (0..columns).map(|_| Vec::new()).collect();
    for (row_index, row) in table.rows.into_iter().enumerate() {
        let header = row_index == 0;
        for (column, cell) in row.into_iter().enumerate() {
            let mut wrapper = div()
                .px(px(10.))
                .py(px(8.))
                .border_b_1()
                .border_color(theme.line);
            if header {
                wrapper = wrapper
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.secondary)
                    .whitespace_nowrap();
            }
            wrapper = match table.alignments.get(column) {
                Some(Alignment::Right) => wrapper.text_right(),
                Some(Alignment::Center) => wrapper.text_center(),
                _ => wrapper,
            };
            stacks[column].push(wrapper.child(cell).into_any_element());
        }
    }
    let mut element = div()
        .id(("markdown-table", index))
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .flex()
        .flex_row()
        .text_size(px(13.))
        .line_height(px(21.))
        .text_color(theme.text);
    for stack in stacks {
        element = element.child(div().flex_none().flex().flex_col().children(stack));
    }
    element.into_any_element()
}

pub(super) fn sent_pills(
    text: String,
    pills: Vec<(Range<usize>, ChipKind)>,
    theme: Theme,
) -> AnyElement {
    let (spans, kinds) = pills.into_iter().unzip();
    CodeChips {
        text: StyledText::new(SharedString::from(text)),
        spans,
        color: theme.text.opacity(0.09),
        radius: px(6.),
        pad_x: px(0.),
        box_h: px(20.),
        links: Vec::new(),
        link_id: None,
        on_link: Rc::new(|_, _, _| {}),
        sent_faces: Some((theme, kinds)),
        answer: None,
    }
    .into_any_element()
}

/// Inline code, drawn as the web's rounded chips. GPUI text runs cannot round their backgrounds,
/// so each code span gets a box painted under the text, and the text itself is drawn by the
/// `StyledText` it wraps. The same element answers clicks on the app's own links.
struct CodeChips {
    text: StyledText,
    spans: Vec<Range<usize>>,
    color: Hsla,
    radius: Pixels,
    pad_x: Pixels,
    box_h: Pixels,
    /// Text ranges that are links the app acts on, with their targets.
    links: Vec<(Range<usize>, EditorLink)>,
    link_id: Option<usize>,
    on_link: LinkOpener,
    sent_faces: Option<(Theme, Vec<ChipKind>)>,
    answer: Option<AnswerFragment>,
}

impl gpui::IntoElement for CodeChips {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl gpui::Element for CodeChips {
    type RequestLayoutState = ();
    /// The hitbox that answers clicks on the links. None when the paragraph has no links.
    type PrepaintState = Option<gpui::Hitbox>;

    fn id(&self) -> Option<gpui::ElementId> {
        self.link_id.map(|id| ("markdown-link-line", id).into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        gpui::Element::request_layout(&mut self.text, id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Self::PrepaintState {
        gpui::Element::prepaint(&mut self.text, id, inspector_id, bounds, state, window, cx);
        // A hitbox honours the clip of the scroll view, so a link scrolled out of sight takes no click.
        (!self.links.is_empty()).then(|| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        let layout = self.text.layout().clone();
        let line = layout.line_height();
        for (index, span) in self.spans.iter().enumerate() {
            // GPUI reports a wrap boundary on the preceding line. Anchor inside the first
            // glyph instead of in the padding, then subtract that glyph's advance. Otherwise
            // the padding paints an empty chip at the end of the preceding line.
            let text = layout.text();
            let Some(first) = text[span.clone()].chars().next() else {
                continue;
            };
            let after = span.start + first.len_utf8();
            let line_start = text[..span.start].rfind('\n').map_or(0, |i| i + 1);
            let (Some(shaped), Some(position), Some(end)) = (
                layout.line_layout_for_index(span.start),
                layout.position_for_index(after),
                layout.position_for_index(span.end),
            ) else {
                continue;
            };
            let advance = shaped.unwrapped_layout.x_for_index(after - line_start)
                - shaped.unwrapped_layout.x_for_index(span.start - line_start);
            let start = glyph_start(position, advance);
            for (row, (left, right, top)) in
                span_boxes(start, end, line, bounds).into_iter().enumerate()
            {
                if right <= left {
                    continue;
                }
                let y = top + (line - self.box_h) / 2.0;
                let chip = gpui::Bounds::new(
                    gpui::point(left - self.pad_x, y),
                    gpui::size(right - left + self.pad_x * 2.0, self.box_h),
                );
                if let Some((theme, kinds)) = &self.sent_faces {
                    window.paint_quad(gpui::quad(
                        chip,
                        self.radius,
                        self.color,
                        px(1.),
                        self.color,
                        gpui::BorderStyle::default(),
                    ));
                    if row == 0 {
                        crate::composer::input::paint_chip_face(
                            chip,
                            &kinds[index],
                            *theme,
                            window,
                            cx,
                        );
                    }
                } else {
                    let quad =
                        gpui::fill(chip, self.color).corner_radii(gpui::Corners::all(self.radius));
                    window.paint_quad(quad);
                }
            }
        }
        if let Some((answer, fragment)) = &self.answer {
            let hit_layout = layout.clone();
            let point_layout = layout.clone();
            answer.fragments.borrow_mut().insert(
                *fragment,
                Fragment {
                    text: layout.text().clone().into(),
                    // In answers, only inline code has spans.
                    padding: self
                        .spans
                        .iter()
                        .flat_map(|span| {
                            let pad = INLINE_CODE_PAD.len_utf8();
                            [span.start - pad..span.start, span.end..span.end + pad]
                        })
                        .collect(),
                    bounds,
                    index: Rc::new(move |point| {
                        hit_layout.index_for_position(point).unwrap_or_else(|at| at)
                    }),
                    point: Rc::new(move |index| point_layout.position_for_index(index)),
                },
            );
            if let Some(range) = answer.range(*fragment, layout.text().len()) {
                if let (Some(start), Some(end)) = (
                    layout.position_for_index(range.start),
                    layout.position_for_index(range.end),
                ) {
                    for (left, right, top) in span_boxes(start, end, line, bounds) {
                        if right > left {
                            window.paint_quad(gpui::fill(
                                gpui::Bounds::new(
                                    gpui::point(left, top),
                                    gpui::size(right - left, line),
                                ),
                                answer.selection_color,
                            ));
                        }
                    }
                }
            }
        }
        if let (Some(id), Some(hitbox)) = (id, prepaint.take()) {
            let pressed = window.with_element_state(id, |state, _| {
                let state: Rc<RefCell<Option<(gpui::Point<Pixels>, EditorLink)>>> =
                    state.unwrap_or_default();
                (state.clone(), state)
            });
            let links = self.links.clone();
            let on_link = self.on_link.clone();
            let link_at = Rc::new(move |position| {
                let index = layout.index_for_position(position).ok()?;
                links
                    .iter()
                    .find(|(range, _)| range.contains(&index))
                    .map(|(_, url)| url.clone())
            });
            window.on_mouse_event({
                let pressed = pressed.clone();
                let link_at = link_at.clone();
                let hitbox = hitbox.clone();
                move |event: &MouseDownEvent, phase, window, _| {
                    if event.button != MouseButton::Left {
                        return;
                    }
                    if !phase.bubble() {
                        pressed.borrow_mut().take();
                    } else if hitbox.is_hovered(window) {
                        *pressed.borrow_mut() =
                            link_at(event.position).map(|url| (event.position, url));
                    }
                }
            });
            window.on_mouse_event({
                let pressed = pressed.clone();
                move |event: &MouseMoveEvent, phase, _, _| {
                    if !phase.bubble() {
                        let mut pressed = pressed.borrow_mut();
                        if pressed
                            .as_ref()
                            .is_some_and(|(start, _)| (event.position - *start).magnitude() > 2.)
                        {
                            pressed.take();
                        }
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if !phase.bubble() || event.button != MouseButton::Left {
                    return;
                }
                let press = pressed.borrow_mut().take();
                if let Some((start, url)) = press {
                    if hitbox.is_hovered(window)
                        && (event.position - start).magnitude() <= 2.
                        && link_at(event.position).as_ref() == Some(&url)
                    {
                        on_link(url, window, cx);
                    }
                }
            });
        }
        gpui::Element::paint(
            &mut self.text,
            id,
            inspector_id,
            bounds,
            state,
            &mut (),
            window,
            cx,
        )
    }
}

pub(crate) const ADD_TO_CHAT: &str = "Add to chat";
pub(crate) const ADD_KEYS: &str = "Ctrl+Shift+E";

pub(super) fn add_key(event: &gpui::KeyDownEvent) -> bool {
    let m = event.keystroke.modifiers;
    event.keystroke.key == "e" && m.control && m.shift && !m.alt && !m.platform
}

pub(crate) fn selection_pill(
    label: &'static str,
    icon: &'static str,
    theme: Theme,
    click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    selection_pill_enabled(label, icon, theme, true, click)
}

pub(super) fn selection_pill_enabled(
    label: &'static str,
    icon: &'static str,
    theme: Theme,
    enabled: bool,
    click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    crate::dropdown::surface(theme)
        .id(label)
        .occlude()
        .flex_row()
        .items_center()
        .h(px(28.))
        .p_0()
        .px(px(8.))
        .gap(px(6.))
        .rounded(px(6.))
        .text_size(px(12.))
        .cursor_pointer()
        .hover(|style| style.bg(theme.raised))
        .active(|style| style.bg(theme.raised))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(enabled, |pill| pill.on_click(click))
        .when(!enabled, |pill| pill.opacity(0.55).cursor_default())
        .child(crate::icons::icon(icon, px(12.), theme.text))
        .child(label)
        .child(
            div()
                .h(px(16.))
                .px(px(4.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme.line_strong)
                .font_family(theme.mono)
                .text_size(px(10.))
                .line_height(px(14.))
                .text_color(theme.muted)
                .child(ADD_KEYS),
        )
}

pub(super) struct AnswerPick {
    answer: usize,
    from: (usize, usize),
    to: (usize, usize),
    dragging: bool,
    text: String,
    at: Option<gpui::Point<Pixels>>,
}

impl AnswerPick {
    pub(super) fn take(pick: &mut Option<Self>) -> Option<ChipKind> {
        let text = pick.take()?.text;
        (!text.is_empty()).then_some(ChipKind::Quote {
            text,
            note: String::new(),
        })
    }
}

#[derive(Clone)]
pub(super) struct AnswerRender {
    index: usize,
    state: Rc<RefCell<Option<AnswerPick>>>,
    fragments: Rc<RefCell<std::collections::BTreeMap<usize, Fragment>>>,
    next: Rc<Cell<usize>>,
    chat: gpui::WeakEntity<super::ChatView>,
    focus: gpui::FocusHandle,
    selection_color: Hsla,
}

type AnswerFragment = (AnswerRender, usize);

struct Fragment {
    text: SharedString,
    /// The display-only spaces around inline code, in text order.
    padding: Vec<Range<usize>>,
    bounds: gpui::Bounds<Pixels>,
    index: Rc<dyn Fn(gpui::Point<Pixels>) -> usize>,
    point: Rc<dyn Fn(usize) -> Option<gpui::Point<Pixels>>>,
}

impl Fragment {
    fn selected_text(&self, range: Range<usize>) -> Option<String> {
        let selected = self.text.get(range.clone())?;
        let mut text = String::with_capacity(selected.len());
        let mut start = range.start;
        for pad in &self.padding {
            if pad.end <= start {
                continue;
            }
            if pad.start >= range.end {
                break;
            }
            if start < pad.start {
                text.push_str(&self.text[start..pad.start]);
            }
            start = pad.end.min(range.end);
        }
        text.push_str(&self.text[start..range.end]);
        Some(text)
    }
}

impl AnswerRender {
    pub(super) fn new(
        index: usize,
        state: Rc<RefCell<Option<AnswerPick>>>,
        focus: gpui::FocusHandle,
        chat: gpui::WeakEntity<super::ChatView>,
        theme: Theme,
    ) -> Self {
        Self {
            index,
            state,
            fragments: Default::default(),
            next: Default::default(),
            chat,
            focus,
            selection_color: theme.accent.opacity(0.28),
        }
    }

    fn fragment(&self) -> AnswerFragment {
        let index = self.next.get();
        self.next.set(index + 1);
        (self.clone(), index)
    }

    fn range(&self, part: usize, len: usize) -> Option<Range<usize>> {
        let state = self.state.borrow();
        let pick = state.as_ref().filter(|p| p.answer == self.index)?;
        let (a, b) = (pick.from.min(pick.to), pick.from.max(pick.to));
        if part < a.0 || part > b.0 {
            return None;
        }
        let lo = if part == a.0 { a.1.min(len) } else { 0 };
        let hi = if part == b.0 { b.1.min(len) } else { len };
        (lo < hi).then_some(lo..hi)
    }

    fn hit(&self, pos: gpui::Point<Pixels>, exact: bool) -> Option<(usize, usize)> {
        let fragments = self.fragments.borrow();
        let (part, fragment) = fragments
            .iter()
            .find(|(_, f)| f.bounds.contains(&pos))
            .or_else(|| {
                if exact {
                    return None;
                }
                let distance = |f: &Fragment| {
                    (f.bounds.top() - pos.y)
                        .max(pos.y - f.bounds.bottom())
                        .max(px(0.))
                };
                fragments.iter().min_by(|(_, a), (_, b)| {
                    distance(a)
                        .partial_cmp(&distance(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            })?;
        Some((*part, (fragment.index)(pos)))
    }

    fn changed(&self, cx: &mut App) {
        let _ = self.chat.update(cx, |_, cx| cx.notify());
    }

    fn extend(&self, pos: gpui::Point<Pixels>, finish: bool, cx: &mut App) {
        let Some(to) = self.hit(pos, false) else {
            return;
        };
        let mut state = self.state.borrow_mut();
        let Some(pick) = state
            .as_mut()
            .filter(|p| p.answer == self.index && p.dragging)
        else {
            return;
        };
        if !finish && to == pick.to {
            return;
        }
        pick.to = to;
        if finish {
            pick.dragging = false;
            if pick.from != to {
                let (a, b) = (pick.from.min(to), pick.from.max(to));
                let fragments = self.fragments.borrow();
                let mut selected = Vec::new();
                for (part, frag) in fragments.range(a.0..=b.0) {
                    let start = if *part == a.0 {
                        word_start(&frag.text, a.1)
                    } else {
                        0
                    };
                    let end = if *part == b.0 {
                        word_end(&frag.text, b.1)
                    } else {
                        frag.text.len()
                    };
                    if let Some(text) = frag.selected_text(start..end) {
                        selected.push(text);
                    }
                }
                pick.text = selected.join("\n");
                if pick.text.trim().is_empty() {
                    pick.text.clear();
                }
                if let Some(first) = fragments.get(&a.0) {
                    if let Some(start) = (first.point)(a.1) {
                        let end = if a.0 == b.0 {
                            (first.point)(b.1).filter(|p| p.y == start.y).map(|p| p.x)
                        } else {
                            None
                        };
                        pick.at = Some(gpui::point(
                            (start.x + end.unwrap_or(first.bounds.right())) / 2.,
                            start.y,
                        ));
                    }
                }
            }
        }
        drop(state);
        self.changed(cx);
    }

    fn wrap(self, body: gpui::Div, theme: Theme) -> AnyElement {
        let at = self
            .state
            .borrow()
            .as_ref()
            .filter(|p| p.answer == self.index && !p.text.is_empty())
            .and_then(|p| p.at);
        let press = self.clone();
        let drag = self.clone();
        let release = self.clone();
        let release_out = self.clone();
        body.id(("answer-text", self.index))
            .cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let Some(at) = press.hit(event.position, true) else {
                    return;
                };
                window.focus(&press.focus);
                *press.state.borrow_mut() = Some(AnswerPick {
                    answer: press.index,
                    from: at,
                    to: at,
                    dragging: true,
                    text: String::new(),
                    at: None,
                });
                press.changed(cx);
            })
            .on_mouse_move(move |event, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    drag.extend(event.position, false, cx);
                }
            })
            .on_mouse_up(MouseButton::Left, move |event, _, cx| {
                release.extend(event.position, true, cx)
            })
            .on_mouse_up_out(MouseButton::Left, move |event, _, cx| {
                release_out.extend(event.position, true, cx)
            })
            .children(at.map(|at| {
                let width = px(160.);
                let pos = gpui::point(
                    (at.x - width / 2.).max(px(8.)),
                    (at.y - px(34.)).max(px(8.)),
                );
                gpui::deferred(
                    gpui::anchored()
                        .position_mode(gpui::AnchoredPositionMode::Window)
                        .position(pos)
                        .child(selection_pill(
                            "Quote",
                            crate::icons::CHAT,
                            theme,
                            move |_, window, cx| {
                                let _ = self
                                    .chat
                                    .update(cx, |chat, cx| chat.add_selection(window, cx));
                            },
                        )),
                )
                .priority(3)
            }))
            .into_any_element()
    }
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '’' | '\'' | '_' | '-')
}

fn word_start(text: &str, at: usize) -> usize {
    text.get(..at).map_or(at, |left| {
        left.char_indices()
            .rev()
            .take_while(|(_, c)| word(*c))
            .last()
            .map_or(at, |(i, _)| i)
    })
}

fn word_end(text: &str, at: usize) -> usize {
    text.get(at..).map_or(at, |right| {
        at + right
            .chars()
            .take_while(|c| word(*c))
            .map(char::len_utf8)
            .sum::<usize>()
    })
}

#[test]
fn add_to_chat_takes_a_quote_once() {
    let mut pick = Some(AnswerPick {
        answer: 0,
        from: (0, 2),
        to: (0, 4),
        dragging: false,
        text: "An example".into(),
        at: None,
    });
    assert_eq!(
        ChipKind::Quote {
            text: "An example".into(),
            note: String::new()
        },
        AnswerPick::take(&mut pick).unwrap()
    );
    assert!(AnswerPick::take(&mut pick).is_none());
}

/// Resolve the first glyph's line without using GPUI's ambiguous wrap-boundary position.
fn glyph_start(after: gpui::Point<Pixels>, advance: Pixels) -> gpui::Point<Pixels> {
    gpui::point(after.x - advance, after.y)
}

#[test]
fn wrapped_chip_starts_on_the_glyphs_line() {
    let start = glyph_start(gpui::point(px(8.), px(22.)), px(8.));
    let boxes = span_boxes(
        start,
        gpui::point(px(72.), px(22.)),
        px(22.),
        gpui::Bounds::new(gpui::point(px(0.), px(0.)), gpui::size(px(760.), px(66.))),
    );
    assert_eq!(boxes, vec![(px(0.), px(72.), px(22.))]);
}

/// The boxes a code span covers, one per line it crosses, as (left, right, top of the line).
fn span_boxes(
    start: gpui::Point<Pixels>,
    end: gpui::Point<Pixels>,
    line: Pixels,
    bounds: gpui::Bounds<Pixels>,
) -> Vec<(Pixels, Pixels, Pixels)> {
    if start.y == end.y {
        return vec![(start.x, end.x, start.y)];
    }
    let mut boxes = vec![(start.x, bounds.right(), start.y)];
    let mut top = start.y + line;
    while top < end.y {
        boxes.push((bounds.left(), bounds.right(), top));
        top += line;
    }
    boxes.push((bounds.left(), end.x, end.y));
    boxes
}
