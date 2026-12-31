//! What views are made of besides the kit's components: how rows, panels and small buttons look everywhere.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, GutterStyle};
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::commands::{READING, chord_of};
use crate::window::config::Config;
use crate::window::light::floating;
use crate::window::text_scale::TextScale;
use crate::window::theme::{ActiveTones, Ground};

/// A small button that is only an icon, in the color of what it lies on, with what it does as its tooltip.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    tip: SharedString,
    /// The command it runs, if it runs one.
    command: Option<Box<dyn Action>>,
    size: Pixels,
    color: Option<Hsla>,
    is_disabled: bool,
    is_selected: bool,
    act: Option<ClickHandler>,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub fn icon_button(id: impl Into<ElementId>, icon: IconName, tip: impl Into<SharedString>) -> IconButton {
    IconButton {
        id: id.into(),
        icon,
        tip: tip.into(),
        command: None,
        size: px(26.0),
        color: None,
        is_disabled: false,
        is_selected: false,
        act: None,
    }
}

/// A button that runs a command, whose keys its tooltip tells.
pub fn command_button(id: &'static str, icon: IconName, tip: &'static str, command: impl Action) -> IconButton {
    let button = IconButton { command: Some(command.boxed_clone()), ..icon_button(id, icon, tip) };
    button.on_click(move |_, window, cx| window.dispatch_action(command.boxed_clone(), cx))
}

impl IconButton {
    pub fn on_click(self, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { act: Some(Box::new(act)), ..self }
    }

    pub fn size(self, size: Pixels) -> Self {
        Self { size, ..self }
    }

    pub fn color(self, color: Hsla) -> Self {
        Self { color: Some(color), ..self }
    }

    pub fn disabled(self, is_disabled: bool) -> Self {
        Self { is_disabled, ..self }
    }

    pub fn selected(self, is_selected: bool) -> Self {
        Self { is_selected, ..self }
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (hover, select) = (cx.tones().hover, cx.tones().select);
        let Self { tip, command, act, .. } = self;
        let button = h_flex()
            .id(self.id)
            .role(Role::Button)
            .aria_label(tip.clone())
            .flex_none()
            .size(self.size)
            .justify_center()
            .rounded(self.size * 0.31)
            .when_some(self.color, |button, color| button.text_color(color))
            .when(self.is_selected, |button| button.bg(select))
            .child(Icon::new(self.icon).size(self.size * 0.54))
            .tooltip(move |window, cx| {
                let tip = Tooltip::new(tip.clone());
                let tip = command.iter().fold(tip, |tip, command| tip.action(&**command, None));
                tip.build(window, cx)
            });
        if self.is_disabled {
            return button.opacity(0.4);
        }
        button
            .hover(|button| button.bg(hover))
            .active(|button| button.bg(select))
            .on_mouse_down(MouseButton::Left, keep_press)
            .when_some(act, |button, act| button.on_click(act))
    }
}

/// Has something keep a press to itself: neither what is behind it nor the keyboard notices.
pub fn keep_press(_: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    window.prevent_default();
    cx.stop_propagation();
}

/// What a button with words is for: to let an agent go on, to do the main thing, or for anything else.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pill {
    Lit,
    Main,
    Soft,
}

/// A button with words, on the island and wherever agents are answered.
#[derive(IntoElement)]
pub struct PillButton {
    id: ElementId,
    words: SharedString,
    kind: Pill,
    chord: Option<Keystroke>,
    is_large: bool,
    act: Option<ClickHandler>,
}

pub fn pill(id: impl Into<ElementId>, words: impl Into<SharedString>, kind: Pill) -> PillButton {
    PillButton { id: id.into(), words: words.into(), kind, chord: None, is_large: false, act: None }
}

impl PillButton {
    pub fn large(self) -> Self {
        Self { is_large: true, ..self }
    }

    /// Tells the keys that do the same.
    pub fn keys(self, chord: Option<Keystroke>) -> Self {
        Self { chord, ..self }
    }

    pub fn on_click(self, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { act: Some(Box::new(act)), ..self }
    }
}

