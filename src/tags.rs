//! Tags, written `#name` in a note, as in Obsidian: letters, digits, `_`,
//! `-` and `/` (for nested tags, `#feina/reunió`), not only digits.
//! Tags are compared ignoring case.

use crate::notes;
use std::path::Path;

/// A `#tag` in some text: the byte range of the whole `#tag`, and the tag
/// without its `#`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub start: usize,
    pub end: usize,
    pub name: String,
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// Can a tag start after `c`? At the start of the text, after a space or
/// some punctuation; not inside a word, a URL (`/#x`) or a link (`(#x)`).
fn can_precede(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '*' | '_' | '['))
}

/// The tags in a piece of text, in order. Code isn't skipped: see `in_note`.
pub fn find(text: &str) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut prev = None;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if c == '#' && can_precede(prev) {
            let rest = &text[i + 1..];
            let len: usize = rest.chars().take_while(|&c| is_tag_char(c)).map(char::len_utf8).sum();
            let name = rest[..len].trim_end_matches(['/', '-']);
            if !name.is_empty() && !name.chars().all(|c| c.is_ascii_digit()) && !name.starts_with('/') {
                out.push(Tag { start: i, end: i + 1 + name.len(), name: name.to_string() });
            }
            // Skip the rest of the word.
            while iter.peek().is_some_and(|&(j, _)| j < i + 1 + len) {
                iter.next();
            }
            prev = text[..i + 1 + len].chars().next_back();
            continue;
        }
        prev = Some(c);
    }
    out
}

/// The tags in a whole note: `find`, leaving out fenced code blocks and
/// `inline code`.
pub fn in_note(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
            continue;
        }
        // Inline code, between pairs of backticks, becomes spaces.
        let mut plain = String::with_capacity(line.len());
        for (n, part) in line.split('`').enumerate() {
            if n % 2 == 0 {
                plain.push_str(part);
            } else {
                plain.push_str(&" ".repeat(part.len() + 2));
            }
        }
        out.extend(find(&plain).into_iter().map(|t| t.name));
    }
    out
}

/// Does `tag` match the one searched for, `query` (without `#`)? The same,
/// ignoring case, or nested in it (`#feina/reunió` matches `#feina`).
pub fn matches(tag: &str, query: &str) -> bool {
    let (t, q) = (tag.to_lowercase(), query.to_lowercase());
    t == q || t.strip_prefix(&q).is_some_and(|r| r.starts_with('/'))
}

