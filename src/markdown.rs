//! Markdown -> flat list of styled blocks rendered by native Slint widgets.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Para,
    Heading(u8),
    Code,
    Quote,
    ListItem,
    /// A task list item (`- [ ] …` / `- [x] …`).
    Task { done: bool },
    Rule,
    /// The title row of a callout (`> [!warning] Title`); the blocks inside
    /// it follow, with the same `callout`.
    CalloutTitle,
    /// A link (`[label](target)` or `![alt](target)`), shown below the text
    /// it appears in: the app shows local images and opens everything else.
    Link,
    /// A table, as aligned rows of text: the header, a line, the rows.
    Table,
    /// Chips under the block before: its tags and footnote references.
    Chips,
    /// A footnote, at the end of the note: `¹ text`.
    Footnote,
}

impl Kind {
    /// Integer encoding shared with `ui/app.slint` (MdBlock.kind).
    pub fn code(self) -> i32 {
        match self {
            Kind::Para => 0,
            Kind::Heading(l) => l as i32,
            Kind::Code => 7,
            Kind::Quote => 8,
            Kind::ListItem => 9,
            Kind::Task { .. } => 13,
            Kind::Rule => 10,
            Kind::Link => 12,
            Kind::CalloutTitle => 14,
            Kind::Table => 15,
            Kind::Chips => 16,
            Kind::Footnote => 17,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Block {
    pub kind: Kind,
    pub text: String,
    pub indent: i32,
    /// Link target, for `Kind::Link`.
    pub target: String,
    /// `Kind::Link` written as an image (`![alt](target)`).
    pub image: bool,
    /// `Kind::Task`: byte offset in the source of its `[ ]` / `[x]`.
    /// In a callout: where the callout starts (identifies it).
    pub pos: usize,
    /// The callout this block is in (its title row included), if any.
    pub callout: Option<Callout>,
    /// `Kind::Table`: its rows of cells, the header first.
    pub cells: Vec<Vec<String>>,
    /// `Kind::Code`: the language it's written in (` ```rust `), if given.
    pub lang: String,
    /// `Kind::Chips`: the chips.
    pub chips: Vec<Chip>,
}

/// A chip under a block: a `#tag` (its `target` is the tag), or a footnote
/// reference (`note` is the footnote's text, `target` empty).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Chip {
    pub label: String,
    pub target: String,
    pub note: String,
}

/// A number written in superscript digits.
fn superscript(n: usize) -> String {
    n.to_string().chars().map(|c| "⁰¹²³⁴⁵⁶⁷⁸⁹".chars().nth(c as usize - '0' as usize).unwrap_or(c)).collect()
}

/// An Obsidian callout: a quote whose first line is `[!type]`, optionally
/// followed by `-` (folded) or `+` (foldable, open) and a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Callout {
    pub color: CalloutColor,
    /// Byte offset in the source where the callout starts.
    pub pos: usize,
    /// `Some(folded)` if it can be folded: folded at first with `-`.
    pub fold: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutColor {
    Blue,
    Green,
    Orange,
    Red,
    Purple,
    Grey,
}

impl CalloutColor {
    /// Integer encoding shared with `ui/app.slint` (MdBlock.callout).
    pub fn code(self) -> i32 {
        match self {
            CalloutColor::Blue => 1,
            CalloutColor::Green => 2,
            CalloutColor::Orange => 3,
            CalloutColor::Red => 4,
            CalloutColor::Purple => 5,
            CalloutColor::Grey => 6,
        }
    }
}

/// Highlights (`==text==`) in a piece of text: byte ranges from the opening
/// `==` to after the closing one. The text can't start or end with a space,
/// and a run of three or more `=` isn't a marker.
pub fn highlight_ranges(s: &str) -> Vec<std::ops::Range<usize>> {
    let b = s.as_bytes();
    let is_marker = |i: usize| {
        i + 1 < b.len() && b[i] == b'=' && b[i + 1] == b'=' && (i == 0 || b[i - 1] != b'=') && b.get(i + 2) != Some(&b'=')
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < b.len() {
        if is_marker(i) && b.get(i + 2).is_some_and(|c| !c.is_ascii_whitespace()) {
            let close = (i + 3..b.len().saturating_sub(1)).find(|&j| is_marker(j) && !b[j - 1].is_ascii_whitespace());
            if let Some(j) = close {
                out.push(i..j + 2);
                i = j + 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The text without its highlight markers (the preview shows plain text).
fn strip_highlights(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for r in highlight_ranges(s) {
        out.push_str(&s[last..r.start]);
        out.push_str(&s[r.start + 2..r.end - 2]);
        last = r.end;
    }
    out.push_str(&s[last..]);
    out
}

/// The colour of a callout type.
pub fn callout_color(kind: &str) -> CalloutColor {
    callout_style(kind).0
}

/// The type's colour and icon (Obsidian's types and their aliases; unknown
/// types look like a note).
fn callout_style(kind: &str) -> (CalloutColor, &'static str) {
    use CalloutColor::*;
    match kind {
        "abstract" | "summary" | "tldr" => (Blue, "📄"),
        "info" => (Blue, "ℹ️"),
        "todo" => (Blue, "☑️"),
        "tip" | "hint" | "important" => (Green, "💡"),
        "success" | "check" | "done" => (Green, "✅"),
        "question" | "help" | "faq" => (Orange, "❓"),
        "warning" | "caution" | "attention" => (Orange, "⚠️"),
        "failure" | "fail" | "missing" => (Red, "❌"),
        "danger" | "error" => (Red, "⛔"),
        "bug" => (Red, "🐞"),
        "example" => (Purple, "📋"),
        "quote" | "cite" => (Grey, "❝"),
        _ => (Blue, "📝"),
    }
}

/// The callout types `!type` can start (any type works in `> [!type]`).
const SHORT_TYPES: &[&str] = &[
    "note", "abstract", "summary", "tldr", "info", "todo", "tip", "hint", "important", "success", "check", "done",
    "question", "help", "faq", "warning", "caution", "attention", "failure", "fail", "missing", "danger", "error",
    "bug", "example", "quote", "cite",
];

/// A short callout's first line, `!type- Title` (fold marker and title
/// optional; only the types in `SHORT_TYPES`, so that "!Wow" stays text):
/// its type, fold marker, title, and the length of `!type-`.
pub fn parse_short_callout_line(line: &str) -> Option<(String, Option<bool>, String, usize)> {
    let rest = line.strip_prefix('!')?;
    let n = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
    let kind = rest[..n].to_ascii_lowercase();
    if !SHORT_TYPES.contains(&kind.as_str()) {
        return None;
    }
    let mut after = &rest[n..];
    let fold = match after.chars().next() {
        Some('-') => Some(true),
        Some('+') => Some(false),
        _ => None,
    };
    if fold.is_some() {
        after = &after[1..];
    }
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    let marker = line.len() - after.len();
    let mut title = after.trim().to_string();
    if title.is_empty() {
        let mut c = kind.chars();
        title = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    }
    Some((kind, fold, title, marker))
}

/// A short callout (`!type Title` at `start`, where a paragraph starts):
/// its type, fold, title, the length of `!type-`, and where it ends: at
/// the next blank line, so what follows without one (more lines, a list)
/// is in it.
pub fn short_callout_at(src: &str, start: usize) -> Option<(String, Option<bool>, String, usize, usize)> {
    let line_end = src[start..].find('\n').map_or(src.len(), |i| start + i);
    let (kind, fold, title, marker) = parse_short_callout_line(&src[start..line_end])?;
    let mut end = src.len();
    let mut at = line_end;
    while at < src.len() {
        let next = src[at + 1..].find('\n').map_or(src.len(), |i| at + 1 + i);
        if src[at + 1..next].trim().is_empty() {
            end = at + 1;
            break;
        }
        at = next;
    }
    Some((kind, fold, title, marker, end))
}

/// A callout's first line (`[!type]-  Title`, after the `>`): its type,
/// fold marker and title. The title defaults to the type's name.
pub fn parse_callout_line(line: &str) -> Option<(String, Option<bool>, String)> {
    let rest = line.trim_start().strip_prefix("[!")?;
    let end = rest.find(']')?;
    let kind = rest[..end].trim().to_lowercase();
    if kind.is_empty() || kind.contains(char::is_whitespace) {
        return None;
    }
    let mut rest = &rest[end + 1..];
    let fold = match rest.chars().next() {
        Some('-') => Some(true),
        Some('+') => Some(false),
        _ => None,
    };
    if fold.is_some() {
        rest = &rest[1..];
    }
    let mut title = rest.trim().to_string();
    if title.is_empty() {
        let mut c = kind.chars();
        title = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    }
    Some((kind, fold, title))
}

struct State {
    out: Vec<Block>,
    buf: String,
    cur: Option<(Kind, i32)>,
    lists: Vec<Option<u64>>,
    quote: i32,
    /// Links in the current block: (target, label, is image), emitted after it.
    links: Vec<(String, String, bool)>,
    /// Open link: its target, where its label starts in `buf`, is an image.
    open_link: Option<(String, usize, bool)>,
    /// Offset of the current block's task marker.
    task_pos: usize,
    /// The callout being read, and the quote depth it started at.
    callout: Option<(Callout, i32)>,
    /// A short callout (`!type`) being read: where it ends.
    short_end: Option<usize>,
    /// The callout's first line (its `[!type] title`) is still in the text
    /// to come and must be left out.
    skip_callout_line: bool,
    /// Inside `~~struck through~~` text.
    strike: u32,
    /// The table being read: its rows of cells, and whether the first is
    /// the header.
    table: Option<(Vec<Vec<String>>, bool)>,
    /// The current block's text that can have tags: no code, no links.
    plain: String,
    /// The current block's footnote references: (number, label).
    refs: Vec<(usize, String)>,
    /// Footnote labels, in the order they're first referred to.
    footnotes: Vec<String>,
    /// The footnote definition being read: its label, and where its blocks
    /// start in `out`.
    footnote_def: Option<(String, usize)>,
    /// Footnote definitions read: their labels and blocks.
    footnote_defs: Vec<(String, Vec<Block>)>,
    /// The code block's language.
    lang: String,
}

/// Text drawn struck through: each character followed by a combining
/// long stroke (Slint's `Text` has no strikethrough).
fn struck(t: &str) -> String {
    let mut out = String::with_capacity(t.len() * 3);
    for c in t.chars() {
        out.push(c);
        if !c.is_whitespace() {
            out.push('\u{0336}');
        }
    }
    out
}

/// A table's rows as aligned text: columns padded to their widest cell,
/// split by `│`, and a line under the header.
fn table_text(rows: &[Vec<String>], header: bool) -> String {
    use unicode_width::UnicodeWidthStr;
    // Combining strokes take no room.
    let width = |c: &str| c.replace('\u{0336}', "").width();
    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..ncols)
        .map(|i| rows.iter().map(|r| r.get(i).map_or(0, |c| width(c))).max().unwrap_or(0))
        .collect();
    let mut lines = Vec::new();
    for (n, row) in rows.iter().enumerate() {
        let cells: Vec<String> = (0..ncols)
            .map(|i| {
                let c = row.get(i).map_or("", String::as_str);
                format!("{c}{}", " ".repeat(widths[i] - width(c)))
            })
            .collect();
        lines.push(cells.join(" │ ").trim_end().to_string());
        if n == 0 && header {
            lines.push(widths.iter().map(|w| "─".repeat(*w)).collect::<Vec<_>>().join("─┼─"));
        }
    }
    lines.join("\n")
}

impl State {
    fn flush(&mut self) {
        if let Some((kind, indent)) = self.cur.take() {
            let text = if kind == Kind::Code {
                self.buf.trim_end_matches('\n').to_string()
            } else {
                self.buf.trim().to_string()
            };
            let text = if self.skip_callout_line && kind != Kind::Code {
                self.skip_callout_line = false;
                text.split_once('\n').map_or(String::new(), |(_, rest)| rest.trim().to_string())
            } else {
                text
            };
            let text = if matches!(kind, Kind::Code | Kind::Table) { text } else { strip_highlights(&text) };
            let callout = self.callout.map(|(c, _)| c);
            if !text.is_empty() || matches!(kind, Kind::Task { .. }) {
                let pos = match (kind, callout) {
                    (Kind::Task { .. }, _) => self.task_pos,
                    (_, Some(c)) => c.pos,
                    _ => 0,
                };
                let lang = if kind == Kind::Code { std::mem::take(&mut self.lang) } else { String::new() };
                self.out.push(Block { kind, text, indent, pos, callout, lang, ..Default::default() });
            }
            let pos = callout.map_or(0, |c| c.pos);
            for (target, label, image) in self.links.drain(..) {
                self.out.push(Block { kind: Kind::Link, text: label, indent, target, image, pos, callout, ..Default::default() });
            }
            let mut chips: Vec<Chip> = self
                .refs
                .drain(..)
                .map(|(n, label)| Chip { label: superscript(n), target: String::new(), note: label })
                .collect();
            for t in crate::tags::find(&self.plain) {
                let tag = format!("#{}", t.name);
                if !chips.iter().any(|c| c.target.eq_ignore_ascii_case(&tag)) {
                    chips.push(Chip { label: tag.clone(), target: tag, note: String::new() });
                }
            }
            if !chips.is_empty() {
                self.out.push(Block { kind: Kind::Chips, indent, pos, callout, chips, ..Default::default() });
            }
        }
        self.refs.clear();
        self.plain.clear();
        self.buf.clear();
    }

    fn start_link(&mut self, target: &str, image: bool) {
        self.ensure_open();
        self.open_link = Some((target.to_string(), self.buf.len(), image));
    }

    fn end_link(&mut self) {
        if let Some((target, start, image)) = self.open_link.take() {
            let label = self.buf[start..].trim().to_string();
            // A picture's alt text is its caption, not part of the sentence.
            if image {
                self.buf.truncate(start);
            }
            let label = if label.is_empty() { target.rsplit('/').next().unwrap_or(&target).to_string() } else { label };
            self.links.push((target, label, image));
        }
    }

    /// Quote levels that indent: the callout's own doesn't.
    fn quote_depth(&self) -> i32 {
        self.quote - self.callout.map_or(0, |(_, d)| d)
    }

    fn indent(&self) -> i32 {
        self.lists.len().saturating_sub(1) as i32 + self.quote_depth()
    }

    fn ensure_open(&mut self) {
        if self.cur.is_none() {
            let q = self.quote_depth();
            let kind = if q > 0 { Kind::Quote } else { Kind::Para };
            let indent = if self.lists.is_empty() { (q - 1).max(0) } else { self.lists.len() as i32 };
            self.cur = Some((kind, indent));
        }
    }
}

pub fn parse(src: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_WIKILINKS;
    let mut s = State {
        out: Vec::new(),
        buf: String::new(),
        cur: None,
        lists: Vec::new(),
        quote: 0,
        links: Vec::new(),
        open_link: None,
        task_pos: 0,
        callout: None,
        short_end: None,
        skip_callout_line: false,
        strike: 0,
        table: None,
        plain: String::new(),
        refs: Vec::new(),
        footnotes: Vec::new(),
        footnote_def: None,
        footnote_defs: Vec::new(),
        lang: String::new(),
    };

    for (ev, range) in Parser::new_ext(src, opts).into_offset_iter() {
        let is_text = matches!(ev, Event::Text(_));
        // A short callout ends where the next block starts after it.
        if let Event::Start(_) = ev {
            if s.short_end.is_some_and(|end| range.start >= end) {
                s.flush();
                s.short_end = None;
                s.callout = None;
                s.skip_callout_line = false;
            }
        }
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    s.flush();
                    let l = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    s.cur = Some((Kind::Heading(l), 0));
                }
                Tag::Paragraph => {
                    // A short callout: `!type Title`.
                    if s.callout.is_none() && s.cur.is_none() {
                        if let Some((kind, fold, title, _, end)) = short_callout_at(src, range.start) {
                            let (color, icon) = callout_style(&kind);
                            let c = Callout { color, pos: range.start, fold };
                            s.out.push(Block {
                                kind: Kind::CalloutTitle,
                                text: format!("{icon} {title}"),
                                indent: (s.quote - 1).max(0) + s.lists.len() as i32,
                                pos: range.start,
                                callout: Some(c),
                                ..Default::default()
                            });
                            s.callout = Some((c, s.quote));
                            s.short_end = Some(end);
                            s.skip_callout_line = true;
                        }
                    }
                    s.ensure_open()
                }
                Tag::CodeBlock(k) => {
                    s.flush();
                    s.cur = Some((Kind::Code, s.indent()));
                    if let CodeBlockKind::Fenced(info) = k {
                        s.lang = info.split([' ', ',', '{']).next().unwrap_or("").to_string();
                    }
                }
                Tag::FootnoteDefinition(label) => {
                    s.flush();
                    s.footnote_def = Some((label.to_string(), s.out.len()));
                }
                Tag::BlockQuote(_) => {
                    s.flush();
                    s.quote += 1;
                    // A callout? Its first line, after the `>`s.
                    if s.callout.is_none() {
                        let first = src[range.clone()].lines().next().unwrap_or("");
                        let line = first.trim_start().trim_start_matches(['>', ' ']);
                        if let Some((kind, fold, title)) = parse_callout_line(line) {
                            let (color, icon) = callout_style(&kind);
                            let c = Callout { color, pos: range.start, fold };
                            s.out.push(Block {
                                kind: Kind::CalloutTitle,
                                text: format!("{icon} {title}"),
                                indent: (s.quote - 1).max(0) + s.lists.len() as i32,
                                target: String::new(),
                                image: false,
                                pos: range.start,
                                callout: Some(c),
                                ..Default::default()
                            });
                            s.callout = Some((c, s.quote));
                            s.skip_callout_line = true;
                        }
                    }
                }
                Tag::List(start) => {
                    s.flush();
                    s.lists.push(start);
                }
                Tag::Item => {
                    s.flush();
                    let indent = s.indent();
                    let prefix = match s.lists.last_mut() {
                        Some(Some(n)) => {
                            let p = format!("{n}. ");
                            *n += 1;
                            p
                        }
                        _ => "• ".to_string(),
                    };
                    s.cur = Some((Kind::ListItem, indent));
                    s.buf.push_str(&prefix);
                }
                Tag::Table(_) => {
                    s.flush();
                    s.table = Some((Vec::new(), false));
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some((rows, header)) = s.table.as_mut() {
                        *header |= matches!(tag, Tag::TableHead);
                        rows.push(Vec::new());
                    }
                }
                Tag::TableCell => s.buf.clear(),
                Tag::Strikethrough => s.strike += 1,
                // A link to a note: its target is kept as `[[Name]]`.
                Tag::Link { link_type: LinkType::WikiLink { .. }, dest_url, .. } => {
                    s.start_link(&format!("[[{dest_url}]]"), false)
                }
                Tag::Link { dest_url, .. } => s.start_link(&dest_url, false),
                Tag::Image { dest_url, .. } => s.start_link(&dest_url, true),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Item | TagEnd::Paragraph => s.flush(),
                TagEnd::BlockQuote(_) => {
                    s.flush();
                    if s.callout.is_some_and(|(_, d)| d == s.quote) {
                        s.callout = None;
                        s.short_end = None;
                        s.skip_callout_line = false;
                    }
                    s.quote -= 1;
                }
                TagEnd::List(_) => {
                    s.flush();
                    s.lists.pop();
                }
                TagEnd::TableCell => {
                    let cell = strip_highlights(s.buf.trim());
                    s.buf.clear();
                    if let Some(row) = s.table.as_mut().and_then(|(rows, _)| rows.last_mut()) {
                        row.push(cell);
                    }
                }
                TagEnd::Table => {
                    if let Some((rows, header)) = s.table.take() {
                        s.cur = Some((Kind::Table, s.indent()));
                        s.buf = table_text(&rows, header);
                        s.flush();
                        // The rows, every one as wide as the widest.
                        let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
                        let cells = rows.into_iter().map(|mut r| {
                            r.resize(ncols, String::new());
                            r
                        });
                        if let Some(b) = s.out.iter_mut().rev().find(|b| b.kind == Kind::Table) {
                            b.cells = cells.collect();
                        }
                    }
                }
                TagEnd::Strikethrough => s.strike = s.strike.saturating_sub(1),
                TagEnd::FootnoteDefinition => {
                    s.flush();
                    if let Some((label, start)) = s.footnote_def.take() {
                        let blocks = s.out.split_off(start.min(s.out.len()));
                        s.footnote_defs.push((label, blocks));
                    }
                }
                TagEnd::Link | TagEnd::Image => s.end_link(),
                _ => {}
            },
            Event::Text(t) | Event::Code(t) => {
                if s.table.is_none() {
                    s.ensure_open();
                }
                // Tags are looked for in text, not in code or links.
                let taggable = is_text
                    && s.open_link.is_none()
                    && !matches!(s.cur, Some((Kind::Code, _)));
                if taggable {
                    s.plain.push_str(&t);
                } else {
                    s.plain.push(' ');
                }
                if s.strike > 0 {
                    s.buf.push_str(&struck(&t));
                } else {
                    s.buf.push_str(&t);
                }
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                s.ensure_open();
                s.buf.push_str(&t);
            }
            // Show line breaks as written (a diary, not a typeset document).
            Event::SoftBreak | Event::HardBreak => {
                s.buf.push('\n');
                s.plain.push('\n');
            }
            Event::Rule => {
                s.flush();
                s.out.push(Block {
                    kind: Kind::Rule,
                    text: String::new(),
                    indent: 0,
                    target: String::new(),
                    image: false,
                    pos: 0,
                    callout: s.callout.map(|(c, _)| c),
                    ..Default::default()
                });
            }
            // The item becomes a task: drop its bullet, keep where the box is.
            Event::TaskListMarker(done) => {
                if let Some((kind @ Kind::ListItem, _)) = s.cur.as_mut() {
                    *kind = Kind::Task { done };
                    s.buf.clear();
                    s.task_pos = range.start;
                } else {
                    s.buf.push_str(if done { "[x] " } else { "[ ] " });
                }
            }
            // Shown as a superscript number, with a chip under the block
            // that shows the footnote.
            Event::FootnoteReference(r) => {
                s.ensure_open();
                let n = match s.footnotes.iter().position(|l| *l == *r) {
                    Some(i) => i + 1,
                    None => {
                        s.footnotes.push(r.to_string());
                        s.footnotes.len()
                    }
                };
                s.buf.push_str(&superscript(n));
                s.plain.push(' ');
                if s.footnote_def.is_none() && !s.refs.iter().any(|(m, _)| *m == n) {
                    s.refs.push((n, r.to_string()));
                }
            }
            _ => {}
        }
    }
    s.flush();
    footnotes(&mut s);
    s.out
}

/// Footnote definitions go to the end of the note, under a line, numbered
/// in the order they're referred to; chips that refer to one get its text.
fn footnotes(s: &mut State) {
    if s.footnote_defs.is_empty() {
        return;
    }
    let number = |label: &str| s.footnotes.iter().position(|l| l == label).map_or(usize::MAX, |i| i + 1);
    let mut defs = std::mem::take(&mut s.footnote_defs);
    defs.sort_by_key(|(label, _)| number(label));
    let mut next = s.footnotes.len();
    let mut texts: Vec<(String, String)> = Vec::new();
    s.out.push(Block { kind: Kind::Rule, ..Default::default() });
    for (label, mut blocks) in defs {
        let n = match number(&label) {
            usize::MAX => {
                next += 1;
                next
            }
            n => n,
        };
        let text: Vec<&str> = blocks.iter().filter(|b| b.kind != Kind::Chips).map(|b| b.text.as_str()).collect();
        texts.push((label, text.join("\n")));
        for b in &mut blocks {
            if b.kind == Kind::Para {
                b.kind = Kind::Footnote;
            }
        }
        match blocks.first_mut() {
            Some(first) if first.kind == Kind::Footnote => first.text = format!("{} {}", superscript(n), first.text),
            _ => blocks.insert(0, Block { kind: Kind::Footnote, text: superscript(n), ..Default::default() }),
        }
        s.out.extend(blocks);
    }
    for b in &mut s.out {
        for c in &mut b.chips {
            if c.target.is_empty() {
                let text = texts.iter().find(|(l, _)| *l == c.note).map_or("", |(_, t)| t.as_str());
                c.note = format!("{} {text}", c.label);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(Kind, String, i32)> {
        parse(src).into_iter().map(|b| (b.kind, b.text, b.indent)).collect()
    }

    #[test]
    fn blocks() {
        let src = "# Title\n\nSome *em* and `code`\nnext line.\n\n- a\n- b\n  - c\n\n1. one\n2. two\n\n> quoted\n\n```rust\nfn x() {}\n```\n\n---\n- [x] done\n";
        let got = kinds(src);
        assert_eq!(
            got,
            vec![
                (Kind::Heading(1), "Title".into(), 0),
                (Kind::Para, "Some em and code\nnext line.".into(), 0),
                (Kind::ListItem, "• a".into(), 0),
                (Kind::ListItem, "• b".into(), 0),
                (Kind::ListItem, "• c".into(), 1),
                (Kind::ListItem, "1. one".into(), 0),
                (Kind::ListItem, "2. two".into(), 0),
                (Kind::Quote, "quoted".into(), 0),
                (Kind::Code, "fn x() {}".into(), 0),
                (Kind::Rule, "".into(), 0),
                (Kind::Task { done: true }, "done".into(), 0),
            ]
        );
    }

    #[test]
    fn links_follow_their_block() {
        let got: Vec<_> = parse("- 09:05 [photo.jpg](n.md.files/photo.jpg)\n\nsee ![](a.png) and [site](https://x.y)\n")
            .into_iter()
            .map(|b| (b.kind, b.text, b.target))
            .collect();
        assert_eq!(
            got,
            vec![
                (Kind::ListItem, "• 09:05 photo.jpg".into(), "".into()),
                (Kind::Link, "photo.jpg".into(), "n.md.files/photo.jpg".into()),
                (Kind::Para, "see  and site".into(), "".into()),
                (Kind::Link, "a.png".into(), "a.png".into()),
                (Kind::Link, "site".into(), "https://x.y".into()),
            ]
        );
    }

    #[test]
    fn multi_line_entry_stays_one_item() {
        let got = kinds("- 09:05 Title\n  line two\n\n  - item\n- 10:00 next\n");
        assert_eq!(
            got,
            vec![
                (Kind::ListItem, "• 09:05 Title\nline two".into(), 0),
                (Kind::ListItem, "• item".into(), 1),
                (Kind::ListItem, "• 10:00 next".into(), 0),
            ]
        );
    }

    #[test]
    fn tasks_know_where_their_box_is() {
        let src = "# T\n\n- [ ] buy bread\n- [x] call\n  - [ ] nested\n- plain\n";
        let blocks = parse(src);
        let tasks: Vec<_> = blocks
            .iter()
            .filter(|b| matches!(b.kind, Kind::Task { .. }))
            .map(|b| (b.kind, b.text.as_str(), &src[b.pos..b.pos + 3]))
            .collect();
        assert_eq!(
            tasks,
            vec![
                (Kind::Task { done: false }, "buy bread", "[ ]"),
                (Kind::Task { done: true }, "call", "[x]"),
                (Kind::Task { done: false }, "nested", "[ ]"),
            ]
        );
        assert_eq!(blocks.last().unwrap().text, "• plain");
    }

    #[test]
    fn images_are_marked() {
        let b = parse("Look: ![cat](https://x.y/cat)\n\n![](b.png)\n\n[doc](a.pdf)\n");
        // The alt text isn't repeated as text, and a lone picture leaves no
        // empty paragraph.
        assert_eq!(b[0].text, "Look:");
        assert_eq!(b.iter().filter(|b| b.kind == Kind::Para).count(), 2);
        let links: Vec<_> = b.iter().filter(|b| b.kind == Kind::Link).map(|b| (b.target.as_str(), b.image)).collect();
        assert_eq!(links, vec![("https://x.y/cat", true), ("b.png", true), ("a.pdf", false)]);
    }

    #[test]
    fn note_links() {
        let b = parse("Anar a [[Montjoia]] amb [[Aran|l'Aran]]\n");
        assert_eq!(b[0].text, "Anar a Montjoia amb l'Aran");
        let links: Vec<_> = b.iter().filter(|b| b.kind == Kind::Link).map(|b| (b.text.as_str(), b.target.as_str())).collect();
        assert_eq!(links, vec![("Montjoia", "[[Montjoia]]"), ("l'Aran", "[[Aran]]")]);
    }

    #[test]
    fn callouts() {
        let src = "Before\n\n> [!warning] Compte\n> El servidor es reinicia.\n> - desa\n\n> [!tip]-\n> Amagat\n\n> [!nota]\n\n> just a quote\n";
        let b = parse(src);
        let got: Vec<_> = b.iter().map(|b| (b.kind, b.text.as_str(), b.indent, b.callout.map(|c| (c.color, c.fold)))).collect();
        use CalloutColor::*;
        assert_eq!(
            got,
            vec![
                (Kind::Para, "Before", 0, None),
                (Kind::CalloutTitle, "⚠️ Compte", 0, Some((Orange, None))),
                (Kind::Para, "El servidor es reinicia.", 0, Some((Orange, None))),
                (Kind::ListItem, "• desa", 0, Some((Orange, None))),
                (Kind::CalloutTitle, "💡 Tip", 0, Some((Green, Some(true)))),
                (Kind::Para, "Amagat", 0, Some((Green, Some(true)))),
                (Kind::CalloutTitle, "📝 Nota", 0, Some((Blue, None))),
                (Kind::Quote, "just a quote", 0, None),
            ]
        );
        // Blocks know their callout by where it starts.
        assert_eq!(&src[b[1].pos..b[1].pos + 2], "> ");
        assert!(b[1..4].iter().all(|x| x.pos == b[1].pos));
    }

    #[test]
    fn short_callouts() {
        let src = "!warning Compte\nEl servidor es reinicia.\n- desa\n\nAfter\n\n!tip-\nAmagat\n\n!Wow, no\n\n!todo\n";
        let b = parse(src);
        let got: Vec<_> = b.iter().map(|b| (b.kind, b.text.as_str(), b.indent, b.callout.map(|c| (c.color, c.fold)))).collect();
        use CalloutColor::*;
        assert_eq!(
            got,
            vec![
                (Kind::CalloutTitle, "⚠️ Compte", 0, Some((Orange, None))),
                (Kind::Para, "El servidor es reinicia.", 0, Some((Orange, None))),
                (Kind::ListItem, "• desa", 0, Some((Orange, None))),
                (Kind::Para, "After", 0, None),
                (Kind::CalloutTitle, "💡 Tip", 0, Some((Green, Some(true)))),
                (Kind::Para, "Amagat", 0, Some((Green, Some(true)))),
                (Kind::Para, "!Wow, no", 0, None),
                (Kind::CalloutTitle, "☑️ Todo", 0, Some((Blue, None))),
            ]
        );
        assert_eq!(&src[b[0].pos..b[0].pos + 8], "!warning");
        assert_eq!(parse_short_callout_line("!DANGER+ Ull"), Some(("danger".into(), Some(false), "Ull".into(), 8)));
        assert_eq!(parse_short_callout_line("!tips"), None);
        assert_eq!(parse_short_callout_line("!tip: no"), None);
        assert_eq!(parse_short_callout_line("tip"), None);
    }

    #[test]
    fn highlights() {
        assert_eq!(highlight_ranges("a ==b c== d ==e=="), vec![2..9, 12..17]);
        assert!(highlight_ranges("== no == ===x=== a==").is_empty());
        let b = parse("Some ==marked== text\n\n```\n==code==\n```\n");
        assert_eq!(b[0].text, "Some marked text");
        assert_eq!(b[1].text, "==code==");
    }

    #[test]
    fn callout_lines() {
        assert_eq!(parse_callout_line("[!NOTE]"), Some(("note".into(), None, "Note".into())));
        assert_eq!(parse_callout_line("[!faq]+ Per què?"), Some(("faq".into(), Some(false), "Per què?".into())));
        assert_eq!(parse_callout_line("[! two words]"), None);
        assert_eq!(parse_callout_line("[link]"), None);
    }

    #[test]
    fn table() {
        let got = kinds("| Day | Plan |\n|---|---|\n| Mon | Swim |\n| Tuesday | ==Read== |\n\nafter\n");
        assert_eq!(parse("| a | b |\n|---|---|\n| 1 |\n")[0].cells, vec![vec!["a", "b"], vec!["1", ""]]);
        assert_eq!(
            got,
            vec![
                (Kind::Table, "Day     │ Plan\n────────┼─────\nMon     │ Swim\nTuesday │ Read".into(), 0),
                (Kind::Para, "after".into(), 0),
            ]
        );
    }

    #[test]
    fn strikethrough() {
        let b = parse("a ~~no go~~ b\n");
        assert_eq!(b[0].text, "a n\u{336}o\u{336} g\u{336}o\u{336} b");
    }

    #[test]
    fn tag_chips() {
        let b = parse("Avui #feina i #Casa, `#codi` [#no](x)\n\n```\n#res\n```\n");
        assert_eq!(b[0].text, "Avui #feina i #Casa, #codi #no");
        let chips: Vec<_> = b.iter().flat_map(|b| &b.chips).map(|c| (c.label.as_str(), c.target.as_str())).collect();
        assert_eq!(chips, vec![("#feina", "#feina"), ("#Casa", "#Casa")]);
        // The chips come after the block's links.
        assert_eq!(b.iter().map(|b| b.kind).collect::<Vec<_>>(), vec![Kind::Para, Kind::Link, Kind::Chips, Kind::Code]);
    }

    #[test]
    fn footnotes_go_last() {
        let src = "Un[^b] i dos[^a].\n\n[^a]: La A.\n[^b]: La B, #idea.\n\nFi\n";
        let b = parse(src);
        let got: Vec<_> = b.iter().map(|b| (b.kind, b.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (Kind::Para, "Un¹ i dos²."),
                (Kind::Chips, ""),
                (Kind::Para, "Fi"),
                (Kind::Rule, ""),
                (Kind::Footnote, "¹ La B, #idea."),
                (Kind::Chips, ""),
                (Kind::Footnote, "² La A."),
            ]
        );
        let notes: Vec<_> = b[1].chips.iter().map(|c| (c.label.as_str(), c.note.as_str())).collect();
        assert_eq!(notes, vec![("¹", "¹ La B, #idea."), ("²", "² La A.")]);
    }

    #[test]
    fn code_language() {
        let b = parse("```rust ignore\nfn x() {}\n```\n\n```\nplain\n```\n");
        assert_eq!((b[0].lang.as_str(), b[1].lang.as_str()), ("rust", ""));
    }
}
