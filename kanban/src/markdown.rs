use std::ops::Range;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

/// Narrow no-break spaces on either side of inline code leave room for its background.
const CODE_GAP: &str = "\u{202F}";

/// How a run of inline text is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent text attributes that combine freely"
)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    /// Inline code, drawn in monospace on a rounded background.
    pub code: bool,
    /// Monospace without a background, for tables.
    pub monospace: bool,
    /// Dimmed, for table borders.
    pub muted: bool,
    /// Superscript and subscript, drawn smaller.
    pub small: bool,
}

/// A run of text in one style.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    /// Where the text links to, if it's part of a link.
    pub link: Option<String>,
}

/// A paragraph's worth of styled text. Line breaks are `\n` within the spans.
pub type Inline = Vec<Span>;

#[derive(Debug)]
pub enum Block {
    Paragraph(Inline),
    /// Level 1–6 and its text.
    Heading(u8, Inline),
    /// `lang` comes from the fence info string.
    Code {
        lang: Option<String>,
        code: String,
    },
    Quote {
        kind: Option<&'static str>,
        blocks: Vec<Block>,
    },
    /// `start` is the first number of an ordered list, `None` for bullets.
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    /// Monospace text with columns already aligned.
    Table(Inline),
    Rule,
    /// Blank lines between blocks, which markdown would otherwise collapse into a small gap.
    Space(usize),
}

#[derive(Debug, Default)]
pub struct ListItem {
    pub task: Option<Task>,
    pub blocks: Vec<Block>,
}

/// A task list checkbox.
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub checked: bool,
    /// Byte range of the `[ ]` / `[x]` marker in the markdown source.
    pub marker: Range<usize>,
}

/// Returns `markdown` with the task marker at `marker` set to `checked`.
pub fn set_task(markdown: &str, marker: &Range<usize>, checked: bool) -> String {
    let mut updated = markdown.to_owned();
    updated.replace_range(marker.clone(), if checked { "[x]" } else { "[ ]" });
    updated
}