/// Every tag used in the notes, with how many notes use it, most used
/// first. Spelled as first found; `CONFIG.md` and conflict copies are left
/// out.
pub fn all(dir: &Path) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for n in notes::list(dir) {
        let rel = n.rel_path;
        if crate::calendar::is_config(&rel) || rel.contains(".conflict-") {
            continue;
        }
        let Ok(text) = notes::read(dir, &rel) else { continue };
        if !text.contains('#') {
            continue;
        }
        let mut seen: Vec<String> = Vec::new();
        for t in in_note(&text) {
            let lower = t.to_lowercase();
            if seen.contains(&lower) {
                continue;
            }
            seen.push(lower.clone());
            match counts.iter_mut().find(|(c, _)| c.to_lowercase() == lower) {
                Some((_, n)) => *n += 1,
                None => counts.push((t, 1)),
            }
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    counts
}

/// While typing a tag: if the cursor (a byte offset in `text`) ends a
/// `#…` that could be a tag, where its name starts and what's typed of it.
pub fn pending_query(text: &str, cursor: usize) -> Option<(usize, String)> {
    let before = text.get(..cursor)?;
    let hash = before.rfind('#')?;
    let typed = &before[hash + 1..];
    if !typed.chars().all(is_tag_char) || !can_precede(before[..hash].chars().next_back()) {
        return None;
    }
    // Not in code. (A heading's `# ` has a space: it isn't offered tags.)
    let line_start = before[..hash].rfind('\n').map_or(0, |i| i + 1);
    if before[line_start..hash].matches('`').count() % 2 == 1 || in_fence(&before[..line_start]) {
        return None;
    }
    Some((hash + 1, typed.to_string()))
}

/// Is the end of `text` inside a fenced code block?
fn in_fence(text: &str) -> bool {
    text.lines().filter(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~")).count() % 2 == 1
}

/// Tags to offer for one being typed: those containing `query` (ignoring
/// case), the ones starting with it first, then the most used.
pub fn suggestions(all: &[(String, usize)], query: &str, limit: usize) -> Vec<String> {
    let q = query.to_lowercase();
    let mut found: Vec<(bool, usize, &str)> = all
        .iter()
        .enumerate()
        .filter_map(|(i, (t, _))| {
            let l = t.to_lowercase();
            (l.contains(&q) && l != q).then(|| (!l.starts_with(&q), i, t.as_str()))
        })
        .collect();
    found.sort();
    found.into_iter().take(limit).map(|(_, _, t)| format!("#{t}")).collect()
}

/// Finish the tag being typed (name from `start` to `cursor`) with `tag`
/// (written with its `#`), and a space unless one follows. Returns the text
/// and where the cursor goes.
pub fn complete(text: &str, start: usize, cursor: usize, tag: &str) -> (String, usize) {
    let name = tag.strip_prefix('#').unwrap_or(tag);
    // The rest of the word being typed is replaced too.
    let end = cursor + text[cursor..].chars().take_while(|&c| is_tag_char(c)).map(char::len_utf8).sum::<usize>();
    let spaced = text[end..].starts_with(char::is_whitespace);
    let mut out = String::with_capacity(text.len() + name.len() + 1);
    out.push_str(&text[..start]);
    out.push_str(name);
    if !spaced {
        out.push(' ');
    }
    let after = start + name.len() + 1;
    out.push_str(&text[end..]);
    (out, after)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(t: &str) -> Vec<String> {
        find(t).into_iter().map(|t| t.name).collect()
    }

    #[test]
    fn finds_tags() {
        assert_eq!(names("#idea per a la #feina/reunió, i #Casa."), vec!["idea", "feina/reunió", "Casa"]);
        // Not inside words, URLs or links, nor only digits, nor headings.
        assert!(names("a#b x.com/#c [y](#d) #123 # Títol ## t").is_empty());
        assert_eq!(names("#2026-plans #a-"), vec!["2026-plans", "a"]);
        let t = &find("vull #mar!")[0];
        assert_eq!((t.start, t.end), (5, 9));
    }

    #[test]
    fn skips_code_in_notes() {
        let t = "# Title\n#a `#b` #c\n```\n#d\n```\n- #e";
        assert_eq!(in_note(t), vec!["a", "c", "e"]);
    }

    #[test]
    fn matching() {
        assert!(matches("Feina", "feina"));
        assert!(matches("feina/reunió", "Feina"));
        assert!(!matches("feinada", "feina"));
    }

    #[test]
    fn completion() {
        assert_eq!(pending_query("vull #fe", 8), Some((6, "fe".into())));
        assert_eq!(pending_query("#", 1), Some((1, "".into())));
        assert_eq!(pending_query("a#fe", 4), None);
        assert_eq!(pending_query("a #fe x", 7), None);
        assert_eq!(pending_query("`#fe", 4), None);
        assert_eq!(pending_query("```\n#fe", 7), None);
        let all = vec![("feina".to_string(), 5), ("casa".into(), 3), ("cafè".into(), 1), ("refeina".into(), 1)];
        assert_eq!(suggestions(&all, "fe", 5), vec!["#feina", "#refeina"]);
        assert_eq!(suggestions(&all, "", 2), vec!["#feina", "#casa"]);
        assert!(suggestions(&all, "casa", 5).is_empty());
        assert_eq!(complete("vull #fe", 6, 8, "#feina"), ("vull #feina ".into(), 12));
        assert_eq!(complete("#fe més", 1, 2, "#feina"), ("#feina més".into(), 7));
    }

    #[test]
    fn all_tags_on_disk() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        notes::write(p, "a.md", "#feina i #Casa\n#feina").unwrap();
        notes::write(p, "b.md", "#Casa").unwrap();
        notes::write(p, "c.md", "#feina").unwrap();
        notes::write(p, "CONFIG.md", "#x").unwrap();
        assert_eq!(all(p), vec![("Casa".to_string(), 2), ("feina".to_string(), 2)]);
    }
}
