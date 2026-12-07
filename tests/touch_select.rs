//! Selecting text with a finger in the styled editor (Android): a long
//! press selects a word, dragging on extends it, handles change it, and a
//! bar offers Cut / Copy / Paste. Uses the testing backend's fixed font
//! (every byte one font-size wide) and touch events.

use diari::{AppWindow, EditorFont};
use i_slint_backend_testing::{ElementHandle, ElementQuery};
use i_slint_core::input::TouchPhase;
use i_slint_core::platform::InternalEvent;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition};
use std::time::Duration;

fn setup(text: &str) -> AppWindow {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    diari::richedit::install(&ui);
    let font = ui.global::<EditorFont>();
    font.set_family("FixedTestFont".into());
    font.set_size(10.);
    ui.window().set_size(slint::LogicalSize::new(1200., 800.));
    ui.show().unwrap();
    ui.set_current_path("n.md".into());
    ui.set_editor_text(text.into());
    ui
}

fn touch(ui: &AppWindow, at: LogicalPosition, phase: TouchPhase) {
    ui.window().dispatch_event(WindowEvent::internal(InternalEvent::Touch {
        id: 0,
        position: i_slint_core::lengths::logical_point_from_api(at),
        phase,
        event_time: None,
        history: Default::default(),
    }));
}

fn wait(ms: u64) {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(ms));
    slint::platform::update_timers_and_animations();
}

fn type_str(ui: &AppWindow, s: &str) {
    for c in s.chars() {
        let t: slint::SharedString = c.to_string().into();
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

/// The top left of the first row of text.
fn origin(ui: &AppWindow) -> LogicalPosition {
    ElementQuery::from_root(ui)
        .match_type_name("RunText")
        .find_all()
        .into_iter()
        .map(|e| e.absolute_position())
        .min_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap())
        .unwrap()
}

/// Column `col` of the first row (10px columns).
fn col(ui: &AppWindow, col: f32) -> LogicalPosition {
    let o = origin(ui);
    LogicalPosition::new(o.x + col * 10., o.y + 5.)
}

fn long_press(ui: &AppWindow, at: LogicalPosition) {
    touch(ui, at, TouchPhase::Started);
    wait(700);
}

/// The selection handles, left to right.
fn handles(ui: &AppWindow) -> Vec<ElementHandle> {
    let mut v = ElementQuery::from_root(ui).match_type_name("SelHandle").find_all();
    v.sort_by(|a, b| a.absolute_position().x.partial_cmp(&b.absolute_position().x).unwrap());
    v
}

fn centre(e: &ElementHandle) -> LogicalPosition {
    let (p, s) = (e.absolute_position(), e.size());
    LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.)
}

fn has(ui: &AppWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label).next().is_some()
}

#[test]
fn long_press_selects_a_word_with_handles_and_a_bar() {
    let ui = setup("aaa bbb ccc ddd");
    let at = col(&ui, 5.5);
    long_press(&ui, at);
    // While the finger is down: handles, but no bar yet.
    assert_eq!(handles(&ui).len(), 2);
    assert!(!has(&ui, "Copy"));
    touch(&ui, at, TouchPhase::Ended);
    assert!(has(&ui, "Cut") && has(&ui, "Copy") && has(&ui, "Paste") && has(&ui, "Select all"));
    type_str(&ui, "X");
    assert_eq!(ui.get_editor_text(), "aaa X ccc ddd");
    assert!(handles(&ui).is_empty(), "handles stayed after typing");
}

#[test]
fn dragging_after_a_long_press_extends_the_selection() {
    let ui = setup("aaa bbb ccc ddd");
    long_press(&ui, col(&ui, 5.5));
    touch(&ui, col(&ui, 9.), TouchPhase::Moved);
    touch(&ui, col(&ui, 11.), TouchPhase::Moved);
    touch(&ui, col(&ui, 11.), TouchPhase::Ended);
    type_str(&ui, "X");
    assert_eq!(ui.get_editor_text(), "aaa X ddd");
}

#[test]
fn dragging_back_after_a_long_press_extends_the_selection() {
    let ui = setup("aaa bbb ccc ddd");
    long_press(&ui, col(&ui, 9.5));
    touch(&ui, col(&ui, 5.), TouchPhase::Moved);
    touch(&ui, col(&ui, 4.), TouchPhase::Moved);
    touch(&ui, col(&ui, 4.), TouchPhase::Ended);
    type_str(&ui, "X");
    assert_eq!(ui.get_editor_text(), "aaa X ddd");
}

#[test]
fn handles_move_their_end() {
    let ui = setup("aaa bbb ccc ddd");
    let at = col(&ui, 5.5);
    long_press(&ui, at);
    touch(&ui, at, TouchPhase::Ended);

    // The end handle, 4 columns right: "bbb ccc".
    let end = centre(&handles(&ui)[1]);
    touch(&ui, end, TouchPhase::Started);
    touch(&ui, LogicalPosition::new(end.x + 20., end.y), TouchPhase::Moved);
    touch(&ui, LogicalPosition::new(end.x + 40., end.y), TouchPhase::Moved);
    assert!(!has(&ui, "Copy"), "the bar shows while dragging");
    touch(&ui, LogicalPosition::new(end.x + 40., end.y), TouchPhase::Ended);
    assert!(has(&ui, "Copy"));

    // The start handle, 4 columns left: "aaa bbb ccc".
    let start = centre(&handles(&ui)[0]);
    touch(&ui, start, TouchPhase::Started);
    touch(&ui, LogicalPosition::new(start.x - 40., start.y), TouchPhase::Moved);
    touch(&ui, LogicalPosition::new(start.x - 40., start.y), TouchPhase::Ended);

    type_str(&ui, "X");
    assert_eq!(ui.get_editor_text(), "X ddd");
}

#[test]
fn bar_cuts_and_selects_all() {
    let ui = setup("aaa bbb ccc ddd");
    let at = col(&ui, 5.5);
    long_press(&ui, at);
    touch(&ui, at, TouchPhase::Ended);
    let tap = |label: &str| {
        let p = centre(&ElementHandle::find_by_accessible_label(&ui, label).next().unwrap());
        touch(&ui, p, TouchPhase::Started);
        touch(&ui, p, TouchPhase::Ended);
    };
    tap("Select all");
    assert_eq!(handles(&ui).len(), 2);
    tap("Cut");
    assert_eq!(ui.get_editor_text(), "");
    assert!(!has(&ui, "Copy") && handles(&ui).is_empty());
}

#[test]
fn a_tap_ends_a_touch_selection() {
    let ui = setup("aaa bbb ccc ddd");
    let at = col(&ui, 5.5);
    long_press(&ui, at);
    touch(&ui, at, TouchPhase::Ended);
    let away = col(&ui, 13.);
    touch(&ui, away, TouchPhase::Started);
    touch(&ui, away, TouchPhase::Ended);
    assert!(handles(&ui).is_empty() && !has(&ui, "Copy"));
    type_str(&ui, "X");
    assert_eq!(ui.get_editor_text(), "aaa bbb ccc dXdd");
}
