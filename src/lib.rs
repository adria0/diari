pub mod attachments;
pub mod calendar;
pub mod command;
pub mod config;
pub mod highlight;
pub mod images;
pub mod links;
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "macos")]
mod macos;
pub mod markdown;
pub mod moon;
pub mod notes;
pub mod richedit;
pub mod sync;
pub mod tags;
pub mod voice;
pub mod workspaces;

slint::include_modules!();

use config::Config;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sync::auth::{KnownHosts, Keys};
use sync::{Report, Shared, SyncEngine};

const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);
/// Sync (and commit) this long after the last save, so a writing session
/// makes one commit per pause of a minute instead of one per short pause.
const SYNC_AFTER_SAVE_DELAY: Duration = Duration::from_secs(60);
const HISTORY_LIMIT: usize = 200;

/// Where a voice note is in its life.
enum Voice {
    Idle,
    /// The speech model isn't there yet: asking to download it.
    AskDownload { into: Option<String> },
    Recording { rec: voice::Recorder, into: Option<String>, at: chrono::NaiveTime },
    /// Downloading the model or transcribing.
    Working,
}

/// A picture for the preview, by where it comes from.
enum Picture {
    Loading,
    Ready(slint::Image),
    Failed,
}

/// Per-note editor state that isn't mirrored in the UI.
#[derive(Default)]
struct EditorState {
    path: Option<String>,
    /// Content last written to / read from disk.
    saved: String,
}

struct App {
    ui: slint::Weak<AppWindow>,
    shared: Arc<Shared>,
    engine: SyncEngine,
    editor: RefCell<EditorState>,
    /// Versions shown in the history view of the open note.
    history: RefCell<Vec<sync::git::Version>>,
    /// Today's note didn't exist at launch: open (and create) it once the
    /// first sync is done, so a copy written on another device comes first.
    open_today_after_sync: Cell<bool>,
    /// Bumped on each "Check config" and when it closes, so a late report
    /// from an earlier check isn't shown.
    check_gen: Cell<u64>,
    voice: RefCell<Voice>,
    voice_timer: Timer,
    /// A picture being taken with the camera app: its gallery URI and the
    /// note it goes to (today's when `None`). Imported when diari resumes.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pending_photo: RefCell<Option<(String, Option<String>)>>,
    /// Decoded preview pictures. Local files are keyed with their mtime.
    /// A `[[…` link (or a `#tag`) being typed: where its name starts and
    /// the cursor.
    link_query: Cell<Option<(usize, usize)>>,
    /// What's being typed is a tag, not a link.
    tag_query: Cell<bool>,
    /// The tags used in the notes, for suggestions; `None` after a change.
    all_tags: RefCell<Option<Vec<(String, usize)>>>,
    /// "Later" was tapped on the offer to move the notes into diari/.
    migration_later: Cell<bool>,
    /// Bumped to move the editor's cursor (see `cursor-request`).
    cursor_request: Cell<i32>,
    /// Callouts folded or unfolded by a tap in the preview (away from how
    /// they're written), by where they start, and the note they're in.
    callouts_toggled: RefCell<(String, std::collections::HashSet<usize>)>,
    pictures: RefCell<std::collections::HashMap<(images::Source, Option<std::time::SystemTime>), Picture>>,
    /// What was shared to the app at launch, added once the first sync is done.
    pending_share: RefCell<Option<(String, Vec<SharedFile>)>>,
    save_timer: Timer,
    sync_timer: Timer,
    message_timer: Timer,
}

/// Path of today's daily note (in the journal workspace).
fn today_name(notes_dir: &std::path::Path) -> String {
    day_name(notes_dir, chrono::Local::now().date_naive())
}

/// Path of `day`'s daily note (in the journal workspace).
fn day_name(notes_dir: &std::path::Path, day: chrono::NaiveDate) -> String {
    workspaces::in_journal(notes_dir, &format!("{}.md", day.format("%Y_%m_%d")))
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&Rc<App>)) {
    if let Some(app) = APP.with(|a| a.borrow().clone()) {
        f(&app);
    }
}

/// Why the app was started, when it wasn't from the launcher (Android).
#[derive(Debug, Clone, PartialEq)]
pub enum Launch {
    /// Text and/or files sent from another app's share sheet: add them to
    /// today's note.
    Share { text: String, files: Vec<SharedFile> },
    /// The "Quick add" shortcut: show the quick-add bar.
    QuickAdd,
}

/// A file shared to the app, already copied to a staging path.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedFile {
    pub path: PathBuf,
    /// Its name as the sending app gave it.
    pub name: String,
}

/// Set before `run`.
static LAUNCH: Mutex<Option<Launch>> = Mutex::new(None);

pub fn set_launch(launch: Launch) {
    *LAUNCH.lock().unwrap() = Some(launch);
}

/// A table's cells by column (MdBlock.columns), so the preview lays out
/// each column as one piece and they line up.
fn table_columns(rows: &[Vec<String>]) -> ModelRc<ModelRc<SharedString>> {
    let ncols = rows.first().map_or(0, Vec::len);
    let cols: Vec<ModelRc<SharedString>> = (0..ncols)
        .map(|i| {
            let col: Vec<SharedString> = rows.iter().map(|r| r[i].as_str().into()).collect();
            ModelRc::new(VecModel::from(col))
        })
        .collect();
    ModelRc::new(VecModel::from(cols))
}

/// A block's chips (MdBlock.chips).
fn chips(chips: &[markdown::Chip]) -> ModelRc<MdChip> {
    let v: Vec<MdChip> = chips
        .iter()
        .map(|c| MdChip { label: c.label.as_str().into(), target: c.target.as_str().into(), note: c.note.as_str().into() })
        .collect();
    ModelRc::new(VecModel::from(v))
}

/// A code block's lines, coloured (MdBlock.code), if its language is known.
fn code_lines(b: &markdown::Block) -> ModelRc<ModelRc<CodeSpan>> {
    let Some(lines) = (b.kind == markdown::Kind::Code).then(|| highlight::highlight(&b.text, &b.lang)).flatten() else {
        return ModelRc::default();
    };
    let lines: Vec<ModelRc<CodeSpan>> = lines
        .into_iter()
        .map(|l| {
            let spans: Vec<CodeSpan> =
                l.into_iter().map(|(text, c)| CodeSpan { text: text.into(), class: c as i32 }).collect();
            ModelRc::new(VecModel::from(spans))
        })
        .collect();
    ModelRc::new(VecModel::from(lines))
}

/// MdBlock.kind of an image shown in the preview (see ui/app.slint).
const PREVIEW_IMAGE: i32 = 11;

/// How long the "Added to …" confirmation shows before a share returns to
/// the app it came from.
const SHARE_DONE_DELAY: Duration = Duration::from_millis(1500);

/// Open a web page (or mail link, …) in the system's app for it.
fn platform_open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "android")]
    return android::open_url(url);
    #[cfg(not(target_os = "android"))]
    return desktop_open(url.as_ref());
}

/// Open a note's attached file in the system's app for it. `note` is the
/// note it belongs to (Android names the exported copy after it).
fn platform_open_file(path: &std::path::Path, note: &str) -> Result<(), String> {
    #[cfg(target_os = "android")]
    return android::open_file(path, note);
    #[cfg(not(target_os = "android"))]
    {
        let _ = note;
        desktop_open(path.as_os_str())
    }
}

/// Offer `text` to other apps (the system's share sheet), titled `title`.
fn platform_send(title: &str, text: &str) -> Result<(), String> {
    #[cfg(target_os = "android")]
    return android::send_text(title, text);
    #[cfg(target_os = "macos")]
    {
        let _ = title;
        macos::share_text(text)
    }
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    return platform_open_url(&format!("mailto:?subject={}&body={}", url_encode(title), url_encode(text)));
}

