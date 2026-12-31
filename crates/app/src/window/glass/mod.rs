//! The window's ground: a piece of glass, through which what lies behind the window is seen, blurred and bent and in the
//! theme's tone. The system draws it below everything of ours, and keeps it in step with the window as that moves, so an
//! app at rest does nothing for it. Where a system has no such glass the ground is the theme's plain one.

#[cfg(all(target_os = "macos", not(test)))]
mod embers;
#[cfg(all(target_os = "macos", not(test)))]
mod system;
pub mod tone;
mod water;

use std::time::Duration;

use gpui_kit::{App, Window, WindowBackgroundAppearance};

use self::water::Sea;
pub use self::water::Surface;
use super::config::{Appearance, Config};
use super::theme::{ActiveTones, Backdrop};

/// How long another theme takes to come, and another setting of this one.
const THEME_MELTS: Duration = Duration::from_millis(760);
const SETTING_MELTS: Duration = Duration::from_millis(120);

/// All that the ground is made of.
#[derive(Clone, Debug, PartialEq)]
struct Made {
    /// The theme, by its name.
    of: String,
    backdrop: Backdrop,
    is_bright: bool,
    /// Whether the user has light and dark as the system has it, which the window then goes by.
    follows_system: bool,
    sea: Sea,
    surface: Surface,
    /// Whether what is on the glass moves.
    moves: bool,
}

/// A window's ground.
#[derive(Default)]
pub struct Glass {
    #[cfg(all(target_os = "macos", not(test)))]
    system: Option<system::Ground>,
    made: Option<Made>,
}

impl Glass {
    /// How a window is made that is to have this ground.
    pub fn appearance() -> WindowBackgroundAppearance {
        if cfg!(target_os = "macos") {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        }
    }

    /// Lays the ground into a window.
    pub fn lay(window: &Window) -> Self {
        #[cfg(all(target_os = "macos", not(test)))]
        return Self { system: system::Ground::lay(window), made: None };
        #[cfg(not(all(target_os = "macos", not(test))))]
        {
            let _ = window;
            Self::default()
        }
    }

    /// Whether the system draws the ground, so that the window has none of its own.
    pub fn is_laid(&self) -> bool {
        #[cfg(all(target_os = "macos", not(test)))]
        return self.system.is_some();
        #[cfg(not(all(target_os = "macos", not(test))))]
        false
    }

    /// Gives it the look of the window and the settings, if it has another.
    pub fn follow(&mut self, cx: &App) {
        let (look, config) = (cx.look(), &cx.global::<Config>().window);
        let made = Made {
            of: look.theme.id.clone(),
            backdrop: look.backdrop,
            is_bright: !look.tones(super::theme::Ground::Glass).dark,
            follows_system: config.appearance == Appearance::System,
            sea: Sea::of(config.blur.into(), config.refraction.into()),
            surface: look.theme.surface,
            moves: config.moving_glass && !cx.reduce_motion(),
        };
        if self.made.as_ref() == Some(&made) {
            return;
        }
        let melts = match &self.made {
            None => Duration::ZERO,
            Some(last) if last.of == made.of => SETTING_MELTS,
            Some(_) => THEME_MELTS,
        };
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(system) = &mut self.system {
            system.wear(&made, melts);
        }
        #[cfg(not(all(target_os = "macos", not(test))))]
        let _ = melts;
        self.made = Some(made);
    }
}
