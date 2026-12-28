//! What a container writes, or all of a project, as it comes. It stays at the end for as long as nobody reads further up.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

use casterm_containers::{Color, Ink, Line, Log, MOST, Of};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{EditorState, RopeExt, TextDecoration, TextDecorationCollection};
use gpui_kit::*;
use jiff::SignedDuration;

use crate::panes::editor::change;
use crate::ui::{nothing, reading};
use crate::window::hub::{fail, last_of};
use crate::window::theme::{self, ActiveTones, terminal_colors};

pub struct LogView {
    of: Of,
    /// Who writes into it, where that are several, as each line names them.
    names: Vec<String>,
    lines: VecDeque<Line>,
    editor: Entity<EditorState>,
    colors: TextDecorationCollection,
    /// Whether each line says when it was written.
    has_times: bool,
    /// Whether the end shows, and how far the text was scrolled as that was so.
    is_at_end: bool,
    scrolled: f64,
    /// What reads it, whether that has read more than shows, and whether it goes on, which ends with those that write.
    log: Option<Log>,
    has_news: bool,
    is_followed: bool,
    began: Option<Instant>,
    _follow: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// Between two times that what came is drawn, and between two that it is begun with.
const DRAWS_AFTER: Duration = Duration::from_millis(80);
const BEGINS_AGAIN: Duration = Duration::from_secs(2);
/// How many lines more than are kept may be there, so that not each new one moves all of them.
const SPARE: usize = 500;
/// Further down than any text goes, which stops at its end.
const END: f64 = -1e12;

impl LogView {
    pub fn new(of: Of, names: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let editor = EditorState::new(window, cx).language("text").line_number(false).folding(false);
            editor.scroll_beyond_last_line(Some(0))
        });
        let colors = editor.update(cx, |editor, cx| {
            editor.set_soft_wrap(true, window, cx);
            editor.create_decorations_collection(Vec::new(), cx)
        });
        let subscriptions = [
            cx.observe(&editor, |this, _, cx| this.look_where(cx)),
            theme::on_change(cx, |this, cx| this.colors.set(this.written(cx).1, cx)),
        ];
        let mut log = Self {
            of,
            names,
            lines: VecDeque::new(),
            editor,
            colors,
            has_times: false,
            is_at_end: true,
            scrolled: 0.0,
            log: None,
            has_news: false,
            is_followed: false,
            began: None,
            _follow: Task::ready(()),
            _subscriptions: subscriptions,
        };
        log.follow(cx);
        log
    }

    pub fn is_at_end(&self) -> bool {
        self.is_at_end
    }

    pub fn has_times(&self) -> bool {
        self.has_times
    }

    /// Goes on where it ended, if something writes into it again.
    pub fn go_on(&mut self, names: Vec<String>, writes: bool, window: &mut Window, cx: &mut Context<Self>) {
        // One that is gone keeps its color.
        let new: Vec<String> = names.into_iter().filter(|name| !self.names.contains(name)).collect();
        if !new.is_empty() {
            self.names.extend(new);
            self.write_anew(window, cx);
        }
        if writes && !self.is_followed {
            self.follow(cx);
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        self.is_followed = true;
        let since = self.lines.iter().filter_map(|line| line.time).max();
        // One that ends at once each time is not asked for without a pause.
        let pause = self.began.map_or(Duration::ZERO, |began| BEGINS_AGAIN.saturating_sub(began.elapsed()));
        self.began = Some(Instant::now() + pause);
        let of = self.of.clone();
        self._follow = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let following = cx.background_spawn(async move { Log::follow(&of, since) }).await;
            let grows = following.as_ref().ok().map(|log| log.grows.clone());
            let known = this.update(cx, |this, cx| match following {
                Ok(log) => this.log = Some(log),
                Err(trouble) => fail(trouble, cx),
            });
            while known.is_ok()
                && let Some(grows) = &grows
                && grows.recv_async().await.is_ok()
            {
                if this.update(cx, |this, cx| this.has_news(cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(DRAWS_AFTER).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.is_followed = false;
                this.has_news(cx);
            });
        });
    }

    fn has_news(&mut self, cx: &mut Context<Self>) {
        self.has_news = true;
        cx.notify();
    }

    /// Adds lines at the end, and lets go of the first ones where there are too many.
    fn add(&mut self, mut lines: VecDeque<Line>, window: &mut Window, cx: &mut Context<Self>) {
        lines.retain(|line| !is_there(&self.lines, line));
        if lines.is_empty() {
            return;
        }
        let count = self.lines.len() + lines.len();
        let gone = if count > MOST + SPARE { count - MOST } else { 0 };
        if gone >= self.lines.len() || comes_late(&self.lines, &lines) {
            self.lines.extend(lines);
            in_order(&mut self.lines);
            self.lines.drain(..gone);
            return self.write_anew(window, cx);
        }
        let (mut text, mut colors) = (String::new(), Vec::new());
        for line in &lines {
            text.push('\n');
            self.write(line, &mut text, &mut colors, cx);
        }
        self.lines.drain(..gone);
        self.lines.extend(lines);
        let is_at_end = self.is_at_end;
        let start = self.editor.update(cx, |editor, cx| {
            let (end, cut) = (editor.text().len(), editor.text().line_start_offset(gone));
            let cuts = (cut > 0).then(|| (0..cut, String::new()));
            // It is only the user who may not change it.
            editor.set_readonly(false, cx);
            change(editor, cuts.into_iter().chain([(end..end, text)]).collect(), window, cx);
            editor.set_readonly(true, cx);
            if is_at_end {
                editor.set_scroll_y_f64(END, cx);
            }
            end - cut
        });
        let colors = colors.into_iter().map(|(range, style): (Range<usize>, _)| {
            TextDecoration::new(start + range.start..start + range.end, style)
        });
        self.colors.append(colors.collect(), cx);
        cx.notify();
    }

    /// Puts all lines into the editor as they are written now.
    fn write_anew(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, colors) = self.written(cx);
        let is_at_end = self.is_at_end;
        self.editor.update(cx, |editor, cx| {
            let to = if is_at_end { END } else { editor.scroll_y_f64() };
            editor.set_value(text, window, cx);
            editor.set_scroll_y_f64(to, cx);
        });
        self.colors.set(colors, cx);
        cx.notify();
    }

    fn written(&self, cx: &App) -> (String, Vec<TextDecoration>) {
        let (mut text, mut colors) = (String::new(), Vec::new());
        for (index, line) in self.lines.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            self.write(line, &mut text, &mut colors, cx);
        }
        (text, colors.into_iter().map(|(range, style)| TextDecoration::new(range, style)).collect())
    }

    /// Writes a line behind a text, with its colors by where they are in that.
    fn write(&self, line: &Line, text: &mut String, colors: &mut Vec<(Range<usize>, HighlightStyle)>, cx: &App) {
        let ink = |color: Hsla| HighlightStyle { color: Some(color), ..HighlightStyle::default() };
        let faint = ink(cx.tones().ink.faint);
        if let Some(time) = line.clock().filter(|_| self.has_times) {
            colors.push((text.len()..text.len() + time.len(), faint));
            text.push_str(&time);
            text.push_str("  ");
        }
        if let Some(name) = &line.of {
            let theme = cx.theme();
            let hues = [theme.blue, theme.magenta, theme.cyan, theme.green, theme.yellow];
            let at = self.names.iter().position(|known| known == name).unwrap_or(0);
            let width = self.names.iter().map(|name| short(name).len()).max().unwrap_or(0);
            let name = short(name);
            colors.push((text.len()..text.len() + name.len(), ink(hues[at % hues.len()])));
            text.push_str(&format!("{name:width$}  "));
        }
        let start = text.len();
        text.push_str(&line.text);
        if line.time.is_none() {
            // It is docker that says this.
            colors.push((start..text.len(), faint));
        }
        let parts = line.parts.iter();
        colors.extend(parts.map(|(range, ink)| (start + range.start..start + range.end, style(ink, cx))));
    }

    /// Finds out whether the end shows, once someone has scrolled.
    fn look_where(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let scrolled = editor.scroll_y_f64();
        if self.scrolled == scrolled {
            return;
        }
        self.scrolled = scrolled;
        let line = editor.line_height().map_or(0.0, f64::from);
        let below = editor.content_height_f64() + scrolled - f64::from(editor.input_bounds().size.height);
        let is_at_end = below < line;
        if self.is_at_end != is_at_end {
            self.is_at_end = is_at_end;
            cx.notify();
        }
    }

    pub fn go_to_end(&mut self, cx: &mut Context<Self>) {
        self.is_at_end = true;
        self.editor.update(cx, |editor, cx| editor.set_scroll_y_f64(END, cx));
        cx.notify();
    }

    pub fn show_times(&mut self, has_times: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.has_times = has_times;
        self.write_anew(window, cx);
    }

    /// What the user has selected of it, or else its end: of what some of those that write into it wrote, if they did.
    pub fn told(&self, of: &[String], cx: &App) -> String {
        let selected = self.editor.read(cx).selected_text().to_string();
        if !selected.trim().is_empty() {
            return selected;
        }
        let is_theirs = |line: &&Line| line.of.as_ref().is_some_and(|name| of.contains(name));
        let has_theirs = self.lines.iter().any(|line| is_theirs(&line));
        let lines = self.lines.iter().filter(|line| !has_theirs || is_theirs(line)).map(|line| match &line.of {
            Some(name) => format!("{}: {}", short(name), line.text),
            None => line.text.clone(),
        });
        last_of(lines.collect::<Vec<_>>().iter().map(String::as_str))
    }
}