/// Percent-encodes everything but unreserved characters (for mailto: links).
#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(not(target_os = "android"))]
fn desktop_open(what: &std::ffi::OsStr) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(what).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Desktop: files dragged from Finder (or any app) onto the window are
/// attached to the open note. Slint's DropArea doesn't receive drops from
/// other apps on this backend yet, so this listens to winit directly. winit
/// sends one event per file; files dropped together are handled as a batch.
#[cfg(not(target_os = "android"))]
fn watch_file_drops(ui: &AppWindow) {
    use slint::winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor};
    let batch: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    ui.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::HoveredFile(_) => with_app(|a| a.drag_hover()),
            WindowEvent::HoveredFileCancelled => with_app(|a| a.drag_cancelled()),
            WindowEvent::DroppedFile(path) => {
                let first = batch.borrow().is_empty();
                batch.borrow_mut().push(path.clone());
                if first {
                    let batch = batch.clone();
                    Timer::single_shot(Duration::ZERO, move || {
                        let paths = std::mem::take(&mut *batch.borrow_mut());
                        with_app(|a| a.drop_files(paths));
                    });
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

/// The platform's fixed-width font, used when Settings leaves it empty.
/// (Slint doesn't resolve the generic name "monospace" on every platform.)
fn default_mono_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "android") {
        "Droid Sans Mono"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

/// Settings value of `theme` <-> the UI's index (0 auto, 1 light, 2 dark).
fn theme_index(theme: &str) -> i32 {
    match theme {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    }
}

/// Apply display settings from the config: editor font, theme, advanced mode.
fn apply_font(ui: &AppWindow, cfg: &Config) {
    ui.set_theme(theme_index(&cfg.theme));
    ui.set_advanced(cfg.advanced);
    let family = if cfg.editor_font.is_empty() { default_mono_font() } else { cfg.editor_font.as_str() };
    let font = ui.global::<EditorFont>();
    font.set_family(family.into());
    font.set_size(cfg.editor_font_size as f32);
}

/// Close the app's window on Android (back to the app a share came from).
/// Nothing to do on desktop, where shares don't happen.
fn finish_activity() {
    #[cfg(target_os = "android")]
    android::finish_current();
}

/// Ask for a sync from anywhere on the UI thread (e.g. Android resume).
pub fn request_sync() {
    with_app(|a| a.engine.request());
}

/// Android resume: sync, and bring in a picture taken with the camera.
pub fn on_resume() {
    with_app(|a| {
        a.engine.request();
        #[cfg(target_os = "android")]
        a.import_photo();
    });
}

/// Flush pending edits to disk (e.g. Android pause).
pub fn flush() {
    with_app(|a| a.save_now());
}

impl App {
    fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("window alive")
    }

    fn show_message(self: &Rc<Self>, msg: impl Into<SharedString>, secs: u64) {
        self.ui().set_message(msg.into());
        let weak = self.ui.clone();
        self.message_timer.start(TimerMode::SingleShot, Duration::from_secs(secs), move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_message(SharedString::new());
            }
        });
    }

    /// The workspace shown: a folder, or `""` for all of them (and before
    /// there are workspaces).
    fn active_workspace(&self) -> String {
        let dir = &self.shared.notes_dir;
        if !workspaces::enabled(dir) {
            return String::new();
        }
        let ws = self.shared.config.lock().unwrap().workspace.clone();
        if ws.is_empty() || workspaces::list(dir).iter().any(|w| w.folder == ws) {
            ws
        } else {
            workspaces::JOURNAL.into()
        }
    }

    /// The workspace menu, the header's name and colour, and the offer to
    /// move the notes into diari/.
    fn refresh_workspaces(&self) {
        const COLORS: [u32; 6] = [0x3b82f6, 0x22a55b, 0xe8912d, 0xa855f7, 0xe11d48, 0x0ea5e9];
        let ui = self.ui();
        let dir = &self.shared.notes_dir;
        let active = self.active_workspace();
        let items: Vec<WorkspaceItem> = workspaces::list(dir)
            .into_iter()
            .enumerate()
            .map(|(i, w)| WorkspaceItem {
                color: w
                    .color
                    .as_deref()
                    .and_then(|c| u32::from_str_radix(c.trim().trim_start_matches('#'), 16).ok())
                    .map_or(slint::Color::from_argb_encoded(0xff00_0000 | COLORS[i % COLORS.len()]), |c| {
                        slint::Color::from_argb_encoded(0xff00_0000 | c)
                    }),
                folder: w.folder.into(),
                name: w.name.into(),
            })
            .collect();
        let current = items.iter().find(|w| w.folder.as_str() == active);
        ui.set_active_name(current.map_or("All".into(), |w| w.name.clone()));
        ui.set_active_color(current.map_or(slint::Color::from_argb_encoded(0), |w| w.color));
        ui.set_active_workspace(active.clone().into());
        ui.set_has_workspaces(!items.is_empty());
        ui.set_workspaces(ModelRc::new(VecModel::from(items)));
        ui.set_needs_migration(!self.migration_later.get() && workspaces::needs_migration(dir));
    }

    fn select_workspace(&self, folder: &str) {
        let mut cfg = self.shared.config.lock().unwrap();
        cfg.workspace = folder.to_string();
        if let Err(e) = cfg.save(&self.shared.data_dir) {
            log::warn!("could not save the workspace: {e}");
        }
        drop(cfg);
        self.refresh_list();
    }

    fn new_workspace(self: &Rc<Self>, name: &str) {
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            workspaces::create(&self.shared.notes_dir, name)
        };
        match res {
            Ok(folder) => {
                self.select_workspace(&folder);
                self.engine.request();
            }
            Err(e) => self.show_message(format!("Could not create the workspace: {e}"), 6),
        }
    }

    /// Move the notes at the top into diari/ (once, when asked).
    fn migrate(self: &Rc<Self>) {
        self.save_now();
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            workspaces::migrate_root(&self.shared.notes_dir)
        };
        match res {
            Ok(n) => {
                self.moved_into_journal();
                self.select_workspace(workspaces::JOURNAL);
                self.engine.request();
                self.show_message(format!("Moved {n} notes and folders into diari/"), 6);
            }
            Err(e) => self.show_message(format!("Could not move the notes: {e}"), 10),
        }
    }

    /// Notes from the top went into diari/: follow the open one.
    fn moved_into_journal(&self) {
        let open = self.editor.borrow().path.clone();
        if let Some(p) = open.filter(|p| !p.contains('/')) {
            let new = format!("{}/{p}", workspaces::JOURNAL);
            if let Ok(t) = notes::read(&self.shared.notes_dir, &new) {
                *self.editor.borrow_mut() = EditorState { path: Some(new.clone()), saved: t.clone() };
                self.set_text(&t);
                self.ui().set_current_path(new.into());
                self.ui().set_dirty(false);
            }
        }
    }

    /// Notes that turned up at the top again (from a device with an older
    /// diari) go into diari/.
    fn adopt_strays(self: &Rc<Self>) {
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            workspaces::adopt_strays(&self.shared.notes_dir)
        };
        match res {
            Ok(moved) if !moved.is_empty() => {
                self.moved_into_journal();
                self.show_message(format!("Moved into diari/: {}", moved.join(", ")), 8);
                self.engine.request();
            }
            Ok(_) => {}
            Err(e) => self.show_message(format!("Could not move notes into diari/: {e}"), 8),
        }
    }

    fn refresh_list(&self) {
        self.refresh_workspaces();
        let ui = self.ui();
        let advanced = ui.get_advanced();
        let ws = self.active_workspace();
        let prefix = format!("{ws}/");
        let today = chrono::Local::now().date_naive();
        let items: Vec<NoteItem> = notes::search(&self.shared.notes_dir, &ui.get_filter())
            .into_iter()
            .filter(|hit| advanced || !calendar::is_config(&hit.note.rel_path))
            .filter(|hit| ws.is_empty() || hit.note.rel_path.starts_with(&prefix))
            .map(|hit| {
                let n = hit.note;
                let modified: chrono::DateTime<chrono::Local> = n.modified.into();
                let shown = if ws.is_empty() { n.rel_path.as_str() } else { &n.rel_path[prefix.len()..] };
                let modified_str = || modified.format("%Y-%m-%d %H:%M").to_string();
                // A diary entry (`yyyy_mm_dd`) shows its day, and only its
                // tags under it (nothing when it has none).
                if let Some(day) = notes::diary_date(&n.rel_path) {
                    let text = notes::read(&self.shared.notes_dir, &n.rel_path).unwrap_or_default();
                    let mut seen: Vec<String> = Vec::new();
                    for t in tags::in_note(&text) {
                        if !seen.iter().any(|s| s.eq_ignore_ascii_case(&t)) {
                            seen.push(t);
                        }
                    }
                    let subtitle = seen.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ");
                    // The month is added below, to its oldest day.
                    let title = notes::diary_title(day, today, false);
                    let moon = match moon::event_on(day, &chrono::Local) {
                        Some(moon::Event::New) => 1,
                        Some(moon::Event::Full) => 2,
                        None => 0,
                    };
                    return NoteItem { path: n.rel_path.into(), title: title.into(), subtitle: subtitle.into(), moon, week_end: false, today: day == today };
                }
                let title = shown.strip_suffix(".md").unwrap_or(shown).to_string();
                let subtitle = hit.snippet.unwrap_or_else(modified_str);
                NoteItem { path: n.rel_path.into(), title: title.into(), subtitle: subtitle.into(), moon: 0, week_end: false, today: false }
            })
            .collect();
        let mut items = items;
        // The journal lists its days newest first (other notes after them,
        // most recently edited first); other workspaces, by last edit.
        if ws.is_empty() || ws == workspaces::JOURNAL {
            notes::sort_by_day(&mut items, |it| &it.path);
        }
        let days: Vec<_> = items.iter().map(|it| notes::diary_date(&it.path)).collect();
        for ((it, day), first) in items.iter_mut().zip(&days).zip(notes::month_firsts(&days)) {
            if let (Some(day), true) = (day, first) {
                it.title = notes::diary_title(*day, today, true).into();
            }
        }
        for (it, end) in items.iter_mut().zip(notes::week_breaks(&days)) {
            it.week_end = end;
        }
        ui.set_notes(ModelRc::new(VecModel::from(items)));
    }

    /// The command box changed: search as you type, unless it's a command.
    fn command_edited(self: &Rc<Self>, text: &str) {
        let ui = self.ui();
        ui.set_command_help(SharedString::new());
        let filter = if command::searches(text) { text.trim() } else { "" };
        if ui.get_filter() != filter {
            ui.set_filter(filter.into());
            self.refresh_list();
        }
    }

    /// Enter or ">" in the command box.
    fn run_command(self: &Rc<Self>, text: &str) {
        let ui = self.ui();
        match command::parse(text) {
            command::Command::Empty | command::Command::Search(_) => self.command_edited(text),
            command::Command::Help => ui.set_command_help(command::HELP.into()),
            command::Command::Error(e) => self.show_message(e, 6),
            command::Command::New(name) => {
                ui.set_command(SharedString::new());
                self.new_note(&name);
            }
            command::Command::NewDay(days) => {
                ui.set_command(SharedString::new());
                let day = chrono::Local::now().date_naive() + chrono::Duration::days(days);
                self.open_day(day);
            }
        }
    }

    /// Create note `name` in the active workspace (unless the name starts
    /// with one, `feina/Projecte`) and open it.
    fn new_note(self: &Rc<Self>, name: &str) {
        let ws = self.active_workspace();
        let dir = &self.shared.notes_dir;
        let named = workspaces::list(dir).iter().any(|w| w.folder == workspaces::folder_of(name));
        let path = if ws.is_empty() || named { name.to_string() } else { format!("{ws}/{name}") };
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            notes::create(dir, &path)
        };
        match res {
            Ok(rel) => {
                self.refresh_list();
                self.open(&rel);
                if rel == today_name(&self.shared.notes_dir) {
                    self.add_calendar(rel, chrono::Local::now().date_naive());
                }
            }
            Err(e) => self.show_message(format!("Could not create note: {e}"), 6),
        }
    }

    fn save_now(&self) {
        self.save_timer.stop();
        let ui = self.ui();
        let mut ed = self.editor.borrow_mut();
        let Some(path) = ed.path.clone() else { return };
        let text = ui.get_editor_text().to_string();
        if text == ed.saved {
            ui.set_dirty(false);
            return;
        }
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            notes::write(&self.shared.notes_dir, &path, &text)
        };
        match res {
            Ok(()) => {
                ed.saved = text;
                self.all_tags.borrow_mut().take();
                ui.set_dirty(false);
                let engine = self.engine.clone();
                self.sync_timer.start(TimerMode::SingleShot, SYNC_AFTER_SAVE_DELAY, move || engine.request());
            }
            Err(e) => {
                log::error!("save {path}: {e}");
                ui.set_message(format!("Could not save {path}: {e}").into());
            }
        }
    }

    fn open(self: &Rc<Self>, path: &str) {
        self.save_now();
        let ui = self.ui();
        match notes::read(&self.shared.notes_dir, path) {
            Ok(text) => {
                *self.editor.borrow_mut() = EditorState { path: Some(path.to_string()), saved: text.clone() };
                self.set_text(&text);
                ui.set_current_path(path.into());
                ui.set_current_is_config(calendar::is_config(path));
                ui.set_dirty(false);
                ui.set_preview(false);
                self.close_history();
                self.close_files();
                self.close_check();
                self.clear_link_suggestions();
                self.update_backlinks();
            }
            Err(e) => self.show_message(format!("Could not open {path}: {e}"), 6),
        }
    }

    fn close_editor(&self) {
        *self.editor.borrow_mut() = EditorState::default();
        let ui = self.ui();
        ui.set_current_path(SharedString::new());
        ui.set_current_is_config(false);
        self.set_text("");
        ui.set_dirty(false);
        ui.set_preview(false);
        self.close_history();
        self.close_files();
        self.close_check();
        self.clear_link_suggestions();
        self.update_backlinks();
    }

    /// "Check config" on CONFIG.md: show what's wrong with it, or what the
    /// calendars give. The calendars are fetched in the background.
    fn check_config(self: &Rc<Self>) {
        self.save_now();
        self.close_history();
        self.close_files();
        let ui = self.ui();
        ui.set_check_text("Checking CONFIG.md and loading the calendars…".into());
        ui.set_show_check(true);
        let gen = self.check_gen.get() + 1;
        self.check_gen.set(gen);
        // The open CONFIG.md's folder: the top, or a workspace.
        let open = self.editor.borrow().path.clone().unwrap_or_default();
        let dir = self.shared.notes_dir.join(workspaces::folder_of(&open));
        let day = chrono::Local::now().date_naive();
        let weak = self.ui.clone();
        let spawned = std::thread::Builder::new().name("diari-check".into()).spawn(move || {
            let report = calendar::check(&dir, day);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                with_app(|a| {
                    // Only if this check is still the one shown.
                    if a.check_gen.get() == gen && ui.get_show_check() {
                        ui.set_check_text(report.into());
                    }
                })
            });
        });
        if let Err(e) = spawned {
            ui.set_check_text(format!("Could not start the check: {e}").into());
        }
    }

    /// Camera button (or "Photo" in a note's menu, `into_note`): open the
    /// camera app; the picture is added when diari comes back.
    fn take_photo(self: &Rc<Self>, into_note: bool) {
        #[cfg(target_os = "android")]
        {
            self.save_now();
            let into = if into_note { self.editor.borrow().path.clone() } else { None };
            let name = format!("diari-{}.jpg", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            match android::take_photo(&name) {
                Ok(uri) => *self.pending_photo.borrow_mut() = Some((uri, into)),
                Err(e) => self.show_message(format!("Could not take a picture: {e}"), 6),
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = into_note;
            self.show_message("Taking pictures works on Android; on desktop, drop pictures on the window.", 6);
        }
    }

    /// "Send to…": hand the open note's text to another app through the
    /// system's share sheet (Android's chooser, the macOS share menu).
    /// Elsewhere it opens a new mail with the note in it.
    fn send_note(self: &Rc<Self>) {
        let Some(path) = self.editor.borrow().path.clone() else { return };
        self.save_now();
        let text = self.ui().get_editor_text().to_string();
        let title = path.rsplit('/').next().unwrap_or(&path).trim_end_matches(".md").to_string();
        if let Err(e) = platform_send(&title, &text) {
            self.show_message(format!("Could not send {title}: {e}"), 6);
        }
    }

    /// Back from the camera app: add the picture (if one was taken) to its
    /// note's attachments with a `- HH:MM [name](…)` line.
    #[cfg(target_os = "android")]
    fn import_photo(self: &Rc<Self>) {
        let Some((uri, into)) = self.pending_photo.borrow_mut().take() else { return };
        let staging = self.shared.data_dir.join("incoming");
        match android::import_photo(&uri, &staging) {
            Ok(Some(f)) => {
                let time = chrono::Local::now().time();
                self.add_to_note(into, |dir, rel| {
                    let target = attachments::add(dir, rel, &f.path, &f.name, attachments::Take::Move)?;
                    let label = target.rsplit('/').next().unwrap_or(&target).to_string();
                    Ok(vec![attachments::link_line(time, &label, &target)])
                });
            }
            Ok(None) => {}
            Err(e) => self.show_message(format!("Could not add the picture: {e}"), 8),
        }
    }

    /// Android's back gesture (or Escape): step back one level. False when
    /// there's nowhere to go back to, so Android leaves the app.
    fn back_pressed(self: &Rc<Self>, wide: bool) -> bool {
        let ui = self.ui();
        match *self.voice.borrow() {
            Voice::AskDownload { .. } | Voice::Recording { .. } => {}
            Voice::Working => return true,
            Voice::Idle => {
                return self.back_from_screen(&ui, wide);
            }
        }
        self.voice_cancel();
        true
    }

    fn back_from_screen(self: &Rc<Self>, ui: &AppWindow, wide: bool) -> bool {
        if ui.get_show_settings() {
            ui.set_show_settings(false);
        } else if ui.get_show_check() {
            self.close_check();
        } else if ui.get_show_help() {
            ui.set_show_help(false);
        } else if ui.get_show_files() {
            self.close_files();
        } else if ui.get_show_history() {
            self.close_history();
        } else if !wide && !ui.get_current_path().is_empty() {
            self.save_now();
            self.close_editor();
            self.refresh_list();
        } else {
            return false;
        }
        true
    }

    fn set_voice(&self, state: i32, text: impl Into<SharedString>) {
        let ui = self.ui();
        ui.set_voice_state(state);
        ui.set_voice_text(text.into());
    }

    /// Mic button (or "Voice note" in a note's menu, `into_note`): record,
    /// then add the transcribed text to the open note or today's.
    fn voice_record(self: &Rc<Self>, into_note: bool) {
        if !matches!(*self.voice.borrow(), Voice::Idle) {
            return;
        }
        let into = if into_note { self.editor.borrow().path.clone() } else { None };
        if !voice::model_path(&self.shared.data_dir).exists() {
            *self.voice.borrow_mut() = Voice::AskDownload { into };
            self.set_voice(
                1,
                format!(
                    "Voice notes are transcribed on this device, with a {} MB speech model that's downloaded once. Download it now?",
                    voice::MODEL_SIZE_MB
                ),
            );
            return;
        }
        self.start_recording(into);
    }

    fn start_recording(self: &Rc<Self>, into: Option<String>) {
        match voice::Recorder::start() {
            Ok(rec) => {
                let at = chrono::Local::now().time();
                *self.voice.borrow_mut() = Voice::Recording { rec, into, at };
                self.set_voice(2, "Recording 0:00");
                let weak = Rc::downgrade(self);
                self.voice_timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
                    if let Some(a) = weak.upgrade() {
                        a.voice_tick();
                    }
                });
            }
            Err(e) => {
                *self.voice.borrow_mut() = Voice::Idle;
                self.set_voice(0, "");
                self.show_message(e, 8);
            }
        }
    }

    fn voice_tick(self: &Rc<Self>) {
        let secs = match &*self.voice.borrow() {
            Voice::Recording { rec, .. } => rec.elapsed().as_secs(),
            _ => return,
        };
        if secs >= voice::MAX_SECS {
            self.voice_stop();
        } else {
            self.ui().set_voice_text(format!("Recording {}:{:02}", secs / 60, secs % 60).into());
        }
    }

    /// Stop recording and transcribe in the background.
    fn voice_stop(self: &Rc<Self>) {
        self.voice_timer.stop();
        let prev = {
            let mut v = self.voice.borrow_mut();
            if !matches!(*v, Voice::Recording { .. }) {
                return;
            }
            std::mem::replace(&mut *v, Voice::Working)
        };
        let Voice::Recording { rec, into, at } = prev else { return };
        self.set_voice(3, "Transcribing…");
        let samples = match rec.stop() {
            Ok(s) => s,
            Err(e) => {
                self.voice_done(Err(e), into, at);
                return;
            }
        };
        let model = voice::model_path(&self.shared.data_dir);
        let language = self.shared.config.lock().unwrap().voice_language.clone();
        let weak = self.ui.clone();
        let spawned = std::thread::Builder::new().name("diari-transcribe".into()).spawn(move || {
            let started = std::time::Instant::now();
            let r = voice::transcribe(&model, &samples, &language);
            log::info!(
                "transcribed {:.1}s of audio (level {:.4}) in {:.1}s: {} chars",
                samples.len() as f32 / voice::SAMPLE_RATE as f32,
                voice::rms(&samples),
                started.elapsed().as_secs_f32(),
                r.as_ref().map_or(0, |t| t.chars().count())
            );
            let _ = weak.upgrade_in_event_loop(move |_| with_app(|a| a.voice_done(r, into, at)));
        });
        if let Err(e) = spawned {
            *self.voice.borrow_mut() = Voice::Idle;
            self.set_voice(0, "");
            self.show_message(format!("Could not transcribe: {e}"), 8);
        }
    }

    fn voice_done(self: &Rc<Self>, r: Result<String, String>, into: Option<String>, at: chrono::NaiveTime) {
        *self.voice.borrow_mut() = Voice::Idle;
        self.set_voice(0, "");
        match r {
            Ok(t) if t.trim().is_empty() => self.show_message("Nothing was heard in the recording.", 5),
            Ok(t) => {
                let line = notes::quick_line(at, &t);
                self.add_to_note(into, |_, _| Ok(vec![line]));
            }
            Err(e) => self.show_message(e, 10),
        }
    }

    /// Cancel the download question or the recording (the audio is dropped).
    fn voice_cancel(&self) {
        self.voice_timer.stop();
        let prev = {
            let mut v = self.voice.borrow_mut();
            if matches!(*v, Voice::Working) {
                return;
            }
            std::mem::replace(&mut *v, Voice::Idle)
        };
        if let Voice::Recording { rec, .. } = prev {
            let _ = rec.stop();
        }
        self.set_voice(0, "");
    }

    /// Download the speech model, then start the recording that asked for it.
    fn voice_download(self: &Rc<Self>) {
        let prev = {
            let mut v = self.voice.borrow_mut();
            if !matches!(*v, Voice::AskDownload { .. }) {
                return;
            }
            std::mem::replace(&mut *v, Voice::Working)
        };
        let Voice::AskDownload { into } = prev else { return };
        self.set_voice(3, "Downloading the speech model…");
        let data_dir = self.shared.data_dir.clone();
        let weak = self.ui.clone();
        let spawned = std::thread::Builder::new().name("diari-model".into()).spawn(move || {
            let w = weak.clone();
            let r = voice::download_model(&data_dir, &move |done, total| {
                let text = match total {
                    Some(t) if t > 0 => format!("Downloading the speech model… {}%", done * 100 / t),
                    _ => format!("Downloading the speech model… {} MB", done / 1_000_000),
                };
                let _ = w.upgrade_in_event_loop(move |ui| ui.set_voice_text(text.into()));
            });
            let _ = weak.upgrade_in_event_loop(move |_| {
                with_app(|a| {
                    *a.voice.borrow_mut() = Voice::Idle;
                    a.set_voice(0, "");
                    match r {
                        Ok(_) => a.start_recording(into),
                        Err(e) => a.show_message(format!("Could not download the speech model: {e}"), 10),
                    }
                })
            });
        });
        if let Err(e) = spawned {
            *self.voice.borrow_mut() = Voice::Idle;
            self.set_voice(0, "");
            self.show_message(format!("Could not download the speech model: {e}"), 8);
        }
    }

    fn close_check(&self) {
        self.check_gen.set(self.check_gen.get() + 1);
        let ui = self.ui();
        ui.set_show_check(false);
        ui.set_check_text(SharedString::new());
    }

    /// Show the files attached to the open note.
    fn open_files(self: &Rc<Self>) {
        self.save_now();
        self.close_history();
        self.close_check();
        self.fill_files();
        self.ui().set_show_files(true);
    }

    fn fill_files(self: &Rc<Self>) {
        let Some(note) = self.editor.borrow().path.clone() else { return };
        let items: Vec<FileItem> = attachments::list(&self.shared.notes_dir, &note)
            .into_iter()
            .map(|a| {
                // Same loader as the preview: upright, scaled, off the UI thread.
                let image = if attachments::is_image(&a.name) {
                    self.picture_of(images::Source::Local(a.path.clone()))
                } else {
                    None
                };
                let ext = a.name.rsplit_once('.').map(|(_, e)| e.to_uppercase()).unwrap_or_default();
                FileItem {
                    is_image: image.is_some(),
                    image: image.unwrap_or_default(),
                    size: attachments::format_size(a.size).into(),
                    ext: ext.chars().take(4).collect::<String>().into(),
                    name: a.name.into(),
                }
            })
            .collect();
        self.ui().set_files(ModelRc::new(VecModel::from(items)));
    }

    fn close_files(&self) {
        let ui = self.ui();
        ui.set_show_files(false);
        ui.set_files(ModelRc::default());
    }

    fn open_attachment(self: &Rc<Self>, name: &str) {
        let Some(note) = self.editor.borrow().path.clone() else { return };
        let path = attachments::dir_for(&note);
        let target = format!("{}/{name}", path.rsplit('/').next().unwrap_or(&path));
        self.open_link(&target);
    }

    /// Delete an attached file, and the note's line that linked to it.
    fn delete_attachment(self: &Rc<Self>, name: &str) {
        let Some(note) = self.editor.borrow().path.clone() else { return };
        self.save_now();
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            attachments::delete(&self.shared.notes_dir, &note, name)
        };
        match res {
            Ok(new_text) => {
                if let Some(text) = new_text {
                    self.editor.borrow_mut().saved = text.clone();
                    self.set_text(&text);
                }
                self.fill_files();
                self.refresh_list();
                self.show_message(format!("Deleted {name}"), 4);
                self.engine.request();
            }
            Err(e) => self.show_message(format!("Could not delete {name}: {e}"), 6),
        }
    }

    /// Replace the editor's whole text (opening, restoring, reloading).
    fn set_text(&self, text: &str) {
        self.ui().set_editor_text(text.into());
    }

    /// The user changed the text: mark it dirty and schedule the autosave.
    fn mark_edited(self: &Rc<Self>) {
        self.ui().set_dirty(true);
        let weak = Rc::downgrade(self);
        self.save_timer.start(TimerMode::SingleShot, AUTOSAVE_DELAY, move || {
            if let Some(a) = weak.upgrade() {
                a.save_now();
                a.refresh_list();
            }
        });
    }


    /// Show the quick-add bar (hidden otherwise), prefilled with `text`.
    fn show_quick_add(&self, text: &str) {
        let ui = self.ui();
        ui.set_quick_text(text.into());
        ui.set_quick_visible(true);
    }

    /// Append `- HH:MM text` to today's note without opening it.
    fn quick_add(self: &Rc<Self>, text: &str) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let line = notes::quick_line(chrono::Local::now().time(), text);
        let added = self.add_to_today(|_, _| Ok(vec![line]));
        if added {
            self.ui().set_quick_text(SharedString::new());
            self.ui().set_quick_visible(false);
        }
        added
    }

    /// Append lines to today's note (creating it), refresh what's shown and
    /// queue a sync. `make` gets the notes dir and today's note path, and may
    /// first store attachments next to it.
    fn add_to_today(
        self: &Rc<Self>,
        make: impl FnOnce(&std::path::Path, &str) -> std::io::Result<Vec<String>>,
    ) -> bool {
        self.add_to_note(None, make)
    }

    /// Like `add_to_today`, for note `note` (today's note when `None`).
    fn add_to_note(
        self: &Rc<Self>,
        note: Option<String>,
        make: impl FnOnce(&std::path::Path, &str) -> std::io::Result<Vec<String>>,
    ) -> bool {
        self.save_now();
        let dir = &self.shared.notes_dir;
        let created_today;
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            created_today = note.is_none() && !dir.join(today_name(dir)).exists();
            let rel = match note {
                Some(rel) => Ok(rel),
                None => notes::today(dir, chrono::Local::now().date_naive()),
            };
            rel.and_then(|rel| {
                let lines = make(dir, &rel)?;
                for line in &lines {
                    notes::append_line(dir, &rel, line)?;
                }
                Ok((rel, lines.len()))
            })
        };
        match res {
            Ok((rel, n)) => {
                // If that note is open, show the new lines there too.
                if self.editor.borrow().path.as_deref() == Some(rel.as_str()) {
                    if let Ok(t) = notes::read(dir, &rel) {
                        self.editor.borrow_mut().saved = t.clone();
                        self.set_text(&t);
                        if self.ui().get_preview() {
                            self.update_preview();
                        }
                    }
                }
                self.refresh_list();
                let what = if n == 1 { String::new() } else { format!("{n} items ") };
                self.show_message(format!("Added {what}to {rel}"), 4);
                self.engine.request();
                if created_today {
                    self.add_calendar(rel, chrono::Local::now().date_naive());
                }
                true
            }
            Err(e) => {
                self.show_message(format!("Could not add to the note: {e}"), 6);
                false
            }
        }
    }

    #[cfg(not(target_os = "android"))]
    /// The note files dropped on the window go to: the open one, else today's.
    fn drop_target(&self) -> Option<String> {
        self.editor.borrow().path.clone()
    }

    #[cfg(not(target_os = "android"))]
    /// Files dragged over the window (desktop): say where they'd go.
    fn drag_hover(&self) {
        let target = self.drop_target().unwrap_or_else(|| "today's note".into());
        self.ui().set_message(format!("Drop to attach to {target}").into());
    }

    #[cfg(not(target_os = "android"))]
    fn drag_cancelled(&self) {
        self.ui().set_message(SharedString::new());
    }

    #[cfg(not(target_os = "android"))]
    /// Files dropped on the window (desktop): copy them into the note's
    /// attachment folder and link each one, as for files shared on Android.
    fn drop_files(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let (files, dirs): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_file());
        if files.is_empty() {
            if !dirs.is_empty() {
                self.show_message("Folders can't be attached; drop the files inside them", 6);
            }
            return;
        }
        let note = self.drop_target();
        let opened_today = note.is_none();
        let time = chrono::Local::now().time();
        let added = self.add_to_note(note, |dir, rel| {
            let mut lines = Vec::new();
            for f in &files {
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let target = attachments::add(dir, rel, f, &name, attachments::Take::Copy)?;
                let label = target.rsplit('/').next().unwrap_or(&target).to_string();
                lines.push(attachments::link_line(time, &label, &target));
            }
            Ok(lines)
        });
        if added && opened_today {
            self.open_today();
        }
        if !dirs.is_empty() {
            self.show_message(format!("Attached {} file(s); folders were skipped", files.len()), 6);
        }
    }

    /// Text shared from another app: append it after the first sync (so a
    /// today's note made on another device is pulled in first), then return
    /// to that app.
    fn receive_share(self: &Rc<Self>, text: String, files: Vec<SharedFile>) {
        if text.trim().is_empty() && files.is_empty() {
            finish_activity();
            return;
        }
        self.ui().set_message("Adding to today's note…".into());
        *self.pending_share.borrow_mut() = Some((text, files));
    }

    /// Store shared files in today's note's attachment folder, link each one
    /// (and add any shared text), then return to the sending app.
    fn finish_pending_share(self: &Rc<Self>) {
        let Some((text, files)) = self.pending_share.borrow_mut().take() else { return };
        let time = chrono::Local::now().time();
        let added = self.add_to_today(|dir, rel| {
            let mut lines = Vec::new();
            for f in &files {
                let target = attachments::add(dir, rel, &f.path, &f.name, attachments::Take::Move)?;
                let label = target.rsplit('/').next().unwrap_or(&target).to_string();
                lines.push(attachments::link_line(time, &label, &target));
            }
            // Text shared along with files is often just the file name again.
            if !text.trim().is_empty() && !files.iter().any(|f| text.trim() == f.name) {
                lines.push(notes::quick_line(time, &text));
            }
            Ok(lines)
        });
        if added {
            slint::Timer::single_shot(SHARE_DONE_DELAY, finish_activity);
        }
    }

    /// A link in the preview was tapped: open the web page, or the attached
    /// file with the system's app for it.
    fn open_link(self: &Rc<Self>, target: &str) {
        if target.starts_with('#') {
            self.open_tag(target);
            return;
        }
        if let Some(name) = target.strip_prefix("[[").and_then(|t| t.strip_suffix("]]")) {
            self.open_wikilink(name);
            return;
        }
        let res = if attachments::is_url(target) {
            platform_open_url(target)
        } else {
            let note = self.editor.borrow().path.clone().unwrap_or_default();
            match attachments::resolve_link(&self.shared.notes_dir, &note, target) {
                Some(path) if path.is_file() => platform_open_file(&path, &note),
                _ => Err(format!("{target} was not found")),
            }
        };
        if let Err(e) = res {
            self.show_message(format!("Could not open: {e}"), 6);
        }
    }

    /// A `#tag` was tapped: list the notes that have it. On a narrow screen
    /// the note is closed to show the list.
    fn open_tag(self: &Rc<Self>, tag: &str) {
        let ui = self.ui();
        ui.set_filter(tag.into());
        ui.set_command(tag.into());
        if !ui.get_wide() {
            self.save_now();
            self.close_editor();
        }
        self.refresh_list();
    }

    /// The notes linking to the open one, for the row under the editor.
    fn update_backlinks(&self) {
        let note = self.editor.borrow().path.clone();
        let mut names: Vec<SharedString> = Vec::new();
        if let Some(note) = note {
            for b in links::backlinks(&self.shared.notes_dir, &note) {
                let name: SharedString = b.from.strip_suffix(".md").unwrap_or(&b.from).into();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        self.ui().set_backlinks(ModelRc::new(VecModel::from(names)));
    }

    /// After each change in the editor: offer note names while a `[[…` link
    /// is being typed, and tags while a `#tag` is.
    fn link_typed(&self, text: &str, cursor: usize, preedit: &str) {
        if let Some((start, typed)) = links::pending_query(text, cursor) {
            self.tag_query.set(false);
            return self.offer_links(start, cursor, &format!("{typed}{preedit}"));
        }
        match tags::pending_query(text, cursor) {
            Some((start, typed)) => {
                let mut cache = self.all_tags.borrow_mut();
                let all = cache.get_or_insert_with(|| tags::all(&self.shared.notes_dir));
                let names = tags::suggestions(all, &format!("{typed}{preedit}"), 8);
                if names.is_empty() {
                    drop(cache);
                    return self.clear_link_suggestions();
                }
                self.link_query.set(Some((start, cursor)));
                self.tag_query.set(true);
                let names: Vec<SharedString> = names.into_iter().map(Into::into).collect();
                self.ui().set_link_suggestions(ModelRc::new(VecModel::from(names)));
            }
            None => self.clear_link_suggestions(),
        }
    }

    /// Offer note names for the `[[…` link being typed.
    fn offer_links(&self, start: usize, cursor: usize, typed: &str) {
        let rels: Vec<String> = notes::list(&self.shared.notes_dir).into_iter().map(|n| n.rel_path).collect();
        let ws = self.editor.borrow().path.as_deref().map(workspaces::folder_of).unwrap_or("").to_string();
        let names = links::suggestions(&rels, typed, 8, &ws);
        self.link_query.set(Some((start, cursor)));
        let names: Vec<SharedString> = names.into_iter().map(Into::into).collect();
        self.ui().set_link_suggestions(ModelRc::new(VecModel::from(names)));
    }

    fn clear_link_suggestions(&self) {
        self.link_query.set(None);
        let ui = self.ui();
        if ui.get_link_suggestions().row_count() > 0 {
            ui.set_link_suggestions(ModelRc::default());
        }
    }

    /// A suggestion was tapped: finish the link with it.
    fn pick_link(self: &Rc<Self>, name: &str) {
        let Some((start, cursor)) = self.link_query.get() else { return };
        let text = self.ui().get_editor_text().to_string();
        if start > cursor || cursor > text.len() || !text.is_char_boundary(start) || !text.is_char_boundary(cursor) {
            self.clear_link_suggestions();
            return;
        }
        let (new, pos) = if self.tag_query.get() {
            tags::complete(&text, start, cursor, name)
        } else {
            links::complete(&text, start, cursor, name)
        };
        self.set_text(&new);
        self.mark_edited();
        self.clear_link_suggestions();
        let ui = self.ui();
        ui.set_cursor_request_pos(pos as i32);
        self.cursor_request.set(self.cursor_request.get() + 1);
        ui.set_cursor_request(self.cursor_request.get());
    }

    /// `[[name]]` was tapped: open that note, creating it if there's none.
    fn open_wikilink(self: &Rc<Self>, name: &str) {
        let name = name.split(['#', '|']).next().unwrap_or(name).trim();
        let rels: Vec<String> = notes::list(&self.shared.notes_dir).into_iter().map(|n| n.rel_path).collect();
        let from = self.editor.borrow().path.as_deref().map(workspaces::folder_of).unwrap_or("").to_string();
        if let Some(rel) = links::resolve(name, rels.iter().map(String::as_str), &from) {
            self.open(&rel);
            return;
        }
        // A new note goes in the linking note's workspace, unless the link
        // names one (`[[feina/X]]`).
        let ws_names: Vec<String> = workspaces::list(&self.shared.notes_dir).into_iter().map(|w| w.folder).collect();
        let path = if from.is_empty() || ws_names.iter().any(|w| w == workspaces::folder_of(name)) {
            name.to_string()
        } else {
            format!("{from}/{name}")
        };
        let res = {
            let _g = self.shared.fs_lock.lock().unwrap();
            notes::create(&self.shared.notes_dir, &path)
        };
        match res {
            Ok(rel) => {
                self.refresh_list();
                self.open(&rel);
                self.show_message(format!("Created {rel}"), 4);
                self.engine.request();
            }
            Err(e) => self.show_message(format!("Could not create {name}: {e}"), 6),
        }
    }

    /// Add the day's events from the calendars listed in CONFIG.md to the
    /// new daily note `rel`. They're fetched in the background; the note can
    /// be used meanwhile.
    /// Add `day`'s calendar events to note `rel` (that day's daily note).
    fn add_calendar(self: &Rc<Self>, rel: String, day: chrono::NaiveDate) {
        let journal = self.shared.notes_dir.join(workspaces::journal(&self.shared.notes_dir));
        let sources = match calendar::load_sources(&journal) {
            Ok(s) => s,
            Err(e) => {
                self.show_message(e, 10);
                return;
            }
        };
        if sources.is_empty() {
            return;
        }
        let ui = self.ui.clone();
        let spawned = std::thread::Builder::new().name("diari-calendar".into()).spawn(move || {
            let (block, errors) = calendar::agenda(&sources, day);
            let _ = ui.upgrade_in_event_loop(move |_| {
                with_app(|a| {
                    if !block.is_empty() {
                        a.add_to_note(Some(rel), |_, _| Ok(vec![block]));
                    }
                    if !errors.is_empty() {
                        a.show_message(errors.join("\n"), 10);
                    }
                })
            });
        });
        if let Err(e) = spawned {
            self.show_message(format!("Could not load calendars: {e}"), 6);
        }
    }

    /// Open today's note, creating it if needed.
    fn open_today(self: &Rc<Self>) {
        self.open_day(chrono::Local::now().date_naive());
    }

    /// Open `day`'s daily note, creating it (with that day's calendar
    /// events) if needed.
    fn open_day(self: &Rc<Self>, day: chrono::NaiveDate) {
        // Daily notes are in the journal: show that workspace.
        let ws = self.active_workspace();
        if !ws.is_empty() && ws != workspaces::JOURNAL {
            self.select_workspace(workspaces::JOURNAL);
        }
        let (res, created) = {
            let _g = self.shared.fs_lock.lock().unwrap();
            let created = !self.shared.notes_dir.join(day_name(&self.shared.notes_dir, day)).exists();
            (notes::today(&self.shared.notes_dir, day), created)
        };
        match res {
            Ok(rel) => {
                self.refresh_list();
                self.open(&rel);
                if created {
                    self.add_calendar(rel, day);
                }
            }
            Err(e) => self.show_message(format!("Could not open the note for {day}: {e}"), 6),
        }
    }

    /// At launch: open today's note now if it exists, else after the first sync.
    fn open_today_at_launch(self: &Rc<Self>) {
        let name = today_name(&self.shared.notes_dir);
        if self.shared.notes_dir.join(&name).exists() {
            self.open(&name);
        } else {
            self.open_today_after_sync.set(true);
        }
    }

    fn open_history(self: &Rc<Self>) {
        self.save_now();
        self.close_files();
        self.close_check();
        let Some(path) = self.editor.borrow().path.clone() else { return };
        let versions = match sync::git::file_history(&self.shared.notes_dir, &path, HISTORY_LIMIT) {
            Ok(v) => v,
            Err(e) => {
                self.show_message(format!("Could not read history: {}", e.message()), 6);
                return;
            }
        };
        let Some(newest) = versions.first().map(|v| v.id.clone()) else {
            self.show_message("No history yet — sync hasn't committed this note", 6);
            return;
        };
        let items: Vec<VersionItem> = versions
            .iter()
            .map(|v| VersionItem {
                id: v.id.clone().into(),
                title: v.time.clone().into(),
                subtitle: format!("{} · {}", v.summary, v.short).into(),
            })
            .collect();
        *self.history.borrow_mut() = versions;
        let ui = self.ui();
        ui.set_versions(ModelRc::new(VecModel::from(items)));
        ui.set_show_history(true);
        self.select_version(&newest);
    }

    fn select_version(self: &Rc<Self>, id: &str) {
        let Some(path) = self.editor.borrow().path.clone() else { return };
        let ui = self.ui();
        ui.set_history_selected(id.into());
        let text = match sync::git::file_at(&self.shared.notes_dir, id, &path) {
            Ok(Some(t)) => t,
            Ok(None) => "(file did not exist in this version)".to_string(),
            Err(e) => format!("(could not read this version: {})", e.message()),
        };
        ui.set_history_text(text.into());
        let rows: Vec<DiffRow> = match sync::git::file_diff(&self.shared.notes_dir, id, &path) {
            Ok(lines) => lines
                .into_iter()
                .map(|l| {
                    use sync::git::DiffLine::*;
                    let (kind, text) = match l {
                        Context(t) => (0, t),
                        Added(t) => (1, t),
                        Removed(t) => (2, t),
                        Gap => (3, String::new()),
                    };
                    DiffRow { kind, text: text.into() }
                })
                .collect(),
            Err(e) => vec![DiffRow { kind: 3, text: format!("Could not compute changes: {}", e.message()).into() }],
        };
        ui.set_history_diff(ModelRc::new(VecModel::from(rows)));
    }

    fn restore_version(self: &Rc<Self>) {
        let ui = self.ui();
        let id = ui.get_history_selected().to_string();
        let Some(path) = self.editor.borrow().path.clone() else { return };
        let Ok(Some(text)) = sync::git::file_at(&self.shared.notes_dir, &id, &path) else {
            self.show_message("Could not restore this version", 6);
            return;
        };
        let when = self.history.borrow().iter().find(|v| v.id == id).map(|v| v.time.clone()).unwrap_or_default();
        self.close_history();
        self.set_text(&text);
        self.mark_edited();
        self.show_message(format!("Restored version from {when}"), 6);
    }

    fn close_history(&self) {
        self.history.borrow_mut().clear();
        let ui = self.ui();
        ui.set_show_history(false);
        ui.set_versions(ModelRc::default());
        ui.set_history_selected(SharedString::new());
        ui.set_history_text(SharedString::new());
        ui.set_history_diff(ModelRc::default());
    }

    fn update_preview(self: &Rc<Self>) {
        let ui = self.ui();
        let note = self.editor.borrow().path.clone().unwrap_or_default();
        let toggled = {
            let mut t = self.callouts_toggled.borrow_mut();
            if t.0 != note {
                *t = (note.clone(), Default::default());
            }
            t.1.clone()
        };
        // A folded callout shows its title only.
        let folded = |c: &markdown::Callout| c.fold.is_some_and(|f| f != toggled.contains(&c.pos));
        let blocks: Vec<MdBlock> = markdown::parse(&ui.get_editor_text())
            .into_iter()
            .filter(|b| b.kind == markdown::Kind::CalloutTitle || !b.callout.as_ref().is_some_and(folded))
            .map(|b| {
                let mut kind = b.kind.code();
                let mut image = slint::Image::default();
                if b.kind == markdown::Kind::Link {
                    // Pictures show inline once loaded; anything else stays a
                    // link to open.
                    if let Some(img) = self.picture(&note, &b.target, b.image) {
                        kind = PREVIEW_IMAGE;
                        image = img;
                    }
                }
                let checked = matches!(b.kind, markdown::Kind::Task { done: true });
                let code = code_lines(&b);
                MdBlock {
                    kind,
                    text: b.text.into(),
                    indent: b.indent,
                    image,
                    target: b.target.into(),
                    checked,
                    pos: b.pos as i32,
                    callout: b.callout.map_or(0, |c| c.color.code()),
                    foldable: b.callout.is_some_and(|c| c.fold.is_some()),
                    folded: b.callout.as_ref().is_some_and(folded),
                    callout_last: false,
                    columns: table_columns(&b.cells),
                    chips: chips(&b.chips),
                    code,
                }
            })
            .collect();
        let mut blocks = blocks;
        for i in 0..blocks.len() {
            let next_same = blocks.get(i + 1).is_some_and(|n| n.callout > 0 && n.kind != markdown::Kind::CalloutTitle.code());
            blocks[i].callout_last = blocks[i].callout > 0 && !next_same;
        }
        // Notes that link here, each with the line that does.
        let back = if note.is_empty() { Vec::new() } else { links::backlinks(&self.shared.notes_dir, &note) };
        if !back.is_empty() {
            let block = |kind: i32, text: String, target: String| MdBlock {
                kind,
                text: text.into(),
                target: target.into(),
                ..Default::default()
            };
            blocks.push(block(markdown::Kind::Rule.code(), String::new(), String::new()));
            blocks.push(block(markdown::Kind::Heading(3).code(), format!("Linked from ({})", back.len()), String::new()));
            for b in back {
                let name = b.from.strip_suffix(".md").unwrap_or(&b.from).to_string();
                blocks.push(block(markdown::Kind::Link.code(), format!("{name}: {}", links::plain(&b.line)), format!("[[{name}]]")));
            }
        }
        ui.set_blocks(ModelRc::new(VecModel::from(blocks)));
    }

    /// The picture a preview link points to, if it's one and it's loaded.
    /// Starts loading it otherwise; the preview is refreshed when it's ready.
    fn picture(self: &Rc<Self>, note: &str, target: &str, written_as_image: bool) -> Option<slint::Image> {
        self.picture_of(self.picture_source(note, target, written_as_image)?)
    }

    /// Where the picture a link points to comes from, if it's a picture.
    fn picture_source(&self, note: &str, target: &str, written_as_image: bool) -> Option<images::Source> {
        let src = if attachments::is_url(target) {
            let web = target.starts_with("https://") || target.starts_with("http://");
            if !web || !(written_as_image || attachments::is_image(target)) {
                return None;
            }
            Some(images::Source::Web(target.to_string()))
        } else {
            if !(written_as_image || attachments::is_image(target)) {
                return None;
            }
            Some(images::Source::Local(attachments::resolve_link(&self.shared.notes_dir, note, target)?))
        };
        src
    }

    /// A picture, if it's loaded. Starts loading it otherwise; the preview
    /// and the file list are refreshed when it's ready.
    fn picture_of(self: &Rc<Self>, src: images::Source) -> Option<slint::Image> {
        let mtime = match &src {
            images::Source::Local(p) => Some(std::fs::metadata(p).and_then(|m| m.modified()).ok()?),
            images::Source::Web(_) => None,
        };
        let key = (src.clone(), mtime);
        if let Some(p) = self.pictures.borrow().get(&key) {
            return match p {
                Picture::Ready(img) => Some(img.clone()),
                Picture::Loading | Picture::Failed => None,
            };
        }
        self.pictures.borrow_mut().insert(key.clone(), Picture::Loading);
        let cache_dir = self.shared.data_dir.join("cache").join("pictures");
        let weak = self.ui.clone();
        let _ = std::thread::Builder::new().name("diari-picture".into()).spawn(move || {
            let r = images::load(&key.0, &cache_dir);
            if let Err(e) = &r {
                log::warn!("picture {:?}: {e}", key.0);
            }
            let _ = weak.upgrade_in_event_loop(move |ui| {
                with_app(|a| {
                    let p = match r {
                        Ok(buf) => Picture::Ready(slint::Image::from_rgba8(buf)),
                        Err(_) => Picture::Failed,
                    };
                    a.pictures.borrow_mut().insert(key, p);
                    if ui.get_preview() {
                        a.update_preview();
                    }
                    if ui.get_show_files() {
                        a.fill_files();
                    }
                })
            });
        });
        None
    }

    /// A callout's title was tapped in the preview: fold or unfold it.
    fn toggle_callout(self: &Rc<Self>, pos: usize) {
        {
            let mut t = self.callouts_toggled.borrow_mut();
            if !t.1.remove(&pos) {
                t.1.insert(pos);
            }
        }
        self.update_preview();
    }

    /// A checkbox in the preview was tapped: flip `[ ]` / `[x]` at `pos`.
    fn toggle_task(self: &Rc<Self>, pos: usize) {
        let ui = self.ui();
        let mut text = ui.get_editor_text().to_string();
        let new = match text.get(pos..pos + 3) {
            Some("[ ]") => "[x]",
            Some("[x]" | "[X]") => "[ ]",
            _ => return,
        };
        text.replace_range(pos..pos + 3, new);
        self.set_text(&text);
        self.mark_edited();
        self.update_preview();
    }

    fn load_settings_into_ui(&self) {
        let ui = self.ui();
        let cfg = self.shared.config.lock().unwrap().clone();
        ui.set_cfg_remote(cfg.remote_url.into());
        ui.set_cfg_branch(cfg.branch.into());
        ui.set_cfg_author_name(cfg.author_name.into());
        ui.set_cfg_author_email(cfg.author_email.into());
        ui.set_cfg_device(cfg.device_name.into());
        ui.set_cfg_notes_dir(self.shared.notes_dir.display().to_string().into());
        ui.set_cfg_editor_font(cfg.editor_font.clone().into());
        ui.set_cfg_editor_font_size(cfg.editor_font_size.to_string().into());
        ui.set_cfg_advanced(cfg.advanced);
        ui.set_cfg_voice_language(cfg.voice_language.clone().into());
        ui.set_cfg_theme(theme_index(&cfg.theme));
        let keys = self.shared.keys.lock().unwrap();
        ui.set_public_key(keys.public_openssh.clone().into());
        ui.set_key_fingerprint(keys.fingerprint.clone().into());
    }

    fn save_settings(self: &Rc<Self>) {
        let ui = self.ui();
        let mut cfg = self.shared.config.lock().unwrap();
        cfg.remote_url = ui.get_cfg_remote().trim().to_string();
        cfg.branch = ui.get_cfg_branch().trim().to_string();
        if cfg.branch.is_empty() {
            cfg.branch = "main".into();
        }
        cfg.author_name = ui.get_cfg_author_name().trim().to_string();
        cfg.author_email = ui.get_cfg_author_email().trim().to_string();
        cfg.device_name = ui.get_cfg_device().trim().to_string();
        cfg.editor_font = ui.get_cfg_editor_font().trim().to_string();
        cfg.editor_font_size = ui
            .get_cfg_editor_font_size()
            .trim()
            .parse()
            .map(|n: u32| n.clamp(*config::FONT_SIZES.start(), *config::FONT_SIZES.end()))
            .unwrap_or(config::DEFAULT_FONT_SIZE);
        cfg.advanced = ui.get_cfg_advanced();
        cfg.theme = match ui.get_cfg_theme() {
            1 => "light",
            2 => "dark",
            _ => "auto",
        }
        .into();
        cfg.voice_language = match ui.get_cfg_voice_language().trim() {
            "" => "ca".into(),
            l => l.to_lowercase(),
        };
        apply_font(&ui, &cfg);
        let hide_config = !cfg.advanced
            && self.editor.borrow().path.as_deref().is_some_and(calendar::is_config);
        let mut restart_needed = false;
        if ui.get_desktop() {
            let dir = PathBuf::from(ui.get_cfg_notes_dir().trim());
            if !dir.as_os_str().is_empty() && dir != self.shared.notes_dir {
                cfg.notes_dir = Some(dir);
                restart_needed = true;
            }
        }
        let res = cfg.save(&self.shared.data_dir);
        drop(cfg);
        match res {
            Ok(()) => {
                ui.set_show_settings(false);
                if hide_config {
                    self.save_now();
                    self.close_editor();
                }
                self.refresh_list();
                if restart_needed {
                    self.show_message("Notes folder changed: restart diari to use it.", 8);
                }
                self.engine.request();
            }
            Err(e) => self.show_message(format!("Could not save settings: {e}"), 8),
        }
    }

    fn on_sync_started(&self) {
        let ui = self.ui();
        ui.set_sync_state(1);
        ui.set_sync_text("Syncing…".into());
    }

    fn on_sync_done(self: &Rc<Self>, report: Report) {
        if self.pending_share.borrow().is_some() {
            let weak = Rc::downgrade(self);
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(a) = weak.upgrade() {
                    a.finish_pending_share();
                }
            });
        }
        if self.open_today_after_sync.replace(false) && self.editor.borrow().path.is_none() {
            // Run after this handler so the list reflects what sync pulled in.
            let weak = Rc::downgrade(self);
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(a) = weak.upgrade() {
                    a.open_today();
                }
            });
        }
        let ui = self.ui();
        let now = chrono::Local::now().format("%H:%M").to_string();
        let local_only = self.shared.config.lock().unwrap().remote_url.trim().is_empty();
        match report {
            Ok(out) => {
                if !out.conflicts.is_empty() {
                    ui.set_sync_state(3);
                    ui.set_sync_text(format!("{} conflict(s) · {now}", out.conflicts.len()).into());
                    self.show_message(
                        format!("Conflicting edits were kept side by side: {}", out.conflicts.join(", ")),
                        15,
                    );
                } else if local_only {
                    ui.set_sync_state(4);
                    ui.set_sync_text("Local only".into());
                } else {
                    ui.set_sync_state(0);
                    ui.set_sync_text(format!("Synced {now}").into());
                }
                if out.workdir_changed {
                    self.reload_after_sync();
                }
            }
            Err(e) => {
                ui.set_sync_state(2);
                ui.set_sync_text("Sync error".into());
                self.show_message(format!("Sync failed: {e}"), 15);
            }
        }
    }

    /// Files may have changed on disk: refresh the list and the open note.
    fn reload_after_sync(self: &Rc<Self>) {
        self.all_tags.borrow_mut().take();
        self.adopt_strays();
        self.refresh_list();
        // Another device may have added links to the open note.
        self.update_backlinks();
        let ui = self.ui();
        let path = self.editor.borrow().path.clone();
        let Some(path) = path else { return };
        if ui.get_dirty() {
            return; // unsaved edits win; they'll be committed next sync
        }
        match notes::read(&self.shared.notes_dir, &path) {
            Ok(text) => {
                if text != self.editor.borrow().saved {
                    self.editor.borrow_mut().saved = text.clone();
                    self.set_text(&text);
                    if ui.get_preview() {
                        self.update_preview();
                    }
                }
            }
            Err(_) => {
                self.close_editor();
                self.show_message(format!("{path} was removed on another device"), 6);
            }
        }
    }
}

