//! The windows: tabs on top, panes as tiles, and sidebars beside them.

mod above;
pub mod agents;
mod carry;
pub mod closing;
pub mod commands;
pub mod config;
mod files;
mod flight;
pub mod glass;
pub mod hub;
pub mod island;
mod kept;
pub mod light;
pub mod marks;
mod menus;
pub mod motion;
#[cfg(all(feature = "driver", target_os = "macos"))]
mod pictured;
mod places;
mod screens;
mod sessions;
mod sidebar;
pub mod text_scale;
pub mod theme;
pub mod tiles;
mod top;
pub mod windows;
mod workspace;

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use casterm_proto::{environment, paths};
use gpui_kit::*;

use self::commands::*;
use self::config::Config;
use self::hub::Hub;
use self::text_scale::TextScale;

const FONTS: [&[u8]; 4] = [
    include_bytes!("../../../../assets/fonts/CommitMono-Regular.otf"),
    include_bytes!("../../../../assets/fonts/CommitMono-Bold.otf"),
    include_bytes!("../../../../assets/fonts/CommitMono-Italic.otf"),
    include_bytes!("../../../../assets/fonts/CommitMono-BoldItalic.otf"),
];

/// Opens the window, on a folder's session when one is given.
pub fn open(folder: Option<PathBuf>) -> Result<()> {
    // Read now, as that takes a moment, which the first pane that runs something of the user's would wait for.
    std::thread::spawn(environment::of_user);
    application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        let fonts = FONTS.map(std::borrow::Cow::Borrowed).to_vec();
        if let Err(error) = cx.text_system().add_fonts(fonts) {
            eprintln!("the built-in font cannot be used: {error}");
        }
        let config = Config::load().unwrap_or_default();
        cx.set_app_identity("dev.casterm.Casterm", "Casterm");
        cx.set_global(TextScale::default());
        cx.set_global(config.clone());
        // Before the commands, which bind theirs anew with each change of the settings.
        #[cfg(all(feature = "driver", target_os = "macos"))]
        pictured::bind(cx);
        commands::bind(&config, cx);
        menus::show(cx);
        Hub::start(cx);
        for fault in theme::read(cx) {
            eprintln!("{fault}");
        }
        theme::apply(&config, None, cx);
        watch_config(cx);
        take_app_commands(cx);
        cx.activate(true);
        windows::start(folder, paths::windows(), cx);
    });
    Ok(())
}

/// Registers what the commands about the app itself do, which count while every window is minimized too.
fn take_app_commands(cx: &mut App) {
    cx.on_action(|_: &About, _| show_about());
    cx.on_action(|_: &NewWindow, cx| windows::open_another(cx));
    cx.on_action(|_: &CloseWindow, cx| windows::close_users(cx));
    cx.on_action(|_: &Quit, cx| windows::quit(cx));
    cx.on_action(|_: &QuitAll, cx| windows::quit_all(cx));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
}

/// Shows the system's own panel about the app, with its version.
fn show_about() {
    #[cfg(target_os = "macos")]
    if let Some(main) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(main).orderFrontStandardAboutPanel(None);
    }
}

/// How long the user has to pause before they hear what is wrong with the settings, which are saved as they are typed.
const PAUSES: Duration = Duration::from_secs(3);

/// What is wrong with `config.toml`, if anything: that it cannot be read, or that it has chords for commands there are none
/// of.
fn fault() -> Option<String> {
    match Config::load() {
        Ok(config) => commands::unknown(&config),
        Err(error) => Some(error),
    }
}

/// Says what is wrong with the settings once the user has paused, unless this is dropped before.
fn say_fault(cx: &App) -> Task<()> {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(PAUSES).await;
        if let Some(fault) = fault() {
            cx.update(|cx| hub::fail(fault, cx));
        }
    })
}

/// Takes up `config.toml` and the user's themes as soon as they change.
fn watch_config(cx: &mut App) {
    let settle = Duration::from_millis(100);
    crate::watch::places(vec![paths::themes()], settle, cx, |cx| {
        for fault in theme::read(cx) {
            hub::fail(fault, cx);
        }
        theme::apply(&cx.global::<Config>().clone(), None, cx);
        cx.refresh_windows();
    })
    .detach();
    let saying = Cell::new(say_fault(cx));
    crate::watch::file(&paths::config(), settle, cx, move |cx| {
        if let Ok(config) = Config::load() {
            commands::bind(&config, cx);
            menus::show(cx);
            cx.set_global(config.clone());
            theme::apply(&config, None, cx);
            cx.refresh_windows();
        }
        saying.set(say_fault(cx));
    })
    .detach();
}
