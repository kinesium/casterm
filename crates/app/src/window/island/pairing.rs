//! What pairs a phone: a code to point it at, and the ways a phone can come. Over Tailscale it comes from anywhere and
//! encrypted, so the card helps to set that up, and goes over a network that others are in only when the user says so.

use std::path::Path;
use std::time::Duration;

use casterm_proto::{AgentState, Over, Request};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::Deserialize;
use serde_json::Value;

use super::faces::{card, headline};
use super::{Island, Note, Opened};
use crate::ui::{Pill, PillButton, pill};
use crate::window::commands::{ISLAND, ToggleRemote};
use crate::window::hub::{ask, fail, request};
use crate::window::theme::ActiveTones;
use crate::window::{agents, windows};

/// What the daemon says of remote control.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Reach {
    on: bool,
    over: Option<Over>,
    /// The link, and a code of it, while a phone can come by it.
    url: String,
    code: Vec<String>,
    /// Where it works, in words.
    works: String,
    /// How many devices have the page open.
    devices: usize,
    /// Whether this Mac is connected to Tailscale.
    tailscale: bool,
}

pub struct Pairing {
    reach: Reach,
    /// Asks the daemon again and again, for as long as the card is there.
    _following: Task<()>,
}

const ASK_EVERY: Duration = Duration::from_secs(1);

const TAILSCALE: &str = "/Applications/Tailscale.app";
/// Without Homebrew the user gets it from its own page.
const INSTALL_TAILSCALE: &str = "if command -v brew >/dev/null; then brew install --cask tailscale-app && open -a \
                                 Tailscale; else open https://tailscale.com/download/mac; fi";

const MOVED: &str = "Your phone reaches Casterm from anywhere now";

fn turn_on() -> Request {
    Request::RemoteOn { bind: None, tailscale: false, new_code: false }
}

impl Reach {
    fn read(answer: Result<Value, String>) -> Result<Self, String> {
        serde_json::from_value(answer?).map_err(|error| format!("The daemon says something else: {error}"))
    }

    /// How a phone reaches Casterm now. As Tailscale is connected, whoever looks at this gets it over that without being
    /// asked, since nobody but their own devices is there; but not again and again, as it may have been turned off.
    async fn now(had_tailscale: bool, island: &WeakEntity<Island>, cx: &mut AsyncApp) -> Result<Self, String> {
        let mut asks = async |wanted| match island.update(cx, |_, cx| ask(wanted, cx)) {
            Ok(answer) => Self::read(answer.await),
            Err(_) => Err("The window is closed".into()),
        };
        let reach = asks(Request::Remote).await?;
        if reach.on || had_tailscale || !reach.tailscale { Ok(reach) } else { asks(turn_on()).await }
    }
}

impl Pairing {
    pub fn render(&self, focus: &FocusHandle, cx: &mut Context<Island>) -> impl IntoElement + use<> {
        let shown =
            card(px(340.0)).key_context(ISLAND).track_focus(focus).on_key_down(cx.listener(Island::key_in_remote));
        if self.reach.code.is_empty() { self.render_ways(shown, cx) } else { self.render_code(shown, cx) }
    }

