//! Places on all screens together. GPUI says where a window is on its own display, and not where that one is.

use gpui_kit::*;

/// Where a place in a window is, from the top left of the first display.
pub fn spot(window: &Window, at: Point<Pixels>, cx: &App) -> Point<Pixels> {
    window.display(cx).map(|display| corner(&*display)).unwrap_or_default() + window.bounds().origin + at
}

/// The place in a window that a spot is, if the window has it.
pub fn within(window: &Window, at: Point<Pixels>, cx: &App) -> Option<Point<Pixels>> {
    let at = at - spot(window, Point::default(), cx);
    Bounds::new(Point::default(), window.viewport_size()).contains(&at).then_some(at)
}

/// The display that has a spot, and where that is on it.
pub fn display_at(at: Point<Pixels>, cx: &App) -> Option<(DisplayId, Point<Pixels>)> {
    cx.displays().iter().find_map(|display| {
        let at = at - corner(&**display);
        Bounds::new(Point::default(), display.bounds().size).contains(&at).then(|| (display.id(), at))
    })
}

/// Where a display begins among all of them.
#[cfg(all(target_os = "macos", not(test)))]
fn corner(display: &dyn PlatformDisplay) -> Point<Pixels> {
    let bounds = objc2_core_graphics::CGDisplayBounds(u64::from(display.id()) as u32);
    point(px(bounds.origin.x as f32), px(bounds.origin.y as f32))
}

/// Elsewhere a window says where it is among all of them itself, and a test has one display.
#[cfg(any(not(target_os = "macos"), test))]
fn corner(_: &dyn PlatformDisplay) -> Point<Pixels> {
    Point::default()
}
