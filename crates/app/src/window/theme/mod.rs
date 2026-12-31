//! What the window wears: a theme, how much shows through its glass, and all that follows from the two.

mod color;
mod file;
mod ground;
mod tones;

use std::rc::Rc;

use casterm_proto::terminal::Colors;
use casterm_proto::{Request, paths};
use gpui_kit::component::{Theme as KitTheme, ThemeConfig};
use gpui_kit::*;

#[cfg(all(target_os = "macos", not(test)))]
pub use self::color::byte;
pub use self::color::{Color, to_light};
pub use self::file::{Mode, Theme, Themes, make};
pub use self::ground::{ActiveTones, Ground};
pub use self::tones::{Backdrop, Lamp, Look, Plate, Tones, island};
use super::config::{Appearance, Config};
use super::glass::tone::STANDARD;
use super::hub::request;

/// The themes there are, as the folder of the user's own was read last.
struct Known(Themes);

impl Global for Known {}

/// What the daemon was told of the colors last.
#[derive(PartialEq)]
struct Told(Vec<Request>);

impl Global for Told {}

/// The hue of the session the user is in, which some themes give to the glass.
#[derive(Default)]
struct Hue(Option<f64>);

impl Global for Hue {}

/// The colors programs in terminals can ask for.
pub fn terminal_colors(cx: &App) -> &Colors {
    &cx.look().terminal
}

/// Does something whenever another theme is put on, for a view that keeps colors.
pub fn on_change<T: 'static>(cx: &mut Context<T>, act: impl FnMut(&mut T, &mut Context<T>) + 'static) -> Subscription {
    cx.observe_global::<Look>(act)
}

pub fn known(cx: &App) -> &Themes {
    &cx.global::<Known>().0
}

/// Reads the themes there are, and answers with what is wrong with files that are none.
pub fn read(cx: &mut App) -> Vec<String> {
    let themes = Themes::read(&paths::themes());
    let faults = themes.faults.clone();
    cx.set_global(Known(themes));
    faults
}

/// The theme that is configured, for the light or the dark the window should have.
pub fn chosen<'a>(config: &Config, window: Option<&Window>, cx: &'a App) -> &'a Theme {
    let system = window.map_or_else(|| cx.window_appearance(), |window| window.appearance());
    let dark = match config.window.appearance {
        Appearance::Dark => true,
        Appearance::Light => false,
        Appearance::System => matches!(system, WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    let usual = super::config::Window::default();
    let (name, usual) =
        if dark { (&config.window.theme, &usual.theme) } else { (&config.window.light_theme, &usual.light_theme) };
    let themes = known(cx);
    themes.find(name).or_else(|| themes.find(usual)).unwrap_or(&themes.all[0])
}

/// Puts the configured theme on.
pub fn apply(config: &Config, window: Option<&Window>, cx: &mut App) {
    let through = f64::from(config.window.transparency.min(100)) / 100.0;
    let hue = hue(cx);
    let look = Look::of(chosen(config, window, cx), through, hue);
    let kit: ThemeConfig = match serde_json::from_value(look.of_kit(&config.window)) {
        Ok(theme) => theme,
        Err(error) => return eprintln!("the theme {} is broken: {error}", look.theme.id),
    };
    cx.set_global(look);
    KitTheme::update(cx, |current| current.apply_config(&Rc::new(kit)));
    tell_daemon(cx);
}

/// Tells the daemon the colors that programs ask for and that the page of remote control has, if they are others.
fn tell_daemon(cx: &mut App) {
    let config = cx.global::<Config>().window.clone();
    let page = |name: &str, usual: &str| {
        let themes = known(cx);
        let theme = themes.find(name).or_else(|| themes.find(usual)).unwrap_or(&themes.all[0]);
        Look::of(theme, STANDARD, None).of_page()
    };
    let usual = super::config::Window::default();
    let (dark, light) = (page(&config.theme, &usual.theme), page(&config.light_theme, &usual.light_theme));
    let told = Told(vec![Request::Colors(terminal_colors(cx).clone()), Request::Page { dark, light }]);
    if cx.try_global::<Told>() != Some(&told) {
        cx.set_global(told);
        tell_again(cx);
    }
}

/// Tells a daemon that knows nothing yet.
pub fn tell_again(cx: &mut App) {
    let told = cx.try_global::<Told>().map(|told| told.0.clone()).unwrap_or_default();
    told.into_iter().for_each(|colors| request(colors, cx));
}

/// The hue of the session the user is in.
pub fn hue(cx: &App) -> Option<f64> {
    cx.try_global::<Hue>().and_then(|hue| hue.0)
}

/// Has the glass take the hue of the session the user is in, where the theme gives it that.
pub fn take_hue(hue: Option<f64>, window: &Window, cx: &mut App) {
    if self::hue(cx) != hue {
        cx.set_global(Hue(hue));
        if cx.look().theme.takes_hue() {
            apply(&cx.global::<Config>().clone(), Some(window), cx);
        }
    }
}
