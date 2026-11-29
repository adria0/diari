//! Colours for code blocks in the preview, with syntect's grammars (the
//! Sublime Text ones). The UI picks the colours, for the light and dark
//! themes, from what each piece of code is.

use std::sync::OnceLock;
use syntect::easy::ScopeRangeIterator;
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

/// What a piece of code is. Integer encoding shared with `ui/app.slint`
/// (CodeColors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Plain = 0,
    Comment = 1,
    String = 2,
    Keyword = 3,
    Number = 4,
    Function = 5,
    Type = 6,
}

/// Longer code blocks aren't coloured: a note shouldn't wait for them.
const MAX_LINES: usize = 400;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// Load the grammars in the background, so the first code block shown
/// doesn't wait for them.
pub fn warm_up() {
    std::thread::spawn(syntaxes);
}

/// The grammar for a code block's language (` ```rust `, ` ```py `…).
fn syntax(lang: &str) -> Option<&'static SyntaxReference> {
    let lang = lang.trim().to_lowercase();
    let token = match lang.as_str() {
        "" => return None,
        "shell" | "console" | "zsh" | "sh" => "bash",
        "ts" | "typescript" | "jsx" | "tsx" | "javascript" => "js",
        "yml" => "yaml",
        "golang" => "go",
        "c++" => "cpp",
        "py3" => "python",
        "objc" => "objective-c",
        other => other,
    };
    syntaxes().find_syntax_by_token(token)
}

/// What the innermost scope that means something says the code is.
fn class(stack: &ScopeStack) -> Class {
    for scope in stack.as_slice().iter().rev() {
        let s = scope.build_string();
        let is = |p: &str| s == p || s.starts_with(&format!("{p}."));
        if is("punctuation") || is("meta") || is("source") || is("text") {
            continue;
        }
        return if is("comment") {
            Class::Comment
        } else if is("string") || is("constant.character") {
            Class::String
        } else if is("constant.numeric") || is("constant.language") {
            Class::Number
        } else if is("keyword.operator") {
            Class::Plain
        } else if is("keyword") || is("storage") {
            Class::Keyword
        } else if is("entity.name.function") || is("support.function") || is("variable.function") {
            Class::Function
        } else if is("entity.name") || is("support.type") || is("support.class") || is("entity.other.inherited-class")
        {
            Class::Type
        } else {
            continue;
        };
    }
    Class::Plain
}

/// `code` as lines of (text, class) pieces, or `None` if the language isn't
/// known (or the code is too long).
pub fn highlight(code: &str, lang: &str) -> Option<Vec<Vec<(String, Class)>>> {
    let syntax = syntax(lang)?;
    if code.lines().count() > MAX_LINES {
        return None;
    }
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut out = Vec::new();
    for line in LinesWithEndings::from(code) {
        let ops = state.parse_line(line, syntaxes()).ok()?;
        let mut pieces: Vec<(String, Class)> = Vec::new();
        for (range, op) in ScopeRangeIterator::new(&ops, line) {
            stack.apply(op).ok()?;
            let text = line[range].trim_end_matches(['\n', '\r']);
            if text.is_empty() {
                continue;
            }
            let c = class(&stack);
            match pieces.last_mut() {
                Some((t, last)) if *last == c => t.push_str(text),
                _ => pieces.push((text.to_string(), c)),
            }
        }
        out.push(pieces);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_rust() {
        let lines = highlight("// hi\nfn main() { let x = \"s\"; 42 }\n", "rust").unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], vec![("// hi".to_string(), Class::Comment)]);
        let find = |t: &str| lines[1].iter().find(|(p, _)| p.contains(t)).map(|(_, c)| *c);
        assert_eq!(find("fn"), Some(Class::Keyword));
        assert_eq!(find("main"), Some(Class::Function));
        assert_eq!(find("\"s\""), Some(Class::String));
        assert_eq!(find("42"), Some(Class::Number));
        // Nothing is lost.
        let joined: String = lines[1].iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(joined, "fn main() { let x = \"s\"; 42 }");
    }

    #[test]
    fn languages() {
        for l in ["python", "py", "sh", "shell", "js", "yaml", "json", "go", "c", "html", "sql"] {
            assert!(syntax(l).is_some(), "{l}");
        }
        assert!(highlight("x", "").is_none());
        assert!(highlight("x", "klingon").is_none());
        // Empty lines are kept, as empty lines.
        assert_eq!(highlight("a = 1\n\nb = 2", "python").unwrap()[1], vec![]);
    }
}