    /// The code, and what is to know about where it leads.
    fn render_code(&self, card: Div, cx: &mut Context<Island>) -> Div {
        let (tones, reach) = (*cx.tones(), &self.reach);
        let address = reach.url.trim_start_matches("http://").split('/').next().unwrap_or_default();
        let small = |words: &str| div().text_size(px(12.5)).text_center().child(words.to_owned());
        let works = if reach.over == Some(Over::Tailscale) && reach.devices == 0 {
            format!("{} Get Tailscale on your phone too, and sign in to the same account.", reach.works)
        } else {
            reach.works.clone()
        };
        let is_there = (reach.devices > 0).then(|| {
            let light = agents::light(AgentState::Done, cx);
            h_flex().gap(px(8.0)).mt(px(10.0)).child(light).child(match reach.devices {
                1 => "Your phone is connected".into(),
                devices => format!("{devices} devices are connected"),
            })
        });
        let url = reach.url.clone();
        let copy = pill("copy", "Copy link", Pill::Soft).on_click(cx.listener(move |this, _, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
            this.close(window, cx);
        }));
        let anew = pill("anew", "New code", Pill::Soft).on_click(cx.listener(|this, _, window, cx| {
            let wanted = Request::RemoteOn { bind: None, tailscale: false, new_code: true };
            this.ask_remote(wanted, window, cx);
        }));
        card.items_center()
            .child(headline("Casterm on your phone").mt(px(3.0)).mb(px(12.0)))
            .child(draw(reach.code.clone()).size(px(220.0)))
            .child(small(address).mt(px(10.0)).text_color(tones.ink.faint))
            .children(is_there)
            .child(small(&works).mt(px(8.0)).text_color(tones.ink.soft))
            .child(
                small("Whoever has this code can type into your terminals, until you make a new one.")
                    .mt(px(6.0))
                    .text_color(tones.ink.soft),
            )
            .child(h_flex().mt(px(13.0)).gap(px(7.0)).child(copy).child(anew).child(turn_off(cx)))
            .child(match reach.over {
                Some(Over::Network) => {
                    let line = div().w_full().h(px(1.0)).mt(px(15.0)).mb(px(12.0)).bg(tones.line);
                    v_flex().w_full().child(line).child(self.render_tailscale(Pill::Soft, cx))
                }
                _ => small("Asleep, this Mac cannot be reached. It stays awake on its charger, with the lid open.")
                    .mt(px(12.0))
                    .text_color(tones.ink.faint),
            })
    }

    /// The ways to choose from, while there is none.
    fn render_ways(&self, card: Div, cx: &mut Context<Island>) -> Div {
        let (tones, reach) = (*cx.tones(), &self.reach);
        let waits = reach.on && reach.over == Some(Over::Tailscale);
        let (title, words) = if waits {
            ("Waiting for Tailscale", "Your phone can reach Casterm as soon as Tailscale is connected on this Mac.")
        } else {
            ("Casterm on your phone", "See your agents, answer them and type into your terminals from your phone.")
        };
        let here = pill("here", "Use this network", Pill::Soft)
            .on_click(cx.listener(|this, _, window, cx| this.ask_remote(turn_on(), window, cx)));
        let here =
            way("In this network only", "Nothing to install, but not encrypted: others in it may listen.", here, cx);
        card.child(headline(title).mt(px(3.0)))
            .child(div().text_color(tones.ink.soft).child(words))
            .child(self.render_tailscale(Pill::Main, cx).mt(px(14.0)))
            .child(here.mt(px(14.0)))
            .when(reach.on, |card| card.child(h_flex().mt(px(14.0)).child(turn_off(cx))))
    }

    fn render_tailscale(&self, kind: Pill, cx: &mut Context<Island>) -> Div {
        let turns_on = self.reach.tailscale;
        let (words, act) = if turns_on {
            ("This Mac is connected to Tailscale, and only devices in that network reach it.", "Turn on")
        } else if Path::new(TAILSCALE).exists() {
            ("Connect Tailscale on this Mac, and your phone has a way in from everywhere.", "Open Tailscale")
        } else {
            (
                "Tailscale makes a private network of your own devices. It is free for personal use, and needs an account.",
                "Install Tailscale",
            )
        };
        let button = pill("tailscale", act, kind).on_click(cx.listener(move |this, _, window, cx| {
            if turns_on { this.ask_remote(turn_on(), window, cx) } else { this.set_up_tailscale(window, cx) }
        }));
        way("From anywhere, encrypted", words, button, cx)
    }
}

/// A way for a phone to come, with what there is to say for it and against it.
fn way(title: &'static str, words: &'static str, button: PillButton, cx: &App) -> Div {
    v_flex()
        .w_full()
        .items_start()
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .child(div().mt(px(2.0)).mb(px(9.0)).text_size(px(12.5)).text_color(cx.tones().ink.soft).child(words))
        .child(button)
}