pub fn parse(markdown: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;

    let mut builder = Builder {
        stack: vec![Container::Root(Vec::new())],
        ..Builder::default()
    };

    // Nesting depth of the events, and where the last top-level block ended.
    let mut depth = 0usize;
    let mut block_end: Option<usize> = None;
    for (event, range) in Parser::new_ext(markdown, options).into_offset_iter() {
        let top_level = depth == 0 && matches!(event, Event::Start(_) | Event::Rule);
        if top_level
            && let Some(end) = block_end
            && let Some(lines) = blank_lines(markdown, end, range.start)
        {
            builder.add_block(Block::Space(lines));
        }
        let ends_block = match &event {
            Event::Start(_) => {
                depth += 1;
                false
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                depth == 0
            }
            Event::Rule => depth == 0,
            _ => false,
        };
        // Some ranges, like a list's, take in the blank lines after the block.
        if ends_block {
            block_end = markdown.get(..range.end).map(|text| text.trim_end().len());
        }
        builder.event(event, range);
    }

    builder.flush_text();
    builder.finish_inline();

    match builder.stack.into_iter().next() {
        Some(Container::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

/// Blank lines between a block whose text ends at `end` and one starting at `start`, or
/// `None` if there are none or the gap holds more than whitespace.
fn blank_lines(markdown: &str, end: usize, start: usize) -> Option<usize> {
    let gap = markdown.get(end..start)?;
    if !gap.trim().is_empty() {
        return None;
    }
    // The first newline ends the block's last line; each one after it is a blank line.
    gap.matches('\n')
        .count()
        .checked_sub(1)
        .filter(|&lines| lines > 0)
}

/// Appends `text` to `inline`, merging it into the last span if that has the same style.
fn push_span(inline: &mut Inline, text: &str, style: Style, link: Option<&str>) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = inline.last_mut()
        && last.style == style
        && last.link.as_deref() == link
    {
        last.text.push_str(text);
        return;
    }
    inline.push(Span {
        text: text.to_owned(),
        style,
        link: link.map(str::to_owned),
    });
}

enum Container {
    Root(Vec<Block>),
    Quote {
        kind: Option<&'static str>,
        blocks: Vec<Block>,
    },
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Item(ListItem),
}

enum InlineKind {
    Paragraph,
    Heading(u8),
}

/// A paragraph or heading whose text is still being collected.
struct OpenInline {
    kind: InlineKind,
    spans: Inline,
}

struct Image {
    url: String,
    alt: String,
}

#[derive(Default)]
struct Table {
    alignments: Vec<Alignment>,
    rows: Vec<Vec<Cell>>,
    header_rows: usize,
    cell: Option<Cell>,
}

#[derive(Default)]
struct Cell {
    spans: Inline,
    /// Visible width in characters, used to align columns.
    width: usize,
}

#[derive(Default)]
struct Builder {
    stack: Vec<Container>,
    inline: Option<OpenInline>,
    /// Nesting of the inline styles currently open.
    bold: usize,
    italic: usize,
    strikethrough: usize,
    small: usize,
    /// The outermost link being collected, and how deeply links are nested in it.
    link: Option<String>,
    link_depth: usize,
    /// Adjacent text events are merged so bare URLs can be linkified in one piece.
    pending_text: String,
    code_block: Option<(Option<String>, String)>,
    image: Option<Image>,
    table: Option<Table>,
}

impl Builder {
    fn event(&mut self, event: Event<'_>, range: Range<usize>) {
        if let Event::Text(text) = &event {
            if let Some((_, code)) = &mut self.code_block {
                code.push_str(text);
            } else if let Some(image) = &mut self.image {
                image.alt.push_str(text);
            } else {
                self.pending_text.push_str(text);
            }
            return;
        }
        self.flush_text();

        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Code(code) | Event::InlineMath(code) | Event::DisplayMath(code) => {
                self.count(&code);
                self.count(&format!("{CODE_GAP}{CODE_GAP}"));
                let style = self.style();
                self.push(CODE_GAP, style);
                self.push(
                    &code,
                    Style {
                        code: true,
                        ..style
                    },
                );
                self.push(CODE_GAP, style);
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                self.count(&html);
                self.push(&html, self.style());
            }
            Event::FootnoteReference(name) => {
                let style = Style {
                    small: true,
                    ..self.style()
                };
                self.push(&format!("[{name}]"), style);
            }
            // Like GitHub comments, a single newline in the source is a line break.
            Event::SoftBreak | Event::HardBreak => self.push("\n", self.style()),
            Event::Rule => self.add_block(Block::Rule),
            Event::TaskListMarker(checked) => {
                if let Some(Container::Item(item)) = self.stack.last_mut() {
                    item.task = Some(Task {
                        checked,
                        marker: range,
                    });
                }
            }
            Event::Text(_) => unreachable!(),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph | Tag::HtmlBlock => self.open_inline(InlineKind::Paragraph),
            Tag::Heading { level, .. } => {
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.open_inline(InlineKind::Heading(level));
            }
            Tag::BlockQuote(kind) => {
                self.finish_inline();
                let kind = kind.map(|kind| match kind {
                    BlockQuoteKind::Note => "Note",
                    BlockQuoteKind::Tip => "Tip",
                    BlockQuoteKind::Important => "Important",
                    BlockQuoteKind::Warning => "Warning",
                    BlockQuoteKind::Caution => "Caution",
                });
                self.stack.push(Container::Quote {
                    kind,
                    blocks: Vec::new(),
                });
            }
            Tag::CodeBlock(kind) => {
                self.finish_inline();
                let lang = match kind {
                    CodeBlockKind::Fenced(lang) if !lang.is_empty() => Some(lang.into_string()),
                    _ => None,
                };
                self.code_block = Some((lang, String::new()));
            }
            Tag::List(start) => {
                self.finish_inline();
                self.stack.push(Container::List {
                    start,
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.finish_inline();
                self.stack.push(Container::Item(ListItem::default()));
            }
            Tag::Table(alignments) => {
                self.finish_inline();
                self.table = Some(Table {
                    alignments,
                    ..Table::default()
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(Vec::new());
                }
            }
            Tag::TableCell => {
                if let Some(table) = &mut self.table {
                    table.cell = Some(Cell::default());
                }
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strikethrough += 1,
            Tag::Superscript | Tag::Subscript => self.small += 1,
            Tag::Link { dest_url, .. } => {
                if self.link_depth == 0 {
                    self.link = Some(dest_url.into_string());
                }
                self.link_depth += 1;
            }
            Tag::Image { dest_url, .. } => {
                self.image = Some(Image {
                    url: dest_url.into_string(),
                    alt: String::new(),
                });
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock | TagEnd::Heading(_) => self.finish_inline(),
            TagEnd::BlockQuote(_) => {
                self.finish_inline();
                if let Some(Container::Quote { kind, blocks }) = self.stack.pop() {
                    self.add_block(Block::Quote { kind, blocks });
                }
            }
            TagEnd::CodeBlock => {
                if let Some((lang, code)) = self.code_block.take() {
                    let code = code.trim_end_matches('\n').to_owned();
                    self.add_block(Block::Code { lang, code });
                }
            }
            TagEnd::List(_) => {
                self.finish_inline();
                if let Some(Container::List { start, items }) = self.stack.pop() {
                    self.add_block(Block::List { start, items });
                }
            }
            TagEnd::Item => {
                self.finish_inline();
                if let Some(Container::Item(item)) = self.stack.pop()
                    && let Some(Container::List { items, .. }) = self.stack.last_mut()
                {
                    items.push(item);
                }
            }
            TagEnd::TableHead => {
                if let Some(table) = &mut self.table {
                    table.header_rows = table.rows.len();
                }
            }
            TagEnd::TableCell => {
                if let Some(table) = &mut self.table
                    && let (Some(cell), Some(row)) = (table.cell.take(), table.rows.last_mut())
                {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.add_block(Block::Table(render_table(&table)));
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strikethrough = self.strikethrough.saturating_sub(1),
            TagEnd::Superscript | TagEnd::Subscript => self.small = self.small.saturating_sub(1),
            TagEnd::Link => {
                self.link_depth = self.link_depth.saturating_sub(1);
                if self.link_depth == 0 {
                    self.link = None;
                }
            }
            TagEnd::Image => {
                if let Some(Image { url, alt }) = self.image.take() {
                    let label = if alt.is_empty() { url.clone() } else { alt };
                    self.count(&label);
                    let text = format!("🖼 {label}");
                    if self.link_depth == 0 {
                        self.push_link(&text, &url);
                    } else {
                        self.push(&text, self.style());
                    }
                }
            }
            _ => {}
        }
    }

    /// The style of text at the current nesting of emphasis, strong text and so on.
    fn style(&self) -> Style {
        Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strikethrough: self.strikethrough > 0,
            small: self.small > 0,
            ..Style::default()
        }
    }

    fn open_inline(&mut self, kind: InlineKind) {
        self.finish_inline();
        self.inline = Some(OpenInline {
            kind,
            spans: Vec::new(),
        });
    }

    /// Turns the paragraph or heading being collected into a block.
    fn finish_inline(&mut self) {
        let Some(OpenInline { kind, mut spans }) = self.inline.take() else {
            return;
        };
        while let Some(last) = spans.last_mut() {
            last.text.truncate(last.text.trim_end_matches('\n').len());
            if !last.text.is_empty() {
                break;
            }
            spans.pop();
        }
        if spans.iter().all(|span| span.text.trim().is_empty()) {
            return;
        }
        self.add_block(match kind {
            InlineKind::Paragraph => Block::Paragraph(spans),
            InlineKind::Heading(level) => Block::Heading(level, spans),
        });
    }

    fn add_block(&mut self, block: Block) {
        self.finish_inline();
        match self.stack.last_mut() {
            Some(Container::Root(blocks) | Container::Quote { blocks, .. }) => blocks.push(block),
            Some(Container::Item(item)) => item.blocks.push(block),
            // Lists only ever contain items.
            Some(Container::List { .. }) | None => {}
        }
    }

    /// The spans of the table cell or paragraph being built. Tight list items have text
    /// without a paragraph around it, so one is opened on demand.
    fn spans(&mut self) -> &mut Inline {
        if let Some(cell) = self.table.as_mut().and_then(|t| t.cell.as_mut()) {
            return &mut cell.spans;
        }
        &mut self
            .inline
            .get_or_insert_with(|| OpenInline {
                kind: InlineKind::Paragraph,
                spans: Vec::new(),
            })
            .spans
    }

    /// Appends text in `style`, linking it if it's inside a link.
    fn push(&mut self, text: &str, style: Style) {
        let link = self.link.clone();
        push_span(self.spans(), text, style, link.as_deref());
    }

    fn push_link(&mut self, text: &str, url: &str) {
        let style = self.style();
        push_span(self.spans(), text, style, Some(url));
    }

    fn count(&mut self, text: &str) {
        if let Some(cell) = self.table.as_mut().and_then(|t| t.cell.as_mut()) {
            cell.width += text.chars().count();
        }
    }

    fn flush_text(&mut self) {
        if self.pending_text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.pending_text);
        self.count(&text);
        if self.link_depth > 0 {
            self.push(&text, self.style());
        } else {
            self.push_linkified(&text);
        }
    }

    /// GFM autolinks bare `http(s)://` URLs.
    fn push_linkified(&mut self, text: &str) {
        let style = self.style();
        let mut rest = text;
        while let Some(start) = ["https://", "http://"]
            .iter()
            .filter_map(|scheme| rest.find(scheme))
            .min()
        {
            let (before, tail) = rest.split_at(start);
            let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
            let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '\'', '"']);
            self.push(before, style);
            self.push_link(url, url);
            rest = &tail[url.len()..];
        }
        self.push(rest, style);
    }
}

fn render_table(table: &Table) -> Inline {
    let column_count = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0; column_count];
    for row in &table.rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.width);
        }
    }

    let plain = Style {
        monospace: true,
        ..Style::default()
    };
    let muted = Style {
        muted: true,
        ..plain
    };
    let mut spans = Inline::new();
    for (row_index, row) in table.rows.iter().enumerate() {
        if row_index > 0 {
            push_span(&mut spans, "\n", plain, None);
        }
        let is_header = row_index < table.header_rows;
        for (i, width) in widths.iter().enumerate() {
            if i > 0 {
                push_span(&mut spans, " │ ", muted, None);
            }
            let (cell, cell_width) = row
                .get(i)
                .map_or((&[][..], 0), |c| (c.spans.as_slice(), c.width));
            let pad = width - cell_width;
            let (left, right) = match table.alignments.get(i) {
                Some(Alignment::Right) => (pad, 0),
                Some(Alignment::Center) => (pad / 2, pad - pad / 2),
                _ => (0, pad),
            };
            push_span(&mut spans, &" ".repeat(left), plain, None);
            for span in cell {
                let style = Style {
                    monospace: true,
                    bold: span.style.bold || is_header,
                    ..span.style
                };
                push_span(&mut spans, &span.text, style, span.link.as_deref());
            }
            push_span(&mut spans, &" ".repeat(right), plain, None);
        }
        if row_index + 1 == table.header_rows {
            let rule: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
            push_span(&mut spans, "\n", plain, None);
            push_span(&mut spans, &rule.join("─┼─"), muted, None);
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::{Block, Span, Style, parse};

    /// The text of `inline` without its styling.
    fn plain_text(inline: &[Span]) -> String {
        inline.iter().map(|span| span.text.as_str()).collect()
    }

    /// Parses `markdown`, leaving out the space for blank lines.
    fn parse_content(markdown: &str) -> Vec<Block> {
        let mut blocks = parse(markdown);
        blocks.retain(|block| !matches!(block, Block::Space(_)));
        blocks
    }

    /// The span holding `text`, which must be the whole of one span.
    fn span<'a>(spans: &'a [Span], text: &str) -> &'a Span {
        spans
            .iter()
            .find(|span| span.text == text)
            .unwrap_or_else(|| panic!("no span {text:?} in {spans:?}"))
    }

    #[test]
    fn renders_inline_styles() {
        let blocks = parse("Some **bold**, *italic*, ~~gone~~ and `code <x>`.");
        let [Block::Paragraph(p)] = blocks.as_slice() else {
            panic!("{blocks:?}")
        };
        assert!(span(p, "bold").style.bold);
        assert!(span(p, "italic").style.italic);
        assert!(span(p, "gone").style.strikethrough);
        assert!(span(p, "code <x>").style.code);
        assert_eq!(span(p, "Some ").style, Style::default());
    }

    #[test]
    fn keeps_blank_lines_between_blocks() {
        let blocks = parse("a\n\n\n\nb\n\nc\n- x\n\n\n# H");
        let [
            Block::Paragraph(_),
            Block::Space(3),
            Block::Paragraph(_),
            Block::Space(1),
            Block::Paragraph(_),
            Block::List { .. },
            Block::Space(2),
            Block::Heading(..),
        ] = blocks.as_slice()
        else {
            panic!("{blocks:?}")
        };
        let blocks = parse("```\ncode\n\n\nmore\n```");
        assert!(
            matches!(blocks.as_slice(), [Block::Code { .. }]),
            "{blocks:?}"
        );
    }

    #[test]
    fn single_newlines_are_line_breaks() {
        let blocks = parse("first line\nsecond line\n\nnext paragraph");
        let [Block::Paragraph(a), Block::Space(1), Block::Paragraph(b)] = blocks.as_slice() else {
            panic!("{blocks:?}")
        };
        assert_eq!(plain_text(a), "first line\nsecond line");
        assert_eq!(plain_text(b), "next paragraph");
    }

    #[test]
    fn builds_nested_and_task_lists() {
        let blocks =
            parse_content("- [x] done\n- [ ] todo\n  1. nested\n  2. list\n\n3. three\n4. four");
        let [
            Block::List { start: None, items },
            Block::List {
                start: Some(3),
                items: numbered,
            },
        ] = blocks.as_slice()
        else {
            panic!("{blocks:?}")
        };
        assert_eq!(items[0].task.as_ref().map(|t| t.checked), Some(true));
        assert_eq!(items[1].task.as_ref().map(|t| t.checked), Some(false));
        let [
            Block::Paragraph(todo),
            Block::List {
                start: Some(1),
                items: nested,
            },
        ] = items[1].blocks.as_slice()
        else {
            panic!("{:?}", items[1].blocks)
        };
        assert_eq!(plain_text(todo), "todo");
        assert_eq!(nested.len(), 2);
        assert_eq!(numbered.len(), 2);
    }

    #[test]
    fn renders_gfm_blocks() {
        let md = "# Title\n\nIntro with https://example.com/a_b?x=1&y=2.\n\n\
                  > quoted <tag>\n\n```rust\nfn main() {}\n```\n\n\
                  | a | b |\n|:-|-:|\n| 1 | **22** |\n\n---\n\n![alt](img.png) [link](https://x.y)";
        let blocks = parse_content(md);
        assert!(matches!(blocks[0], Block::Heading(1, _)));
        let Block::Paragraph(intro) = &blocks[1] else {
            panic!("{blocks:?}")
        };
        let url = "https://example.com/a_b?x=1&y=2";
        assert_eq!(span(intro, url).link.as_deref(), Some(url));
        assert_eq!(span(intro, ".").link, None);
        assert!(matches!(&blocks[3], Block::Code { lang: Some(l), .. } if l == "rust"));
        let Block::Table(table) = &blocks[4] else {
            panic!("{blocks:?}")
        };
        assert_eq!(
            plain_text(table),
            "a │  b\n──┼───\n1 │ 22",
            "columns are aligned"
        );
        assert!(span(table, "22").style.bold);
        assert!(matches!(blocks[5], Block::Rule));
        let Block::Paragraph(links) = &blocks[6] else {
            panic!("{blocks:?}")
        };
        assert_eq!(span(links, "🖼 alt").link.as_deref(), Some("img.png"));
        assert_eq!(span(links, "link").link.as_deref(), Some("https://x.y"));
    }

    #[test]
    fn toggles_task_markers_in_source() {
        let md = "intro\n\n- [ ] first\n  - [X] nested\n- [x] last\n";
        let tasks: Vec<_> = {
            fn collect(blocks: &[Block], out: &mut Vec<super::Task>) {
                for block in blocks {
                    if let Block::List { items, .. } = block {
                        for item in items {
                            out.extend(item.task.clone());
                            collect(&item.blocks, out);
                        }
                    }
                }
            }
            let mut out = Vec::new();
            collect(&parse(md), &mut out);
            out
        };
        assert_eq!(tasks.len(), 3);
        for task in &tasks {
            assert!(matches!(&md[task.marker.clone()], "[ ]" | "[x]" | "[X]"));
        }
        let md = super::set_task(md, &tasks[0].marker, true);
        let md = super::set_task(&md, &tasks[1].marker, false);
        assert_eq!(md, "intro\n\n- [x] first\n  - [ ] nested\n- [x] last\n");
    }
}
