//! How the window looks, set where it is seen: the themes as small pictures of themselves, and how much shows through the
//! glass, how soft that is and how much it bends. Each change shows at once, and is written into `config.toml` once the
//! user has come to rest.

use std::collections::BTreeMap;
use std::time::Duration;

use casterm_proto::request::{Kind, Open};
use casterm_proto::{Request, paths};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Island, Opened};
use crate::ui::{Pill, Tick, pill, tick};
use crate::window::commands::ISLAND;
use crate::window::config::{self, Appearance, Config};
use crate::window::hub::{fail, request};
use crate::window::light::{glow, placed};
use crate::window::motion::{self, glide};
use crate::window::theme::{self, ActiveTones, Mode, Theme};

/// What the arrows change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    Themes,
    Dial(Dial),
}

/// A setting of the glass from 0 to 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dial {
    Transparency,
    Blur,
    Refraction,
}

pub struct Looks {
    at: At,
    /// The one the pointer pulls, and where each is.
    pulled: Option<Dial>,
    tracks: [Bounds<Pixels>; 3],
    /// What the user changed and is not written down yet.
    changed: BTreeMap<&'static str, toml_edit::Value>,
    saving: Option<Task<()>>,
}

/// How long the user rests before what they changed is written down.
const SAVES_AFTER: Duration = Duration::from_millis(400);
const PICTURE: Size<Pixels> = size(px(112.0), px(72.0));
const BETWEEN: f32 = 6.0;
const AROUND_PICTURE: f32 = 6.0;
const ASIDE: f32 = 18.0;
const IN_A_ROW: usize = 6;

impl Dial {
    const ALL: [Self; 3] = [Self::Transparency, Self::Blur, Self::Refraction];

    fn name(self) -> &'static str {
        match self {
            Self::Transparency => "Transparency",
            Self::Blur => "Blur",
            Self::Refraction => "Refraction",
        }
    }

    /// Its name in `config.toml`.
    fn key(self) -> &'static str {
        match self {
            Self::Transparency => "transparency",
            Self::Blur => "blur",
            Self::Refraction => "refraction",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Self::Transparency => {
                "How much of what is behind the window shows through its glass. Above 50 quiet words can be hard to read."
            }
            Self::Blur => "How soft that is. At 0 it is sharp, and its words lie under yours.",
            Self::Refraction => {
                "How much it bends, and how strong the lines of light on it are. At 0 the glass is flat."
            }
        }
    }

    fn of(self, config: &mut config::Window) -> &mut u8 {
        match self {
            Self::Transparency => &mut config.transparency,
            Self::Blur => &mut config.blur,
            Self::Refraction => &mut config.refraction,
        }
    }

    fn now(self, cx: &App) -> u8 {
        *self.of(&mut cx.global::<Config>().window.clone())
    }
}

impl Looks {
    fn new() -> Self {
        Self { at: At::Themes, pulled: None, tracks: [Bounds::default(); 3], changed: BTreeMap::new(), saving: None }
    }
}

impl Drop for Looks {
    /// What the user changed last is written down as they close it.
    fn drop(&mut self) {
        if let Err(error) = write(std::mem::take(&mut self.changed)) {
            eprintln!("the look is not saved: {error:#}");
        }
    }
}

/// Writes settings into `config.toml`, whose other lines stay as they are.
fn write(changed: BTreeMap<&'static str, toml_edit::Value>) -> anyhow::Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    let path = paths::config();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| config::TEMPLATE.to_owned());
    let mut document = text.parse::<toml_edit::DocumentMut>()?;
    for (key, value) in changed {
        document["window"][key] = toml_edit::value(value);
    }
    Ok(paths::write(&path, document.to_string())?)
}

