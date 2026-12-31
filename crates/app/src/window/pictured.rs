//! Pictures of a window as the system shows it, for looking at the glass: the driver's own have only what GPUI draws.
//!
//! An app may take pictures of its own windows without being allowed to record the screen. So with `CASTERM_BEHIND` naming
//! a picture, that is shown in a window of ours behind each one, and the glass has something to show. ⌃⌥⌘P then writes
//! what both look like together to `picture.png` in Casterm's home.

#![expect(deprecated, reason = "what replaces the function that takes them wants to be allowed to record the screen")]

use std::ptr;

use casterm_proto::paths;
use gpui_kit::{App, KeyBinding, Window, actions};
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSImageScaling, NSImageView, NSView, NSWindow,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_foundation::{CFArray, CGRect};
use objc2_core_graphics::{CGWindowImageOption, CGWindowListCreateImageFromArray};
use objc2_foundation::{NSDictionary, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

actions!(pictured, [TakePicture]);

/// How far the picture behind a window reaches beyond it.
const BEYOND: f64 = 40.0;

pub fn bind(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-alt-cmd-p", TakePicture, None)]);
    // Deferred, as the window that has the keys cannot be reached before it is done with them.
    cx.on_action(|_: &TakePicture, cx| {
        cx.defer(|cx| {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| take(window));
            }
        });
    });
}

fn of(window: &Window) -> Option<Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
    // SAFETY: The handle is that of the window's own view, which lives as long as the window.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
}

/// Shows a picture behind a window, which goes along with it.
pub fn show_behind(window: &Window) {
    let (Some(own), Some(main)) = (of(window), MainThreadMarker::new()) else { return };
    let Some(path) = std::env::var_os("CASTERM_BEHIND") else { return };
    let path = NSString::from_str(&path.to_string_lossy());
    let Some(image) = NSImage::initWithContentsOfFile(NSImage::alloc(), &path) else { return };
    let mut frame = own.frame();
    frame.origin.x -= BEYOND;
    frame.origin.y -= BEYOND;
    frame.size.width += 2.0 * BEYOND;
    frame.size.height += 2.0 * BEYOND;
    let (style, kept) = (NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered);
    // SAFETY: It is not released as it is closed, since it is held here.
    let behind = unsafe {
        let behind =
            NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(main), frame, style, kept, false);
        behind.setReleasedWhenClosed(false);
        behind
    };
    let view = NSImageView::imageViewWithImage(&image, main);
    view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
    behind.setContentView(Some(&view));
    // SAFETY: Neither window is the other's yet.
    unsafe { own.addChildWindow_ordered(&behind, NSWindowOrderingMode::Below) };
}

fn take(window: &Window) {
    let Some(own) = of(window) else { return };
    let mut windows: Vec<isize> = own.childWindows().iter().flatten().map(|it| it.windowNumber()).collect();
    windows.push(own.windowNumber());
    // From the front to the back.
    windows.reverse();
    let mut numbers: Vec<*const std::ffi::c_void> = windows.iter().map(|it| ptr::without_provenance(*it as usize)).collect();
    // SAFETY: The array holds the numbers themselves, as the function wants them, so there is nothing to keep.
    let image = unsafe {
        let numbers = CFArray::new(None, numbers.as_mut_ptr(), numbers.len() as isize, ptr::null());
        let all = CGRect { origin: objc2_core_foundation::CGPoint { x: f64::INFINITY, y: f64::INFINITY }, ..CGRect::default() };
        let Some(numbers) = numbers else { return };
        CGWindowListCreateImageFromArray(all, &numbers, CGWindowImageOption::BoundsIgnoreFraming)
    };
    let Some(image) = image else { return eprintln!("the system gives no picture of the window") };
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    // SAFETY: A PNG needs no properties.
    let png = unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
    if let Some(png) = png
        && let Err(error) = paths::write(&paths::home().join("picture.png"), png.to_vec())
    {
        eprintln!("the picture is not saved: {error}");
    }
}