impl RenderOnce for PillButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tones = *cx.tones();
        let (height, aside, small) = if self.is_large { (32.0, 14.0, 13.0) } else { (24.0, 11.0, 12.0) };
        // A round plate in the light of what it does.
        let lit = |color: Hsla| (color, color.blend(tones.ink.text.opacity(0.1)), color.blend(black().opacity(0.06)));
        let ((ground, over, pressed), ink) = match self.kind {
            Pill::Lit => (lit(tones.asks.light), tones.on_asks),
            Pill::Main => (lit(tones.accent), tones.on_accent),
            Pill::Soft => {
                let of = |share| tones.ink.text.opacity(share);
                ((of(0.11), of(0.17), of(0.22)), tones.ink.text)
            }
        };
        h_flex()
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.words.clone())
            .flex_none()
            .h(px(height))
            .px(px(aside))
            .gap(px(6.0))
            .rounded_full()
            .bg(ground)
            .text_color(ink)
            .text_size(px(small))
            .font_weight(if self.kind == Pill::Soft { FontWeight::MEDIUM } else { FontWeight::SEMIBOLD })
            .whitespace_nowrap()
            .hover(|button| button.bg(over))
            .active(|button| button.bg(pressed))
            .on_mouse_down(MouseButton::Left, keep_press)
            .child(div().min_w_0().max_w(px(430.0)).truncate().child(self.words))
            .children(self.chord.map(|chord| div().opacity(0.7).child(caps(&chord).concat())))
            .when_some(self.act, |button, act| {
                button.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    act(event, window, cx);
                })
            })
            .test_support()
    }
}

/// A chord as what is on its keys, each on its own.
fn caps(chord: &Keystroke) -> Vec<String> {
    let Keystroke { modifiers, key, .. } = chord;
    let names =
        if cfg!(target_os = "macos") { ["⌃", "⌥", "⇧", "⌘"] } else { ["Ctrl+", "Alt+", "Shift+", "Super+"] };
    let held = [modifiers.control, modifiers.alt, modifiers.shift, modifiers.platform];
    let held = held.into_iter().zip(names).filter(|(is_held, _)| *is_held).map(|(_, name)| name.to_owned());
    let key = match key.as_str() {
        "enter" => "↩".into(),
        "escape" => "esc".into(),
        "backspace" => "⌫".into(),
        "tab" => "⇥".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        key => key.to_uppercase(),
    };
    held.chain([key]).collect()
}

/// A chord as small keys.
pub fn keys(chord: &Keystroke, cx: &App) -> Div {
    let tones = cx.tones();
    let cap = |cap: String| {
        let key = h_flex().h(px(17.0)).min_w(px(17.0)).px(px(4.0)).justify_center().rounded(px(4.0));
        key.bg(tones.hover).text_color(tones.ink.faint).text_size(px(11.0)).child(cap)
    };
    h_flex().flex_none().gap(px(2.0)).children(caps(chord).into_iter().map(cap))
}

/// The chord of the command an action is, as it is written in a line.
pub fn written(action: &dyn Action, cx: &App) -> Option<String> {
    chord_of(action, cx).map(|chord| caps(&chord).concat())
}

/// The keys of the command an action is, if it has any.
pub fn keys_of(action: &dyn Action, cx: &App) -> Option<Div> {
    chord_of(action, cx).map(|chord| keys(&chord, cx))
}