impl Island {
    pub fn show_looks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Opened::Looks(Looks::new()), window, cx);
    }

    fn looks(&mut self) -> Option<&mut Looks> {
        if let Some(Opened::Looks(looks)) = &mut self.opened { Some(looks) } else { None }
    }

    /// Changes a setting now, and writes it down in a moment.
    fn set(
        &mut self,
        change: impl FnOnce(&mut config::Window),
        written: impl IntoIterator<Item = (&'static str, toml_edit::Value)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let mut config = cx.global::<Config>().clone();
        change(&mut config.window);
        theme::apply(&config, Some(window), cx);
        cx.set_global(config);
        cx.refresh_windows();
        let Some(looks) = self.looks() else { return };
        looks.changed.extend(written);
        looks.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVES_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                let changed = this.looks().map(|looks| std::mem::take(&mut looks.changed)).unwrap_or_default();
                if let Err(error) = write(changed) {
                    fail(format!("The look is not saved: {error:#}"), cx);
                }
            });
        }));
    }

    fn wear(&mut self, theme: &Theme, window: &Window, cx: &mut Context<Self>) {
        let (id, is_light) = (theme.id.clone(), theme.mode == Mode::Light);
        // Whoever follows the system has one for each, and sees the other one only as that changes.
        let follows = cx.global::<Config>().window.appearance == Appearance::System;
        let (key, appearance) = if is_light { ("light-theme", "light") } else { ("theme", "dark") };
        let is_shown =
            is_light == matches!(window.appearance(), WindowAppearance::Light | WindowAppearance::VibrantLight);
        let mut written = vec![(key, id.as_str().into())];
        if !follows || !is_shown {
            written.push(("appearance", appearance.into()));
        }
        let change = |config: &mut config::Window| {
            *(if is_light { &mut config.light_theme } else { &mut config.theme }) = id.clone();
            if !follows || !is_shown {
                config.appearance = if is_light { Appearance::Light } else { Appearance::Dark };
            }
        };
        self.set(change, written, window, cx);
    }

    fn turn(&mut self, dial: Dial, to: i32, window: &Window, cx: &mut Context<Self>) {
        let to = to.clamp(0, 100) as u8;
        if dial.now(cx) != to {
            self.set(|config| *dial.of(config) = to, [(dial.key(), i64::from(to).into())], window, cx);
        }
    }

    fn follow_system(&mut self, window: &Window, cx: &mut Context<Self>) {
        let follows = cx.global::<Config>().window.appearance != Appearance::System;
        let is_light = cx.look().theme.mode == Mode::Light;
        let (appearance, name) = match (follows, is_light) {
            (true, _) => (Appearance::System, "system"),
            (false, true) => (Appearance::Light, "light"),
            (false, false) => (Appearance::Dark, "dark"),
        };
        self.set(|config| config.appearance = appearance, [("appearance", name.into())], window, cx);
    }

    fn move_glass(&mut self, window: &Window, cx: &mut Context<Self>) {
        let moves = !cx.global::<Config>().window.moving_glass;
        self.set(|config| config.moving_glass = moves, [("moving-glass", moves.into())], window, cx);
    }

    /// Makes a theme of the user's own out of the one that is on, puts it on and opens its file, whose changes show as it
    /// is saved.
    fn make_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = cx.look().theme.clone();
        match theme::make(&paths::themes(), &from, &format!("My {}", from.name)) {
            Ok(id) => {
                theme::read(cx);
                if let Some(own) = theme::known(cx).find(&id).cloned() {
                    self.wear(&own, window, cx);
                }
                self.close(window, cx);
                let target = paths::themes().join(format!("{id}.json"));
                let open =
                    Open { kind: Some(Kind::Editor), target: Some(target.display().to_string()), ..Open::default() };
                request(Request::new_tab(self.around.pane, open), cx);
            }
            Err(error) => fail(format!("The theme is not made: {error}"), cx),
        }
    }

    fn key_in_looks(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.looks().map(|looks| looks.at) else { return };
        let Keystroke { key, modifiers, .. } = &event.keystroke;
        let rows = [At::Themes].into_iter().chain(Dial::ALL.map(At::Dial)).collect::<Vec<_>>();
        let row = rows.iter().position(|row| *row == at).unwrap_or_default();
        let step = if modifiers.shift { 10 } else { 1 };
        let go =
            |this: &mut Self, to: usize| this.looks().into_iter().for_each(|looks| looks.at = rows[to % rows.len()]);
        match (key.as_str(), at) {
            ("escape" | "enter", _) => self.close(window, cx),
            ("down", At::Themes) => {
                // Those of a second row come before the settings.
                if !self.step_theme(IN_A_ROW as isize, window, cx) {
                    go(self, row + 1);
                }
            }
            ("up", At::Themes) => {
                self.step_theme(-(IN_A_ROW as isize), window, cx);
            }
            ("down", _) => go(self, (row + 1).min(rows.len() - 1)),
            ("up", _) => go(self, row - 1),
            ("tab", _) => go(self, row + if modifiers.shift { rows.len() - 1 } else { 1 }),
            ("left", At::Themes) => drop(self.step_theme(-1, window, cx)),
            ("right", At::Themes) => drop(self.step_theme(1, window, cx)),
            ("left", At::Dial(dial)) => self.turn(dial, i32::from(dial.now(cx)) - step, window, cx),
            ("right", At::Dial(dial)) => self.turn(dial, i32::from(dial.now(cx)) + step, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Goes to a theme some places away, if there is one.
    fn step_theme(&mut self, by: isize, window: &Window, cx: &mut Context<Self>) -> bool {
        let themes = &theme::known(cx).all;
        let now = themes.iter().position(|theme| theme.id == cx.look().theme.id).unwrap_or_default();
        let next = now.checked_add_signed(by).and_then(|next| themes.get(next)).cloned();
        next.inspect(|theme| self.wear(theme, window, cx)).is_some()
    }

    fn pull_dial(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some((dial, track)) = self.looks().and_then(|it| Some((it.pulled?, it.tracks[it.pulled? as usize]))) else {
            return;
        };
        let share = (at.x - track.left()) / track.size.width.max(px(1.0));
        self.turn(dial, (share * 100.0).round() as i32, window, cx);
    }

    pub fn render_looks(&self, looks: &Looks, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let config = cx.global::<Config>().window.clone();
        let (themes, worn) = (theme::known(cx).all.clone(), cx.look().theme.id.clone());
        let place = |index: usize| {
            let (wide, high) = (f32::from(PICTURE.width) + 2.0 * AROUND_PICTURE, f32::from(PICTURE.height) + 36.0);
            let (row, column) = (index / IN_A_ROW, index % IN_A_ROW);
            let at = point(px(column as f32 * (wide + BETWEEN)), px(row as f32 * (high + BETWEEN)));
            Bounds::new(at, size(px(wide), px(high)))
        };
        let rows = place(themes.len().saturating_sub(1)).bottom();
        let chosen = themes.iter().position(|theme| theme.id == worn).unwrap_or_default();
        let plate = glide("worn", place(chosen), None, motion::TAB, window, cx);
        let pictures = themes.into_iter().enumerate().map(|(index, theme)| {
            let is_worn = theme.id == worn;
            placed(place(index))
                .id(SharedString::from(theme.id.clone()))
                .p(px(AROUND_PICTURE))
                .rounded(px(16.0))
                .when(!is_worn, |it| it.hover(|it| it.bg(tones.hover)))
                .child(picture(&theme, is_worn.then_some(tones.accent), cx))
                .child(
                    div()
                        .pt(px(6.0))
                        .px(px(3.0))
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(if is_worn { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .text_color(if is_worn { tones.ink.text } else { tones.ink.soft })
                        .child(SharedString::from(theme.name.clone())),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.wear(&theme, window, cx);
                    this.looks().into_iter().for_each(|looks| looks.at = At::Themes);
                }))
        });
        let pictures: Vec<_> = pictures.collect();
        let dials = Dial::ALL.map(|dial| self.render_dial(dial, looks, cx));
        let about = match looks.at {
            At::Themes => "One that ships, or a file of your own, as Booster has them.",
            At::Dial(dial) => dial.about(),
        };
        let switch = |id: &'static str, words: &'static str, is_on: bool| {
            let row = h_flex().id(id).h(px(26.0)).px(px(8.0)).gap(px(8.0)).rounded_full().text_color(tones.ink.soft);
            let ticked = if is_on { Tick::All } else { Tick::None };
            row.hover(|it| it.bg(tones.hover).text_color(tones.ink.text))
                .child(tick("tick", ticked, words, cx))
                .child(words)
        };
        let system = switch("system", "Light and dark as the system", config.appearance == Appearance::System);
        let system = system.on_click(cx.listener(|this, _, window, cx| this.follow_system(window, cx)));
        let moves = switch("moves", "The glass moves", config.moving_glass);
        let moves = moves.on_click(cx.listener(|this, _, window, cx| this.move_glass(window, cx)));
        let own = pill("own", format!("Make one from {}", cx.look().theme.name), Pill::Soft);
        let own = own.on_click(cx.listener(|this, _, window, cx| this.make_theme(window, cx)));
        let wide = place(IN_A_ROW - 1).right();
        let this = cx.weak_entity();
        let hears = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let moved = this.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = moved.update(cx, |this, cx| this.pull_dial(event.position, window, cx));
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = this.update(cx, |this, _| this.looks().into_iter().for_each(|looks| looks.pulled = None));
                }
            });
        };
        v_flex()
            .key_context(ISLAND)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_in_looks))
            .w(wide + px(2.0 * ASIDE))
            .p(px(ASIDE))
            .gap(px(14.0))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Appearance"))
                    .child(own),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(rows)
                    .child(placed(plate).rounded(px(16.0)).bg(tones.select))
                    .children(pictures),
            )
            .child(v_flex().gap(px(2.0)).children(dials))
            .child(div().text_size(px(12.5)).text_color(tones.ink.faint).child(about))
            .child(h_flex().ml(px(-8.0)).gap(px(6.0)).children([system, moves]))
            .child(canvas(|_, _, _| (), hears).absolute().size_0())
    }

    fn render_dial(&self, dial: Dial, looks: &Looks, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const THUMB: f32 = 16.0;
        let tones = *cx.tones();
        let (value, is_at) = (dial.now(cx), looks.at == At::Dial(dial));
        let share = f32::from(value) / 100.0;
        let this = cx.weak_entity();
        let known = canvas(
            move |bounds, _, cx| {
                let _ = this.update(cx, |this, _| {
                    this.looks().into_iter().for_each(|looks| looks.tracks[dial as usize] = bounds);
                });
            },
            |_, _, _, _| (),
        );
        let light = if is_at { tones.accent } else { tones.ink.faint };
        let track = div()
            .relative()
            .flex_1()
            .h(px(THUMB))
            .child(known.absolute().inset_0())
            .child(div().absolute().left_0().right_0().top(px(6.0)).h(px(4.0)).rounded_full().bg(tones.select))
            .child(div().absolute().left_0().w(relative(share)).top(px(6.0)).h(px(4.0)).rounded_full().bg(light))
            .child(
                div()
                    .absolute()
                    .left(relative(share))
                    .ml(px(-THUMB / 2.0))
                    .size(px(THUMB))
                    .rounded_full()
                    .bg(tones.ink.text)
                    .shadow(vec![
                        glow(black().opacity(0.45), 2.0, 0.0),
                        glow(tones.accent.opacity(if is_at { 0.4 } else { 0.0 }), 0.0, 3.0),
                    ]),
            );
        h_flex()
            .id(dial.name())
            .h(px(30.0))
            .px(px(8.0))
            .mx(px(-8.0))
            .gap(px(18.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .child(
                div()
                    .w(px(104.0))
                    .text_color(if is_at { tones.ink.text } else { tones.ink.soft })
                    .font_weight(FontWeight::MEDIUM)
                    .child(dial.name()),
            )
            .child(track)
            .child(div().w(px(30.0)).text_right().text_color(tones.ink.faint).child(value.to_string()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let Some(looks) = this.looks() else { return };
                    looks.at = At::Dial(dial);
                    // Its name is there to be chosen, and the track to be pulled.
                    if event.position.x >= looks.tracks[dial as usize].left() - px(THUMB) {
                        looks.pulled = Some(dial);
                        this.pull_dial(event.position, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }
}

/// A theme as a small picture of the window in it, with a rim where it is the one that is on.
fn picture(theme: &Theme, rim: Option<Hsla>, cx: &App) -> Div {
    let look = theme::Look::of(theme, 0.5, theme::hue(cx));
    let (glass, well) = (look.tones(theme::Ground::Glass), look.tones(theme::Ground::Well));
    let plain = look.backdrop.plain;
    let [above, below] = look.backdrop.lights.map(|light| Hsla::from(light.faded(1.6).over(plain)));
    let ground = linear_gradient(135.0, linear_color_stop(above, 0.0), linear_color_stop(below, 1.0));
    let bar = |x: f32, y: f32, wide: f32, color: Hsla| {
        placed(Bounds::new(point(px(x), px(y)), size(px(wide), px(3.0)))).rounded_full().bg(color)
    };
    let dark = placed(Bounds::new(point(px(50.0), px(18.0)), size(px(56.0), px(48.0))));
    div()
        .relative()
        .w(PICTURE.width)
        .h(PICTURE.height)
        .rounded(px(11.0))
        .overflow_hidden()
        .bg(ground)
        .child(
            placed(Bounds::new(point(px(37.0), px(5.0)), size(px(38.0), px(8.0)))).rounded_full().bg(theme::island()),
        )
        .child(bar(42.0, 7.5, 5.0, well.accent))
        .children([
            bar(8.0, 24.0, 26.0, glass.ink.text),
            bar(8.0, 33.0, 19.0, glass.accent),
            bar(8.0, 42.0, 12.0, glass.ink.faint),
        ])
        .child(dark.rounded(px(8.0)).bg(look.well))
        .children([
            bar(57.0, 27.0, 34.0, well.ink.soft),
            bar(57.0, 36.0, 25.0, well.works.light),
            bar(57.0, 45.0, 14.0, well.asks.light),
        ])
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(11.0))
                .border(px(2.0))
                .border_color(rim.unwrap_or(white().opacity(0.1))),
        )
}