fn turn_off(cx: &mut Context<Island>) -> PillButton {
    pill("off", "Turn off", Pill::Soft).on_click(cx.listener(|this, _, window, cx| {
        request(Request::RemoteOff, cx);
        this.close(window, cx);
    }))
}

/// The code, dark on light as cameras expect it.
fn draw(code: Vec<String>) -> Canvas<()> {
    const QUIET: f32 = 3.0;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let cell = bounds.size.width / (code.len() as f32 + 2.0 * QUIET);
            window.paint_quad(fill(bounds, white()).corner_radii(px(10.0)));
            for (row, cells) in code.iter().enumerate() {
                for (col, _) in cells.bytes().enumerate().filter(|(_, dark)| *dark == b'1') {
                    let at = bounds.origin + point(cell * (col as f32 + QUIET), cell * (row as f32 + QUIET));
                    window.paint_quad(fill(Bounds::new(at, size(cell + px(0.3), cell + px(0.3))), black()));
                }
            }
        },
    )
}

impl Island {
    /// Shows how a phone comes in, or what is still missing for that.
    pub fn show_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unsay(MOVED, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reach = Reach::now(false, &this, cx).await;
            let _ = this.update_in(cx, |this, window, cx| match reach {
                Ok(reach) => {
                    let mut had_tailscale = reach.tailscale;
                    let _following = cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor().timer(ASK_EVERY).await;
                            // While the daemon is away the card stays as it is.
                            let Ok(reach) = Reach::now(had_tailscale, &this, cx).await else { continue };
                            had_tailscale = reach.tailscale;
                            if this.update(cx, |this, cx| this.follow_reach(reach, cx)).is_err() {
                                break;
                            }
                        }
                    });
                    this.open(Opened::Pairing(Pairing { reach, _following }), window, cx);
                }
                Err(error) => fail(error, cx),
            });
        })
        .detach();
    }

    fn shows_remote(&self) -> bool {
        matches!(self.opened, Some(Opened::Pairing(_)))
    }

    /// Tells that a phone needs a new code, unless the user sees it already.
    pub fn remote_moved(&mut self, cx: &mut Context<Self>) {
        if !self.shows_remote() {
            let show = |window: &mut Window, cx: &mut App| window.dispatch_action(Box::new(ToggleRemote), cx);
            self.say(Note::new(MOVED).offering("Show the code", show).that_stays(), cx);
        }
    }

    fn follow_reach(&mut self, reach: Reach, cx: &mut Context<Self>) {
        if let Some(Opened::Pairing(pairing)) = &mut self.opened
            && pairing.reach != reach
        {
            pairing.reach = reach;
            cx.notify();
        }
    }

    fn ask_remote(&mut self, wanted: Request, window: &mut Window, cx: &mut Context<Self>) {
        let answer = ask(wanted, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reach = Reach::read(answer.await);
            let _ = this.update_in(cx, |this, window, cx| match reach {
                Ok(reach) => this.follow_reach(reach, cx),
                Err(error) => {
                    // What went wrong is said where the card is.
                    if this.shows_remote() {
                        this.close(window, cx);
                    }
                    fail(error, cx);
                }
            });
        })
        .detach();
    }

    /// Opens Tailscale, or installs it where the user sees that and can type their password. Remote control goes on once it
    /// is connected.
    fn set_up_tailscale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Opened::Pairing(pairing)) = &self.opened else { return };
        if pairing.reach.code.is_empty() {
            self.ask_remote(Request::RemoteOn { bind: None, tailscale: true, new_code: false }, window, cx);
        }
        if Path::new(TAILSCALE).exists() {
            cx.open_with_system(Path::new(TAILSCALE));
        } else {
            self.close(window, cx);
            windows::install("Tailscale", INSTALL_TAILSCALE, self.around.pane, cx);
        }
    }

    fn key_in_remote(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.close(window, cx);
            cx.stop_propagation();
        }
    }
}