/// Words on one line, as they have to be where the text system measures or draws them as one.
pub fn in_line(words: &str) -> SharedString {
    words.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

/// How wide some words are on one line in the interface's font.
pub fn width_of(words: &str, weight: FontWeight, window: &Window, cx: &App) -> Pixels {
    let (words, theme) = (in_line(words), cx.theme());
    let run = TextRun {
        len: words.len(),
        font: Font { weight, ..font(theme.font_family.clone()) },
        color: cx.tones().ink.text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(words, theme.font_size, &[run], None).width()
}

pub trait Looks: InteractiveElement + Styled + FluentBuilder + Sized {
    /// A row to click: the chosen one stands out, and another one under the pointer does a little.
    fn choice(self, is_chosen: bool, cx: &App) -> Self {
        let (select, hover) = (cx.tones().select, cx.tones().hover);
        if is_chosen { self.bg(select) } else { self.hover(|row| row.bg(hover)) }
    }

    /// A panel over what is behind it: a piece of the window's glass.
    fn floating(self, cx: &App) -> Self {
        let (ground, around) = floating(cx);
        self.rounded(px(15.0)).bg(ground).shadow(around).text_color(cx.look().tones(Ground::Glass).ink.text)
    }
}

impl<E: InteractiveElement + Styled + FluentBuilder> Looks for E {}

/// Whether something is taken: not at all, in part, or all of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    None,
    Some,
    All,
}

/// A box to tick.
pub fn tick(id: impl Into<ElementId>, ticked: Tick, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let tones = cx.tones();
    let mark = match ticked {
        Tick::None => None,
        Tick::Some => Some(IconName::Minus),
        Tick::All => Some(IconName::Check),
    };
    h_flex()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(label)
        .aria_toggled(match ticked {
            Tick::None => Toggled::False,
            Tick::Some => Toggled::Mixed,
            Tick::All => Toggled::True,
        })
        .flex_none()
        .size(px(15.0))
        .justify_center()
        .rounded(px(5.0))
        .map(|tick| match mark {
            Some(mark) => {
                let mark = Icon::new(mark).size(px(11.0)).text_color(tones.on_accent);
                tick.bg(tones.accent).child(mark)
            }
            None => tick.border_1().border_color(cx.tones().ink.faint.opacity(0.8)),
        })
}

/// A box to tick with what it is about, which ticks it too.
pub fn to_tick(id: &'static str, words: &'static str, is_on: bool, cx: &App) -> Stateful<Div> {
    let ticked = if is_on { Tick::All } else { Tick::None };
    h_flex().id(id).gap(px(8.0)).cursor_pointer().child(tick("tick", ticked, words, cx)).child(words)
}

/// How many lines were added and removed.
pub fn line_counts(added: usize, removed: usize, cx: &App) -> Div {
    let count = |sign: &str, count: usize, color: Hsla| {
        (count > 0).then(|| div().text_color(color).child(format!("{sign}{count}")))
    };
    let tones = cx.tones();
    let counts = h_flex().flex_none().gap(px(6.0)).text_size(px(11.5));
    counts.children(count("+", added, tones.done.ink)).children(count("−", removed, tones.failed.ink))
}

/// Words where there is nothing to show.
pub fn nothing(words: impl Into<SharedString>, cx: &App) -> Div {
    let place = div().size_full().p_4().flex().items_center().justify_center().text_center();
    place.text_color(cx.tones().ink.faint).child(div().max_w(px(440.0)).child(words.into()))
}

/// Why there is nothing to show, with the ways out of it.
pub fn trouble(
    words: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    ways_out: impl IntoIterator<Item = PillButton>,
    cx: &App,
) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(24.0))
        .text_center()
        .child(div().max_w(px(440.0)).child(words.into()))
        .child(div().max_w(px(440.0)).text_color(cx.tones().ink.faint).child(detail.into()))
        .child(h_flex().mt(px(6.0)).gap(px(7.0)).children(ways_out))
}

/// A text that is only read, in the font of code. It can be searched and copied, as in any editor.
pub fn reading(editor: &Entity<EditorState>, cx: &App) -> Div {
    let config = &cx.global::<Config>().window;
    let text = code(editor, cx)
        .h_full()
        .readonly(true)
        .font_family(config.font.clone())
        .text_size(cx.global::<TextScale>().code(config) * 0.94);
    in_well(text, cx).key_context(READING)
}

/// Code in an editor, in the colors of the well, which it has in every theme.
pub fn code(editor: &Entity<EditorState>, cx: &App) -> Editor {
    let ink = cx.look().tones(Ground::Well).ink;
    let gutter = GutterStyle::default().with_line_number_color(ink.hint).with_active_line_number_color(ink.soft);
    Editor::new(editor).appearance(false).bordered(false).text_color(ink.text).gutter_style(gutter)
}

