//! Pure, GTK-free Markdown parser producing a presentation-oriented document
//! model for the read-only Markdown Preview.
//!
//! Uses CommonMark plus GitHub Flavored Markdown tables, strikethrough and
//! task lists via `pulldown-cmark`.

use std::path::Path;

use pulldown_cmark::{
    Alignment as CmarkAlignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd,
};

/// True when a file name or path has a `.md` or `.markdown` extension
/// (ASCII case-insensitive).
pub fn is_markdown_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// Parsed Markdown document ready for read-only presentation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

/// Top-level or nested block element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph {
        inlines: Vec<Inline>,
    },
    Quote {
        blocks: Vec<Block>,
    },
    Code {
        info: Option<String>,
        code: String,
    },
    List {
        /// `Some(start)` for ordered lists, `None` for bullet lists.
        ordered_start: Option<u64>,
        items: Vec<ListItem>,
    },
    Table {
        alignments: Vec<Alignment>,
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineStyle {
    Strong,
    Emphasis,
    Strikethrough,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Code(String),
    SoftBreak,
    HardBreak,
    Styled {
        style: InlineStyle,
        children: Vec<Inline>,
    },
    Link {
        dest: String,
        children: Vec<Inline>,
    },
    Image {
        alt: String,
        dest: String,
    },
}

/// Parse UTF-8 Markdown into a structured presentation document.
pub fn parse(input: &str) -> Document {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);

    let parser = Parser::new_ext(input, options);
    let mut builder = Builder::default();
    for event in parser {
        builder.handle(event);
    }
    builder.finish()
}

enum BlockFrame {
    Root(Vec<Block>),
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    BlockQuote(Vec<Block>),
    CodeBlock {
        info: Option<String>,
        code: String,
    },
    List {
        ordered_start: Option<u64>,
        items: Vec<ListItem>,
    },
    Item {
        task: Option<bool>,
        blocks: Vec<Block>,
        pending_inlines: Vec<Inline>,
    },
    Table {
        alignments: Vec<Alignment>,
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        in_head: bool,
        current_row: Vec<Vec<Inline>>,
    },
    TableCell(Vec<Inline>),
}

enum InlineFrame {
    Styled {
        style: InlineStyle,
        children: Vec<Inline>,
    },
    Link {
        dest: String,
        children: Vec<Inline>,
    },
    Image {
        dest: String,
        alt: String,
    },
}

struct Builder {
    blocks: Vec<BlockFrame>,
    inlines: Vec<InlineFrame>,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            blocks: vec![BlockFrame::Root(Vec::new())],
            inlines: Vec::new(),
        }
    }
}