/// Whether a line is there already, as docker tells of one again when it is asked anew, or as its container starts.
fn is_there(lines: &VecDeque<Line>, line: &Line) -> bool {
    if line.time.is_none() {
        return lines.back() == Some(line);
    }
    let own = lines.iter().rev().filter(|known| known.of == line.of && known.time.is_some());
    own.take_while(|known| known.time >= line.time).any(|known| known == line)
}

/// Whether some lines were written before those that are there. Of a project, docker tells what was before container by
/// container; what is only some moments late stays where it came.
fn comes_late(lines: &VecDeque<Line>, new: &VecDeque<Line>) -> bool {
    const LATE: SignedDuration = SignedDuration::from_secs(1);
    let times = |lines: &VecDeque<Line>| lines.iter().filter_map(|line| line.time).collect::<Vec<_>>();
    let mut last = times(lines).into_iter().max();
    times(new).into_iter().any(|time| {
        let is_late = last.is_some_and(|last| last.duration_since(time) > LATE);
        last = last.max(Some(time));
        is_late
    })
}

/// Puts lines in the order in which they were written. What docker says itself stays behind the line it came after.
fn in_order(lines: &mut VecDeque<Line>) {
    let mut last = None;
    let timed = lines.drain(..).map(|line| {
        last = line.time.or(last);
        (last, line)
    });
    let mut timed: Vec<_> = timed.collect();
    timed.sort_by_key(|(time, _)| *time);
    lines.extend(timed.into_iter().map(|(_, line)| line));
}

