# Ideas: integrating diari with Claude and Hermes

Brainstorm, not a plan. Nothing here is built yet.

## Claude

### 1. A pen pal on the git remote
Claude never runs in the app. It's another device that pushes to the notes repo, as author `claude`.

- You write to it in the journal: `- 22:10 @claude …` (typed or a voice note).
- A nightly cloud task, or a GitHub Action on push, clones the repo. It reads the new lines and replies in its own file, `claude/carta 2026_12_03.md`, starting with `Re: [[2026_12_03]]`.
- The reply shows under *Linked from* in the daily note's preview, so the first version needs no new UI.
- Claude only writes under `claude/`, so it never causes conflict copies. Its file names must differ from the daily notes, because `[[2026_12_03]]` matches by file name in any folder.
- A `# claude` yaml section in `CONFIG.md` says what it may read (`read: [diari, feina]`), its language and how often it writes.
- Extras:
  - Its letters can end with questions you answer by voice the next morning.
  - Opt-in: it could notice lines you deleted, using the git history.
  - App touches: a `[!claude]` callout colour, and "✉ 1 letter" on the sync chip.
- Cost: notes go to Anthropic (and GitHub, if it runs as an Action). The API key lives in the cloud job, never on the phone.

### 2. ` ```claude ` blocks: notes that think
A fenced block with language `claude` is a question, and the preview shows the answer under it.

- Only the `#tags` and `[[links]]` inside the block are sent.
- The answer is saved in `note.md.files/claude-<hash>.md`, so it syncs to the phone. The hash covers the question plus the text of the notes it pulled in.
- When one of those notes changes, the answer fades with ↻ and you can re-run it.
- Variant: ` ```claude daily ` re-runs once a day.
- Code: Messages API calls with `ureq`. The key goes in `config.toml`, which stays on each device, never in `CONFIG.md`, which is synced.

### 3. diari as Claude's memory and diary
- **`diari mcp`:** the same binary runs as an MCP server, with these tools:
  - `search_notes`
  - `read_note`
  - `notes_with_tag`
  - `backlinks`
  - `note_history` / `note_at` (`file_history` / `file_at`)
- **A diary of your Claude sessions:** a Claude Code `SessionEnd` hook adds a line per session to `claude/sessions 2026_12_03.md`, linked to the day.
- Smallest of the three (about 300 lines). No UI and no API key in the app.

## Hermes (Nous Research): open weights and Hermes Agent

### 1. An agent whose memory lives in your notes
Hermes Agent's memory (`MEMORY.md`, `USER.md`) and its skills live in a `hermes/` workspace.

- You can read and edit what it believes about you from your phone.
- The git history shows how its picture of you changed.
- Its gateway (Signal, Telegram…) becomes a way to write in the journal, including the evening questions.

### 2. The night shift: Hermes runs on the Mac, and nothing leaves your devices
A local Hermes 4 14B (Q4, about 10 GB RAM) runs through llama.cpp, the same ggml family as whisper.cpp.

- When the Mac is idle, it answers ` ```hermes ` blocks, writes letters, suggests tags and links, and drafts merges of `.conflict-` files.
- It commits as author `hermes`, and git sync takes the results to the phone.

### 3. Hermes on the Mac decides what Claude gets to see
Before anything goes to Claude, the local Hermes:

- swaps names for fake ones (Marta → "P1");
- drops private workspaces;
- summarises instead of sending raw text.

It puts the real names back in the answer. The rules go in a `# privacy` section of `CONFIG.md`, and every outgoing request is saved in `.files/`.

## Changing Hermes so it treats diari as one of its own parts

Hermes's rules: plugins never edit core files, and new plugins of these kinds ship as separate repos. So these are plugins in a separate repo (`hermes-diari`), not a fork.

### A. Hermes thinks your journal is a messaging app
A platform adapter, modelled on `plugins/platforms/ntfy` (about 380 lines).

- A line with `@hermes` in a note is an incoming message, and each note is its own chat.
- Replies go to `hermes/re <note>.md` and show under *Linked from*.
- Cron's home channel is today's note, so scheduled jobs land in the journal.
- Signal and Telegram still work alongside it. Replies take as long as a sync.

### B. Hermes thinks a diari workspace is its memory
A `MemoryProvider` plugin (interface in `agent/memory_provider.py`).

- `system_prompt_block()` loads `hermes/USER.md` and notes tagged `#hermes/memory`.
- `on_memory_write()` commits a note.
- `prefetch()` uses diari's search.
- `on_session_end()` writes a summary note linked to the day.
- `#hermes/forget` means drop that line.
- Edits apply from its next session, because Hermes won't reload memory mid-conversation (prompt caching).

### C. Hermes thinks a note is its settings
A `ConfigBackend` plus a cron provider.

- Settings come from a `# hermes` section in `CONFIG.md`, and its personality from the note `hermes/SOUL.md`.
- Scheduled jobs are a `## Rutines` task list. Ticking or unticking a box turns a job on or off.
- Settings that control which commands it may run without asking stay on the machine.

### D. Hermes thinks your past self is a model
A model provider (`plugins/model-providers/`), for example `diari@2025-12`.

- It wraps a local Hermes that only sees the notes as they were on that date, read from git with `file_at`.
- Hermes can hand questions to "you, a year ago", or to a panel of past selves through the router.

### E. Hermes thinks your to-do list is its task board
Using the kanban plugin.

- `- [ ] … #hermes` lines become cards.
- Hermes writes the result to `hermes/<task>.md`, then ticks the line and adds a link to the result.
- It probably needs a sync bridge, because the board is stored in its own database.

### F. Hermes thinks your calendar is its scheduler
A cron provider (`plugins/cron_providers/`, see `chronos`).

- An event `Hermes: prepare the meeting with Marta` in the iCal feeds in `CONFIG.md` becomes a job. It runs 10 minutes before the event.
- The result goes under that event in the day's note.
- It can reuse the rules in `calendar.rs`.

### G. Hermes thinks your how-to notes are its skills
- Notes tagged `#procediment` become skills.
- When Hermes improves a skill, that's a commit to your note, and diari's history screen shows the diff.
- Skills it retires get tagged `#procediment/arxiu`.

### H. Hermes thinks your past days are its own earlier conversation with you
A context engine's `select_context()` (`agent/context_engine.py`).

- It inserts the daily notes that matter for your question as if they were earlier turns of the chat.
- Cost: it breaks the prompt cache for that request, so it's cheaper with a local model.

## Picks
- Claude: build 3 (`diari mcp`) first, then 1 on top of it.
- Hermes: A (your journal as a messaging app) is the smallest to start with. D (your past self as a model) is the strangest. F (your calendar as its scheduler) is the most useful day to day.

## Sources
- [Hermes Agent docs](https://hermes-agent.nousresearch.com/docs)
- [Hermes Agent source](https://github.com/NousResearch/hermes-agent)
- [Hermes 4 14B](https://huggingface.co/NousResearch/Hermes-4-14B)
- [Hermes 4 14B GGUF](https://huggingface.co/gabriellarson/Hermes-4-14B-GGUF)
- [Hermes 3 collection](https://huggingface.co/collections/NousResearch/hermes-3)
