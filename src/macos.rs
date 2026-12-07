//! macOS-only bits.

use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::NSData;

/// Sets the Dock icon. macOS has no per-window icons, so Slint's
/// `Window.icon` is ignored there, and a binary run outside an `.app`
/// bundle gets the generic one. Call on the main thread once the event
/// loop runs (winit creates NSApp).
pub fn set_dock_icon() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(include_bytes!("../icons/diari-256.png"));
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        log::warn!("could not decode the Dock icon");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

/// Shows the macOS share menu (Mail, Messages, Notes, AirDrop…) for `text`,
/// under the top-right corner of the window, where the note's menu button is.
pub fn share_text(text: &str) -> Result<(), String> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSSharingServicePicker;
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString};

    let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    let window = app.keyWindow().or_else(|| app.mainWindow()).ok_or("no window")?;
    let view = window.contentView().ok_or("no window")?;
    let item: Retained<AnyObject> = NSString::from_str(text).into();
    let items = NSArray::from_retained_slice(&[item]);
    let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    let b = view.bounds();
    // A small rect at the top right; the menu opens below it.
    let (y, edge) = if view.isFlipped() {
        (b.origin.y + 12.0, NSRectEdge::MaxY)
    } else {
        (b.origin.y + b.size.height - 52.0, NSRectEdge::MinY)
    };
    let rect = NSRect::new(NSPoint::new(b.origin.x + b.size.width - 52.0, y), NSSize::new(40.0, 40.0));
    picker.showRelativeToRect_ofView_preferredEdge(rect, &view, edge);
    Ok(())
}
