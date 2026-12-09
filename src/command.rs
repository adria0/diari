//! The command box at the top of the note list: text searches as you type,
//! and a few commands run with Enter or the ">" button.

/// What the command box asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Nothing typed: show every note.
    Empty,
    /// Search note names and text (a `#tag` finds the notes with it).
    Search(String),
    /// `:n Name`: a new note in the active workspace.
    New(String),
    /// `:n +1`: the daily note that many days from today.
    NewDay(i64),
    /// `?`: list the commands.
    Help,
    /// A command that isn't one, with what to tell the user.
    Error(String),
}

/// What `?` shows.
pub const HELP: &str = "\
:n Name — a new note in this workspace
:n +1 — tomorrow's daily note, with tomorrow's calendar events
text or #tag — search note names and text (as you type)
? — this list";

pub fn parse(input: &str) -> Command {
    let t = input.trim();
    if t.is_empty() {
        return Command::Empty;
    }
    if t == "?" {
        return Command::Help;
    }
    let Some(cmd) = t.strip_prefix(':') else {
        return Command::Search(t.to_string());
    };
    let (name, arg) = cmd.split_once(char::is_whitespace).map_or((cmd, ""), |(n, a)| (n, a.trim()));
    match name {
        "n" if arg.is_empty() => Command::Error("Give the new note a name: :n Name".into()),
        "n" => match arg.strip_prefix('+').map(str::parse::<i64>) {
            Some(Ok(days)) if days >= 1 => Command::NewDay(days),
            Some(_) => Command::Error(format!("\"{arg}\" isn't a number of days ahead, like :n +1")),
            None => Command::New(arg.to_string()),
        },
        _ => Command::Error(format!("There's no :{name} command. ? lists them.")),
    }
}

/// Whether typing `input` searches as you type (it isn't a command).
pub fn searches(input: &str) -> bool {
    matches!(parse(input), Command::Search(_) | Command::Empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert_eq!(parse("  "), Command::Empty);
        assert_eq!(parse("?"), Command::Help);
        assert_eq!(parse(":n Shopping list"), Command::New("Shopping list".into()));
        assert_eq!(parse(":n feina/Projecte"), Command::New("feina/Projecte".into()));
        assert_eq!(parse(":n +1"), Command::NewDay(1));
        assert_eq!(parse(":n  +3 "), Command::NewDay(3));
        assert!(matches!(parse(":n"), Command::Error(_)));
        assert!(matches!(parse(":n +0"), Command::Error(_)));
        assert!(matches!(parse(":n +x"), Command::Error(_)));
        assert!(matches!(parse(":x foo"), Command::Error(_)));
        assert_eq!(parse("#idea"), Command::Search("#idea".into()));
        assert_eq!(parse("pa amb tomàquet"), Command::Search("pa amb tomàquet".into()));
        assert!(searches("#idea") && searches(""));
        assert!(!searches(":n Foo") && !searches("?") && !searches(":"));
    }
}