impl Builder {
    fn handle(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => self.push_text(&text),
            Event::Code(code) => self.push_inline(Inline::Code(code.into_string())),
            Event::InlineHtml(html) => self.push_text(&html),
            Event::Html(html) => self.push_html_block(&html),
            Event::SoftBreak => self.push_inline(Inline::SoftBreak),
            Event::HardBreak => self.push_inline(Inline::HardBreak),
            Event::Rule => self.push_block(Block::Rule),
            Event::TaskListMarker(checked) => {
                if let Some(BlockFrame::Item { task, .. }) = self.blocks.last_mut()
                    && task.is_none()
                {
                    *task = Some(checked);
                }
            }
            Event::FootnoteReference(name) => {
                self.push_inline(Inline::Text(format!("[{name}]")));
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => {
                self.push_inline(Inline::Code(math.into_string()));
            }
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush_item_inlines();
                self.blocks.push(BlockFrame::Heading {
                    level: level as u8,
                    inlines: Vec::new(),
                });
            }
            Tag::Paragraph => {
                self.flush_item_inlines();
                self.blocks.push(BlockFrame::Paragraph(Vec::new()));
            }
            Tag::BlockQuote(_) => {
                self.flush_item_inlines();
                self.blocks.push(BlockFrame::BlockQuote(Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.flush_item_inlines();
                let info = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let trimmed = info.trim();
                        (!trimmed.is_empty()).then(|| trimmed.to_string())
                    }
                    CodeBlockKind::Indented => None,
                };
                self.blocks.push(BlockFrame::CodeBlock {
                    info,
                    code: String::new(),
                });
            }
            Tag::List(ordered_start) => {
                self.flush_item_inlines();
                self.blocks.push(BlockFrame::List {
                    ordered_start,
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.blocks.push(BlockFrame::Item {
                    task: None,
                    blocks: Vec::new(),
                    pending_inlines: Vec::new(),
                });
            }
            Tag::Table(alignments) => {
                self.flush_item_inlines();
                let alignments = alignments
                    .into_iter()
                    .map(|align| match align {
                        CmarkAlignment::None => Alignment::None,
                        CmarkAlignment::Left => Alignment::Left,
                        CmarkAlignment::Center => Alignment::Center,
                        CmarkAlignment::Right => Alignment::Right,
                    })
                    .collect();
                self.blocks.push(BlockFrame::Table {
                    alignments,
                    headers: Vec::new(),
                    rows: Vec::new(),
                    in_head: false,
                    current_row: Vec::new(),
                });
            }
            Tag::TableHead => {
                if let Some(BlockFrame::Table {
                    in_head,
                    current_row,
                    ..
                }) = self.blocks.last_mut()
                {
                    *in_head = true;
                    current_row.clear();
                }
            }
            Tag::TableRow => {
                if let Some(BlockFrame::Table { current_row, .. }) = self.blocks.last_mut() {
                    current_row.clear();
                }
            }
            Tag::TableCell => {
                self.blocks.push(BlockFrame::TableCell(Vec::new()));
            }
            Tag::Strong => {
                self.inlines.push(InlineFrame::Styled {
                    style: InlineStyle::Strong,
                    children: Vec::new(),
                });
            }
            Tag::Emphasis => {
                self.inlines.push(InlineFrame::Styled {
                    style: InlineStyle::Emphasis,
                    children: Vec::new(),
                });
            }
            Tag::Strikethrough => {
                self.inlines.push(InlineFrame::Styled {
                    style: InlineStyle::Strikethrough,
                    children: Vec::new(),
                });
            }
            Tag::Link { dest_url, .. } => {
                self.inlines.push(InlineFrame::Link {
                    dest: dest_url.into_string(),
                    children: Vec::new(),
                });
            }
            Tag::Image { dest_url, .. } => {
                self.inlines.push(InlineFrame::Image {
                    dest: dest_url.into_string(),
                    alt: String::new(),
                });
            }
            Tag::HtmlBlock
            | Tag::FootnoteDefinition(_)
            | Tag::MetadataBlock(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Heading(_) => {
                if let Some(BlockFrame::Heading { level, inlines }) = self.blocks.pop() {
                    self.push_block(Block::Heading { level, inlines });
                }
            }
            TagEnd::Paragraph => {
                if let Some(BlockFrame::Paragraph(inlines)) = self.blocks.pop() {
                    self.push_block(Block::Paragraph { inlines });
                }
            }
            TagEnd::BlockQuote(_) => {
                if let Some(BlockFrame::BlockQuote(blocks)) = self.blocks.pop() {
                    self.push_block(Block::Quote { blocks });
                }
            }
            TagEnd::CodeBlock => {
                if let Some(BlockFrame::CodeBlock { info, mut code }) = self.blocks.pop() {
                    if code.ends_with('\n') {
                        code.pop();
                    }
                    self.push_block(Block::Code { info, code });
                }
            }
            TagEnd::List(_) => {
                if let Some(BlockFrame::List {
                    ordered_start,
                    items,
                }) = self.blocks.pop()
                {
                    self.push_block(Block::List {
                        ordered_start,
                        items,
                    });
                }
            }
            TagEnd::Item => {
                self.flush_item_inlines();
                if let Some(BlockFrame::Item { task, blocks, .. }) = self.blocks.pop()
                    && let Some(BlockFrame::List { items, .. }) = self.blocks.last_mut()
                {
                    items.push(ListItem { task, blocks });
                }
            }
            TagEnd::Table => {
                if let Some(BlockFrame::Table {
                    alignments,
                    headers,
                    rows,
                    ..
                }) = self.blocks.pop()
                {
                    self.push_block(Block::Table {
                        alignments,
                        headers,
                        rows,
                    });
                }
            }
            TagEnd::TableHead => {
                if let Some(BlockFrame::Table {
                    headers,
                    in_head,
                    current_row,
                    ..
                }) = self.blocks.last_mut()
                {
                    *headers = std::mem::take(current_row);
                    *in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(BlockFrame::Table {
                    rows,
                    in_head,
                    current_row,
                    ..
                }) = self.blocks.last_mut()
                    && !*in_head
                {
                    rows.push(std::mem::take(current_row));
                }
            }
            TagEnd::TableCell => {
                if let Some(BlockFrame::TableCell(inlines)) = self.blocks.pop()
                    && let Some(BlockFrame::Table { current_row, .. }) = self.blocks.last_mut()
                {
                    current_row.push(inlines);
                }
            }
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => {
                if let Some(InlineFrame::Styled { style, children }) = self.inlines.pop() {
                    self.push_inline(Inline::Styled { style, children });
                }
            }
            TagEnd::Link => {
                if let Some(InlineFrame::Link { dest, children }) = self.inlines.pop() {
                    self.push_inline(Inline::Link { dest, children });
                }
            }
            TagEnd::Image => {
                if let Some(InlineFrame::Image { dest, alt }) = self.inlines.pop() {
                    self.push_inline(Inline::Image { alt, dest });
                }
            }
            TagEnd::HtmlBlock
            | TagEnd::FootnoteDefinition
            | TagEnd::MetadataBlock(_)
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Superscript
            | TagEnd::Subscript => {}
        }
    }

    fn push_text(&mut self, text: &str) {
        if let Some(InlineFrame::Image { alt, .. }) = self.inlines.last_mut() {
            alt.push_str(text);
            return;
        }
        if let Some(BlockFrame::CodeBlock { code, .. }) = self.blocks.last_mut() {
            code.push_str(text);
            return;
        }
        self.push_inline(Inline::Text(text.to_string()));
    }

    fn push_html_block(&mut self, html: &str) {
        let trimmed = html.trim();
        if trimmed.is_empty() {
            return;
        }
        self.push_block(Block::Paragraph {
            inlines: vec![Inline::Text(trimmed.to_string())],
        });
    }

    fn push_inline(&mut self, inline: Inline) {
        if let Some(frame) = self.inlines.last_mut() {
            match frame {
                InlineFrame::Styled { children, .. } | InlineFrame::Link { children, .. } => {
                    push_coalesced(children, inline);
                }
                InlineFrame::Image { alt, .. } => match inline {
                    Inline::Text(text) | Inline::Code(text) => alt.push_str(&text),
                    Inline::SoftBreak => alt.push(' '),
                    Inline::HardBreak => alt.push('\n'),
                    _ => {}
                },
            }
            return;
        }

        match self.blocks.last_mut() {
            Some(BlockFrame::Heading { inlines, .. })
            | Some(BlockFrame::Paragraph(inlines))
            | Some(BlockFrame::TableCell(inlines))
            | Some(BlockFrame::Item {
                pending_inlines: inlines,
                ..
            }) => push_coalesced(inlines, inline),
            Some(BlockFrame::CodeBlock { code, .. }) => match inline {
                Inline::Text(text) | Inline::Code(text) => code.push_str(&text),
                Inline::SoftBreak | Inline::HardBreak => code.push('\n'),
                _ => {}
            },
            _ => {}
        }
    }

    fn flush_item_inlines(&mut self) {
        if let Some(BlockFrame::Item {
            blocks,
            pending_inlines,
            ..
        }) = self.blocks.last_mut()
            && !pending_inlines.is_empty()
        {
            let inlines = std::mem::take(pending_inlines);
            blocks.push(Block::Paragraph { inlines });
        }
    }

    fn push_block(&mut self, block: Block) {
        match self.blocks.last_mut() {
            Some(BlockFrame::Root(blocks))
            | Some(BlockFrame::BlockQuote(blocks))
            | Some(BlockFrame::Item { blocks, .. }) => blocks.push(block),
            _ => {}
        }
    }

    fn finish(mut self) -> Document {
        let blocks = match self.blocks.drain(..).next() {
            Some(BlockFrame::Root(blocks)) => blocks,
            _ => Vec::new(),
        };
        Document { blocks }
    }
}

fn push_coalesced(target: &mut Vec<Inline>, inline: Inline) {
    if let (Some(Inline::Text(prev)), Inline::Text(next)) = (target.last_mut(), &inline) {
        prev.push_str(next);
        return;
    }
    target.push(inline);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_markdown_extensions_case_insensitively() {
        assert!(is_markdown_name("README.md"));
        assert!(is_markdown_name("notes.MD"));
        assert!(is_markdown_name("guide.markdown"));
        assert!(is_markdown_name("User Guide.Md"));
        assert!(is_markdown_name("/home/user/docs/scripts.md"));
        assert!(!is_markdown_name("notes.txt"));
        assert!(!is_markdown_name("Makefile"));
        assert!(!is_markdown_name(".md"));
        assert!(!is_markdown_name(""));
    }

    #[test]
    fn parses_headings_paragraphs_and_inline_styles() {
        let doc = parse("# Title\n\nHello **bold** and *italic* and `code` and ~~old~~.\n");
        assert_eq!(
            doc.blocks,
            vec![
                Block::Heading {
                    level: 1,
                    inlines: vec![Inline::Text("Title".to_string())],
                },
                Block::Paragraph {
                    inlines: vec![
                        Inline::Text("Hello ".to_string()),
                        Inline::Styled {
                            style: InlineStyle::Strong,
                            children: vec![Inline::Text("bold".to_string())],
                        },
                        Inline::Text(" and ".to_string()),
                        Inline::Styled {
                            style: InlineStyle::Emphasis,
                            children: vec![Inline::Text("italic".to_string())],
                        },
                        Inline::Text(" and ".to_string()),
                        Inline::Code("code".to_string()),
                        Inline::Text(" and ".to_string()),
                        Inline::Styled {
                            style: InlineStyle::Strikethrough,
                            children: vec![Inline::Text("old".to_string())],
                        },
                        Inline::Text(".".to_string()),
                    ],
                },
            ]
        );
    }

    #[test]
    fn parses_gfm_tables_with_alignment() {
        let md = "| Key | Action |\n| :--- | ---: |\n| `Ctrl+S` | **Save** |\n";
        let doc = parse(md);
        assert_eq!(
            doc.blocks,
            vec![Block::Table {
                alignments: vec![Alignment::Left, Alignment::Right],
                headers: vec![
                    vec![Inline::Text("Key".to_string())],
                    vec![Inline::Text("Action".to_string())],
                ],
                rows: vec![vec![
                    vec![Inline::Code("Ctrl+S".to_string())],
                    vec![Inline::Styled {
                        style: InlineStyle::Strong,
                        children: vec![Inline::Text("Save".to_string())],
                    }],
                ]],
            }]
        );
    }

    #[test]
    fn parses_nested_lists_and_task_items() {
        let md = "- [x] Done\n- [ ] Todo\n  1. First\n  2. Second\n";
        let doc = parse(md);
        assert_eq!(
            doc.blocks,
            vec![Block::List {
                ordered_start: None,
                items: vec![
                    ListItem {
                        task: Some(true),
                        blocks: vec![Block::Paragraph {
                            inlines: vec![Inline::Text("Done".to_string())],
                        }],
                    },
                    ListItem {
                        task: Some(false),
                        blocks: vec![
                            Block::Paragraph {
                                inlines: vec![Inline::Text("Todo".to_string())],
                            },
                            Block::List {
                                ordered_start: Some(1),
                                items: vec![
                                    ListItem {
                                        task: None,
                                        blocks: vec![Block::Paragraph {
                                            inlines: vec![Inline::Text("First".to_string())],
                                        }],
                                    },
                                    ListItem {
                                        task: None,
                                        blocks: vec![Block::Paragraph {
                                            inlines: vec![Inline::Text("Second".to_string())],
                                        }],
                                    },
                                ],
                            },
                        ],
                    },
                ],
            }]
        );
    }

    #[test]
    fn parses_code_blocks_blockquotes_links_and_rules() {
        let md = "> Quoted [link](https://example.com)\n\n---\n\n```rust\nfn main() {}\n```\n";
        let doc = parse(md);
        assert_eq!(
            doc.blocks,
            vec![
                Block::Quote {
                    blocks: vec![Block::Paragraph {
                        inlines: vec![
                            Inline::Text("Quoted ".to_string()),
                            Inline::Link {
                                dest: "https://example.com".to_string(),
                                children: vec![Inline::Text("link".to_string())],
                            },
                        ],
                    }],
                },
                Block::Rule,
                Block::Code {
                    info: Some("rust".to_string()),
                    code: "fn main() {}".to_string(),
                },
            ]
        );
    }
}
