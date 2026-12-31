//! The window's ground: a piece of glass, through which what lies behind the window is seen, blurred and bent and in the
//! theme's tone. The system draws it below everything of ours, and keeps it in step with the window as that moves, so an
//! app at rest does nothing for it. Where a system has no such glass the ground is the theme's plain one.

#[cfg(target_os = "macos")]
mod embers;
#[cfg(target_os = "macos")]
mod system;
pub mod tone;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod water;

use std::time::Duration;

use gpui_kit::{AppContext, Context, Task, Window, WindowBackgroundAppearance};

use self::water::Sea;
pub use self::water::Surface;
use super::config::{Appearance, Config};
use super::theme::{ActiveTones, Backdrop};
use super::workspace::Workspace;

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
    #[cfg(target_os = "macos")]
    system: Option<system::Ground>,
    made: Option<Made>,
    /// Makes the pictures of a surface, for which the window does not wait.
    pouring: Option<Task<()>>,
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

    /// Lays the ground into a window. One of a test has nothing to lay it into.
    pub fn lay(window: &Window) -> Self {
        #[cfg(target_os = "macos")]
        if !cfg!(test) {
            return Self { system: system::Ground::lay(window), ..Self::default() };
        }
        let _ = window;
        Self::default()
    }

    /// Whether the system draws the ground, so that the window has none of its own.
    pub fn is_laid(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.system.is_some();
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Gives it the look of the window and the settings, if it has another.
    pub fn follow(&mut self, cx: &mut Context<Workspace>) {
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
        #[cfg(target_os = "macos")]
        if let Some(system) = &mut self.system
            && system.wear(&made, melts)
        {
            let (surface, moves) = (made.surface, made.moves);
            let pictures = cx.background_spawn(async move { surface.all_pictures() });
            self.pouring = Some(cx.spawn(async move |this, cx| {
                let pictures = pictures.await;
                let _ = this.update(cx, |this, _| this.glass.pour(pictures, surface, moves));
            }));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = melts;
        self.made = Some(made);
    }

    #[cfg(target_os = "macos")]
    fn pour(&self, pictures: &[water::Pictures], surface: Surface, moves: bool) {
        if let Some(system) = &self.system {
            system.pour(pictures, surface, moves);
        }
    }
}
