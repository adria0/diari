//! The command box at the top of the note list: Enter or ">" runs what's
//! typed, typing reports each change, and `?`'s list closes.

use diari::AppWindow;
use i_slint_backend_testing::ElementHandle;
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};
use std::cell::RefCell;
use std::rc::Rc;

fn click(ui: &AppWindow, label: &str) {
    let el = ElementHandle::find_by_accessible_label(ui, label).next().unwrap_or_else(|| panic!("no {label:?}"));
    let (p, s) = (el.absolute_position(), el.size());
    let position = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
}

fn type_str(ui: &AppWindow, s: &str) {
    for c in s.chars() {
        let t: slint::SharedString = c.to_string().into();
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

#[test]
fn command_box_runs_and_reports() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1200., 800.));
    ui.show().unwrap();
    let edits = Rc::new(RefCell::new(Vec::<String>::new()));
    let runs = Rc::new(RefCell::new(Vec::<String>::new()));
    let e = edits.clone();
    ui.on_command_edited(move |t| e.borrow_mut().push(t.into()));
    let r = runs.clone();
    ui.on_run_command(move |t| r.borrow_mut().push(t.into()));

    // The old boxes are gone.
    assert!(ElementHandle::find_by_accessible_label(&ui, "Create").next().is_none());

    // Type into the box (it's left of the Run button), then Enter.
    let run = ElementHandle::find_by_accessible_label(&ui, "Run").next().unwrap();
    let (p, s) = (run.absolute_position(), run.size());
    let position = LogicalPosition::new(p.x - 60., p.y + s.height / 2.);
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    type_str(&ui, ":n A");
    assert_eq!(edits.borrow().last().map(String::as_str), Some(":n A"));
    type_str(&ui, "\n");
    assert_eq!(*runs.borrow(), vec![":n A".to_string()]);

    // The button runs it too.
    ui.set_command("?".into());
    click(&ui, "Run");
    assert_eq!(runs.borrow().last().map(String::as_str), Some("?"));

    // What `?` shows, and Close.
    ui.set_command_help(":n Name — a new note".into());
    click(&ui, "Close");
    assert_eq!(ui.get_command_help(), "");
}