/// The name of a container among its project's, of which most services have only one.
fn short(name: &str) -> &str {
    name.strip_suffix("-1").unwrap_or(name)
}

/// The look a program gave to a part of what it wrote, with the colors that terminals have here.
fn style(ink: &Ink, cx: &App) -> HighlightStyle {
    let named = terminal_colors(cx);
    let painted = |[red, green, blue]: [u8; 3]| Hsla::from(rgb(u32::from_be_bytes([0, red, green, blue])));
    let color = |color: Color| match color {
        Color::Named(index) => painted(named.ansi[usize::from(index) % named.ansi.len()]),
        Color::Rgb(parts) => painted(parts),
    };
    let (mut front, mut ground) = (ink.color.map(color), ink.ground.map(color));
    if ink.is_inverse {
        let plain = (painted(named.background), painted(named.foreground));
        (front, ground) = (Some(ground.unwrap_or(plain.0)), Some(front.unwrap_or(plain.1)));
    }
    HighlightStyle {
        color: front,
        background_color: ground,
        font_weight: ink.is_bold.then_some(FontWeight::BOLD),
        font_style: ink.is_italic.then_some(FontStyle::Italic),
        underline: ink.is_underlined.then(|| UnderlineStyle { thickness: px(1.0), ..UnderlineStyle::default() }),
        fade_out: ink.is_faint.then_some(0.4),
        ..HighlightStyle::default()
    }
}

impl Render for LogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Only here, so that what nobody sees costs nothing.
        if std::mem::take(&mut self.has_news)
            && let Some(log) = &self.log
        {
            let lines = log.take();
            self.add(lines, window, cx);
        }
        self.look_where(cx);
        match self.lines.is_empty() {
            true => nothing("Nothing was written yet", cx).into_any_element(),
            false => reading(&self.editor, cx).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use casterm_containers::Line;

    use super::{comes_late, in_order, is_there};

    fn line(of: &str, second: Option<u32>, text: &str) -> Line {
        let time = second.map(|second| format!("2026-12-28T03:00:{second:02}Z").parse().unwrap());
        Line { time, of: Some(of.into()), text: text.into(), parts: Vec::new() }
    }

    #[test]
    fn what_several_wrote_is_in_the_order_they_did() {
        let lines = |of: &[(&str, Option<u32>, &str)]| {
            of.iter().map(|(of, second, text)| line(of, *second, text)).collect::<VecDeque<Line>>()
        };
        let first = lines(&[("a", Some(3), "a3"), ("a", Some(7), "a7")]);
        let late = lines(&[("b", Some(1), "b1"), ("b", None, "b ended"), ("b", Some(5), "b5")]);
        assert!(comes_late(&first, &late) && !comes_late(&first, &lines(&[("b", Some(6), "b6"), ("b", None, "x")])));
        let mut all: VecDeque<Line> = first.iter().chain(&late).cloned().collect();
        in_order(&mut all);
        assert_eq!(all.iter().map(|line| line.text.as_str()).collect::<Vec<_>>(), ["b1", "b ended", "a3", "b5", "a7"]);
        assert!(comes_late(&VecDeque::new(), &first.into_iter().chain(late).collect()));
    }

    #[test]
    fn a_line_that_is_told_of_again_is_there_once() {
        let lines: VecDeque<Line> = [line("a", Some(3), "x"), line("b", Some(9), "y"), line("a", Some(4), "z")].into();
        assert!(is_there(&lines, &line("a", Some(3), "x")) && is_there(&lines, &line("b", Some(9), "y")));
        assert!(!is_there(&lines, &line("b", Some(3), "x")) && !is_there(&lines, &line("a", Some(5), "x")));
        // What docker says itself has no time.
        let says = |text: &str| line("a", None, text);
        assert!(
            !is_there(&lines, &says("z")) && is_there(&[says("no such container")].into(), &says("no such container"))
        );
    }
}