/// Run the app. `notes_dir` resolves the notes folder from the loaded config.
pub fn run(
    data_dir: PathBuf,
    notes_dir: impl FnOnce(&Config) -> PathBuf,
    desktop: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(&data_dir)?;
    let cfg = Config::load(&data_dir);
    let notes_dir = notes_dir(&cfg);
    std::fs::create_dir_all(&notes_dir)?;
    highlight::warm_up();
    log::info!("data dir {}, notes dir {}", data_dir.display(), notes_dir.display());
    let keys = Keys::load_or_generate(&data_dir, &format!("diari@{}", cfg.device_name))?;

    let shared = Arc::new(Shared {
        known_hosts: KnownHosts::load(&data_dir),
        data_dir,
        notes_dir,
        config: Mutex::new(cfg),
        keys: Mutex::new(keys),
        fs_lock: Mutex::new(()),
    });

    let ui = AppWindow::new()?;
    #[cfg(target_os = "macos")]
    let _ = slint::invoke_from_event_loop(macos::set_dock_icon);
    ui.set_desktop(desktop);
    ui.set_help_text(include_str!("../ui/markdown-help.md").into());
    ui.set_default_font(default_mono_font().into());
    apply_font(&ui, &shared.config.lock().unwrap());

    let weak_start = ui.as_weak();
    let weak_done = ui.as_weak();
    let engine = SyncEngine::start(
        shared.clone(),
        move || {
            let _ = weak_start.upgrade_in_event_loop(|_| with_app(|a| a.on_sync_started()));
        },
        move |report| {
            let _ = weak_done.upgrade_in_event_loop(move |_| with_app(|a| a.on_sync_done(report)));
        },
    );

    let app = Rc::new(App {
        ui: ui.as_weak(),
        shared,
        engine,
        editor: RefCell::default(),
        history: RefCell::default(),
        open_today_after_sync: Cell::new(false),
        check_gen: Cell::new(0),
        voice: RefCell::new(Voice::Idle),
        voice_timer: Timer::default(),
        pending_photo: RefCell::default(),
        pictures: RefCell::default(),
        link_query: Cell::new(None),
        tag_query: Cell::new(false),
        all_tags: RefCell::new(None),
        migration_later: Cell::new(false),
        cursor_request: Cell::new(0),
        callouts_toggled: RefCell::default(),
        pending_share: RefCell::default(),
        save_timer: Timer::default(),
        sync_timer: Timer::default(),
        message_timer: Timer::default(),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    ui.on_open_note(|p| with_app(|a| a.open(&p)));
    ui.on_command_edited(|t| with_app(|a| a.command_edited(&t)));
    ui.on_run_command(|t| with_app(|a| a.run_command(&t)));
    ui.on_select_workspace(|f| with_app(|a| a.select_workspace(&f)));
    ui.on_new_workspace(|n| with_app(|a| a.new_workspace(&n)));
    ui.on_migrate(|| with_app(|a| a.migrate()));
    ui.on_migrate_later(|| {
        with_app(|a| {
            a.migration_later.set(true);
            a.refresh_workspaces();
        })
    });
    ui.on_open_link(|t| with_app(|a| a.open_link(&t)));
    ui.on_open_files(|| with_app(|a| a.open_files()));
    ui.on_close_files(|| with_app(|a| a.close_files()));
    ui.on_check_config(|| with_app(|a| a.check_config()));
    ui.on_link_typed(|t, c, p| with_app(|a| a.link_typed(&t, c.max(0) as usize, &p)));
    ui.on_pick_link(|n| with_app(|a| a.pick_link(&n)));
    ui.on_toggle_task(|pos| with_app(|a| a.toggle_task(pos.max(0) as usize)));
    ui.on_toggle_callout(|pos| with_app(|a| a.toggle_callout(pos.max(0) as usize)));
    ui.on_voice_record(|into_note| with_app(|a| a.voice_record(into_note)));
    ui.on_take_photo(|into_note| with_app(|a| a.take_photo(into_note)));
    ui.on_back_pressed(|wide| {
        let mut handled = false;
        with_app(|a| handled = a.back_pressed(wide));
        handled
    });
    ui.on_voice_stop(|| with_app(|a| a.voice_stop()));
    ui.on_voice_cancel(|| with_app(|a| a.voice_cancel()));
    ui.on_voice_download(|| with_app(|a| a.voice_download()));
    ui.on_close_check(|| with_app(|a| a.close_check()));
    ui.on_open_file(|n| with_app(|a| a.open_attachment(&n)));
    ui.on_send_note(|| with_app(|a| a.send_note()));
    ui.on_delete_file(|n| with_app(|a| a.delete_attachment(&n)));
    ui.on_quick_add(|t| {
        with_app(|a| {
            a.quick_add(&t);
        })
    });
    ui.on_rename_note(|name| {
        with_app(|a| {
            a.save_now();
            let Some(old) = a.editor.borrow().path.clone() else { return };
            let res = {
                let _g = a.shared.fs_lock.lock().unwrap();
                notes::rename(&a.shared.notes_dir, &old, &name)
            };
            match res {
                Ok(new) => {
                    // Point [[old]] links in other notes at the new name.
                    let relinked = {
                        let _g = a.shared.fs_lock.lock().unwrap();
                        links::rename(&a.shared.notes_dir, &old, &new)
                    };
                    match relinked {
                        Ok(changed) if !changed.is_empty() => {
                            if changed.contains(&new) {
                                if let Ok(t) = notes::read(&a.shared.notes_dir, &new) {
                                    a.editor.borrow_mut().saved = t.clone();
                                    a.set_text(&t);
                                }
                            }
                            let n = changed.len();
                            a.show_message(format!("Updated the links in {n} note{}", if n == 1 { "" } else { "s" }), 4);
                        }
                        Ok(_) => {}
                        Err(e) => a.show_message(format!("Renamed, but could not update links: {e}"), 8),
                    }
                    a.editor.borrow_mut().path = Some(new.clone());
                    a.update_backlinks();
                    a.ui().set_current_is_config(calendar::is_config(&new));
                    a.ui().set_current_path(new.into());
                    a.close_history();
                    a.close_files();
                    a.close_check();
                    a.refresh_list();
                    a.engine.request();
                }
                Err(e) => {
                    a.ui().set_current_path(SharedString::new());
                    a.ui().set_current_path(old.into()); // reset the name field
                    a.show_message(format!("Could not rename: {e}"), 6);
                }
            }
        })
    });
    ui.on_delete_note(|| {
        with_app(|a| {
            let Some(path) = a.editor.borrow().path.clone() else { return };
            a.save_timer.stop();
            let res = {
                let _g = a.shared.fs_lock.lock().unwrap();
                notes::delete(&a.shared.notes_dir, &path)
            };
            match res {
                Ok(()) => {
                    a.close_editor();
                    a.refresh_list();
                    a.engine.request();
                }
                Err(e) => a.show_message(format!("Could not delete: {e}"), 6),
            }
        })
    });
    richedit::install(&ui);
    ui.on_text_edited(|_| with_app(|a| a.mark_edited()));
    ui.on_preview_toggled(|| {
        with_app(|a| {
            let ui = a.ui();
            let on = !ui.get_preview();
            if on {
                a.save_now();
                a.update_preview();
            }
            ui.set_preview(on);
        })
    });
    ui.on_open_history(|| with_app(|a| a.open_history()));
    ui.on_select_version(|id| with_app(|a| a.select_version(&id)));
    ui.on_restore_version(|| with_app(|a| a.restore_version()));
    ui.on_close_history(|| with_app(|a| a.close_history()));
    ui.on_back(|| {
        with_app(|a| {
            a.save_now();
            a.close_editor();
            a.refresh_list();
        })
    });
    ui.on_sync_now(|| {
        with_app(|a| {
            a.save_now();
            a.engine.request();
        })
    });
    ui.on_open_settings(|| {
        with_app(|a| {
            a.load_settings_into_ui();
            a.ui().set_show_settings(true);
        })
    });
    ui.on_save_settings(|| with_app(|a| a.save_settings()));
    ui.on_regenerate_key(|| {
        with_app(|a| {
            let device = a.shared.config.lock().unwrap().device_name.clone();
            match Keys::generate(&a.shared.data_dir, &format!("diari@{device}")) {
                Ok(k) => {
                    *a.shared.keys.lock().unwrap() = k;
                    a.load_settings_into_ui();
                }
                Err(e) => a.show_message(format!("Could not generate key: {e}"), 8),
            }
        })
    });

    app.adopt_strays();
    app.refresh_list();
    match LAUNCH.lock().unwrap().take() {
        Some(Launch::Share { text, files }) => app.receive_share(text, files),
        Some(Launch::QuickAdd) => app.show_quick_add(""),
        None => app.open_today_at_launch(),
    }
    app.engine.request(); // initial sync

    #[cfg(not(target_os = "android"))]
    watch_file_drops(&ui);

    ui.run()?;

    app.save_now();
    APP.with(|a| *a.borrow_mut() = None);
    Ok(())
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: slint::android::AndroidApp) {
    use slint::android::android_activity::{MainEvent, PollEvent};

    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("diari"),
    );
    let data_dir = app
        .internal_data_path()
        .unwrap_or_else(|| PathBuf::from("/data/local/tmp/diari"));
    // Shared files are copied here first, then moved into the note's
    // attachment folder once the first sync is done.
    let staging = data_dir.join("incoming");
    let _ = std::fs::remove_dir_all(&staging);
    if let Some(launch) = android::launch_request(&app, &staging) {
        set_launch(launch);
    }
    android::set_app(&app);
    android::register_quick_add_shortcut(&app);

    let app_for_events = app.clone();
    slint::android::init_with_event_listener(app, move |event| match event {
        PollEvent::Main(MainEvent::Resume { .. }) => on_resume(),
        PollEvent::Main(MainEvent::Pause) | PollEvent::Main(MainEvent::SaveState { .. }) => flush(),
        // Leaving diari ends this activity: edits are already saved (Pause) and
        // a sync is queued; the next launch starts fresh with its own intent.
        PollEvent::Main(MainEvent::Stop) => {
            request_sync();
            // Opening a link or file from diari comes back to the note.
            if !android::take_opening_other_app() {
                android::finish(&app_for_events);
            }
        }
        _ => {}
    })
    .expect("init Slint Android backend");

    let notes = data_dir.join("notes");
    if let Err(e) = run(data_dir, move |_| notes, false) {
        log::error!("diari exited with error: {e}");
    }
}