/// Markdown in the colors of what it lies on. Code in it lies in the dark, as everywhere.
pub fn marked(id: impl Into<ElementId>, text: impl Into<SharedString>, cx: &App) -> TextView {
    let view = TextView::markdown(id, text).text_color(cx.tones().ink.text);
    if cx.tones().dark {
        return view;
    }
    view.style(TextViewStyle::default().code_block(StyleRefinement::default().bg(cx.look().solid)))
}

/// Where code lies on a page, which in a light theme has a dark ground of its own for that.
pub fn in_well(code: impl IntoElement, cx: &App) -> Div {
    let place = div().size_full();
    let place = if cx.tones().dark { place } else { place.rounded(px(12.0)).overflow_hidden().bg(cx.look().solid) };
    place.child(Ground::Well.holds(code))
}

/// The title over a group of rows.
pub fn section(title: &'static str, cx: &App) -> Div {
    let title =
        h_flex().flex_none().px_2().h(px(24.0)).text_size(px(12.0)).font_weight(FontWeight::MEDIUM).child(title);
    title.text_color(cx.tones().ink.faint)
}

/// One of the views a pane has, to go to it.
pub fn tab(words: &'static str, is_shown: bool, cx: &App) -> Stateful<Div> {
    let ink = cx.tones().ink;
    h_flex()
        .id(words)
        .role(Role::Tab)
        .aria_label(words)
        .flex_none()
        .h(px(26.0))
        .px(px(10.0))
        .gap(px(6.0))
        .rounded_full()
        .text_color(if is_shown { ink.text } else { ink.faint })
        .choice(is_shown, cx)
        .child(words)
}

/// The bar at the top of a pane, with what can be done in it.
pub fn bar() -> Div {
    h_flex().flex_none().h(px(40.0)).px(px(10.0)).gap(px(6.0))
}

/// A long list of rows of one height, of which only those in view are made.
pub fn rows<V: 'static, E: IntoElement>(
    id: &'static str,
    count: usize,
    cx: &Context<V>,
    row: impl Fn(&mut V, usize, &mut Context<V>) -> E + 'static,
) -> UniformList {
    let visible = cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
        range.map(|index| row(view, index, cx)).collect::<Vec<_>>()
    });
    uniform_list(id, count, visible)
}

/// Follows the mouse while something is dragged.
pub struct DragLabel {
    words: SharedString,
    /// Where it is, seen from the corner of what is dragged, which may be much larger.
    at: Point<Pixels>,
    is_shown: Box<dyn Fn(&App) -> bool>,
}

impl DragLabel {
    /// One that is held a little behind its beginning, for something that was taken at `grip`.
    pub fn new(words: SharedString, grip: Point<Pixels>) -> Self {
        Self { words, at: grip + LABEL, is_shown: Box::new(|_| true) }
    }

    /// Shows it only while something holds.
    pub fn shown_if(self, is_shown: impl Fn(&App) -> bool + 'static) -> Self {
        Self { is_shown: Box::new(is_shown), ..self }
    }
}

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = (self.is_shown)(cx).then(|| drag_label(self.words.clone(), cx));
        div().relative().left(self.at.x).top(self.at.y).children(label)
    }
}

/// Where a label is, seen from the pointer that has it.
pub const LABEL: Point<Pixels> = point(px(-24.0), px(-14.0));

/// The name of what is dragged.
pub fn drag_label(words: SharedString, cx: &App) -> Div {
    let ((ground, around), ink) = (floating(cx), cx.look().tones(Ground::Glass).ink.text);
    div().px(px(10.0)).py(px(5.0)).rounded_full().bg(ground).text_color(ink).shadow(around).child(words)
}

/// How long ago a time was, in its largest unit.
pub fn elapsed(since: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    match now.saturating_sub(since) {
        0..60 => "now".into(),
        seconds @ 60..3600 => format!("{}m", seconds / 60),
        seconds @ 3600..86400 => format!("{}h", seconds / 3600),
        seconds => format!("{}d", seconds / 86400),
    }
}
