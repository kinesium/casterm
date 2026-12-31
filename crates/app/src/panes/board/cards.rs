//! The board of a user without kalfa, or one in a file of its own: a kanban board over its Markdown file. A card can be
//! handed to an agent, which works on it in a tab of its own.

use std::path::PathBuf;
use std::time::Duration;

use casterm_paper::board::{Board, Card, Column};
use casterm_proto::Request;
use casterm_proto::request::NewAgent;
use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::held::{self, Hand, Holds, Stands, carried};
use super::{branch_for, look};
use crate::ui::icon_button;
use crate::window::hub::{fail, request};
use crate::window::theme::ActiveTones;

pub struct Cards {
    path: PathBuf,
    board: Board,
    editing: Option<Editing>,
    /// The column whose new card is being written.
    adding: Option<(usize, Entity<InputState>, Subscription)>,
    hand: Hand<DraggedCard>,
    focus: FocusHandle,
    _watch: Task<()>,
    _quits: Subscription,
}

/// A card that is being written.
struct Editing {
    place: (usize, usize),
    /// What it said before, by which it is found again if it moved meanwhile.
    old: String,
    input: Entity<TextareaState>,
    _events: Subscription,
}

#[derive(Clone, PartialEq)]
pub struct DraggedCard {
    from: (usize, usize),
    card: Card,
}

const SETTLES: Duration = Duration::from_millis(60);

impl Cards {
    pub fn new(path: PathBuf, focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        // Watched from the start, so its folder must be there.
        let _ = path.parent().map(std::fs::create_dir_all);
        let this = cx.weak_entity();
        let watch = crate::watch::file(&path, SETTLES, cx, move |cx| {
            let _ = this.update(cx, |this, cx| this.load(cx));
        });
        let mut pane = Self {
            path,
            board: Board::default(),
            editing: None,
            adding: None,
            hand: Hand::new(),
            focus,
            _watch: watch,
            _quits: cx.on_app_quit(|this, cx| {
                this.finish(cx);
                async {}
            }),
        };
        pane.load(cx);
        pane
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        match Board::load(&self.path) {
            Ok(board) => self.board = board,
            Err(error) => fail(format!("{error:#}"), cx),
        }
        cx.notify();
    }

    /// Changes the board as it is in its file now, so nothing an agent wrote meanwhile is lost.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Board)) {
        let changed = Board::load(&self.path).and_then(|mut board| {
            change(&mut board);
            board.save(&self.path)?;
            Ok(board)
        });
        match changed {
            Ok(board) => self.board = board,
            Err(error) => fail(format!("{error:#}"), cx),
        }
        cx.notify();
    }

    fn add(&mut self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("What needs doing?"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, move |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let more = this.adding.as_ref().is_some_and(|(_, input, _)| !input.read(cx).value().trim().is_empty());
                this.finish(cx);
                if more {
                    this.add(column, window, cx);
                }
            }
            // The window loses the focus too, as while something is copied from another app.
            InputEvent::Blur if window.is_window_active() => this.finish(cx),
            _ => {}
        });
        self.adding = Some((column, input, events));
        cx.notify();
    }

    fn edit(&mut self, place: (usize, usize), window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.board.columns.get(place.0).and_then(|column| column.cards.get(place.1)) else { return };
        let old = card.text.clone();
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 12).default_value(old.clone()));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { secondary: true, .. } => this.finish(cx),
            InputEvent::Blur if window.is_window_active() => this.finish(cx),
            _ => {}
        });
        self.editing = Some(Editing { place, old, input, _events: events });
        cx.notify();
    }

    /// Keeps what was written, on a card or for a new one.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some((column, input, _)) = self.adding.take() {
            let text = input.read(cx).value().trim().to_owned();
            if !text.is_empty() {
                self.change(cx, |board| {
                    if let Some(column) = board.columns.get_mut(column) {
                        column.cards.push(Card { done: false, text });
                    }
                });
            }
        }
        if let Some(Editing { old, input, .. }) = self.editing.take() {
            let text = input.read(cx).value().trim().to_owned();
            if !text.is_empty() && text != old {
                self.change(cx, |board| {
                    let mut cards = board.columns.iter_mut().flat_map(|column| &mut column.cards);
                    if let Some(card) = cards.find(|card| card.text == old) {
                        card.text = text;
                    }
                });
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && (self.adding.is_some() || self.editing.is_some()) {
            // A card that was only begun is given up; one that was there keeps what was written on it.
            self.adding = None;
            self.finish(cx);
            self.focus.focus(window, cx);
        }
    }

    fn render_column(&self, index: usize, column: &Column, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cards: Vec<AnyElement> =
            column.cards.iter().enumerate().map(|(place, card)| self.render_card((index, place), card, cx)).collect();
        let count = cards.len();
        let adding = self.adding.as_ref().filter(|(column, ..)| *column == index).map(|(_, input, _)| input.clone());
        let add = icon_button("add", IconName::Plus, "Add a card")
            .on_click(cx.listener(move |this, _, window, cx| this.add(index, window, cx)));
        look::column(&column.name, count, Some(add), cx).child(
            look::cards(index)
                .children(cards)
                .children(adding.map(|input| Input::new(&input).text_color(cx.tones().ink.text).small())),
        )
    }

    /// Hands a card to an agent, which begins to work on it.
    fn hand_over(&mut self, place: (usize, usize), card: &Card, worktree: bool, cx: &mut Context<Self>) {
        let worktree = worktree.then(|| branch_for(card.title()));
        request(Request::NewAgent(NewAgent { prompt: Some(card.text.clone()), worktree, ..NewAgent::default() }), cx);
        if self.board.columns.len() > 2 && place.0 == 0 {
            self.change(cx, |board| board.move_card(place, (1, usize::MAX)));
        }
    }

    fn render_card(&self, place: (usize, usize), card: &Card, cx: &mut Context<Self>) -> AnyElement {
        if let Some(editing) = self.editing.as_ref().filter(|editing| editing.place == place) {
            return Textarea::new(&editing.input).text_color(cx.tones().ink.text).into_any_element();
        }
        let (view, own, dragged) = (cx.entity(), card.clone(), DraggedCard { from: place, card: card.clone() });
        let shown = self
            .face(&dragged, cx)
            // Work that has not begun can be handed over.
            .when(place.0 == 0 && self.board.columns.len() > 2, |it| {
                let (this, card) = (cx.entity(), card.clone());
                it.child(look::offer("Hand to an agent", IconName::Bot, cx).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    this.update(cx, |this, cx| this.hand_over(place, &card, false, cx));
                }))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.edit(place, window, cx)));
        carried(shown, dragged, self, cx)
            .drag_over::<DraggedCard>(|card, _, _, cx| card.border_t_2().border_color(cx.tones().accent))
            .on_drop(cx.listener(move |this, dragged: &DraggedCard, _, cx| {
                let from = dragged.from;
                cx.stop_propagation();
                this.change(cx, |board| board.move_card(from, place));
            }))
            .context_menu(move |menu, _, _| {
                let hand = |worktree: bool| {
                    let (view, card) = (view.clone(), own.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.hand_over(place, &card, worktree, cx));
                    }
                };
                let delete = view.clone();
                menu.item(PopupMenuItem::new("Hand to an agent").on_click(hand(false)))
                    .item(PopupMenuItem::new("Hand to an agent in a new worktree").on_click(hand(true)))
                    .separator()
                    .item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
                        delete.update(cx, |this, cx| {
                            this.change(cx, |board| {
                                let cards = board.columns.get_mut(place.0).map(|column| &mut column.cards);
                                if let Some(cards) = cards.filter(|cards| place.1 < cards.len()) {
                                    cards.remove(place.1);
                                }
                            });
                        });
                    }))
            })
            .into_any_element()
    }
}

impl Holds for Cards {
    type Card = DraggedCard;

    fn hand(&self) -> &Hand<DraggedCard> {
        &self.hand
    }

    fn hand_mut(&mut self) -> &mut Hand<DraggedCard> {
        &mut self.hand
    }

    fn face(&self, DraggedCard { from, card }: &DraggedCard, cx: &App) -> Stateful<Div> {
        look::card(format!("card-{}-{}", from.0, from.1), card.title().to_owned(), card.details(), cx)
            .when(card.done, |it| it.text_color(cx.tones().ink.faint))
    }

    /// Each takes any card, also its own to its end.
    fn stands(&self, _: &DraggedCard, _: usize, _: &App) -> Stands {
        Stands::Takes(None)
    }

    fn put_down(&mut self, dragged: DraggedCard, column: usize, cx: &mut Context<Self>) {
        self.change(cx, |board| board.move_card(dragged.from, (column, usize::MAX)));
    }
}

impl Focusable for Cards {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Cards {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let columns: Vec<_> = self
            .board
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| self.render_column(index, column, cx).into_any_element())
            .collect();
        held::board(self, columns, window, cx).track_focus(&self.focus).on_key_down(cx.listener(Self::key))
    }
}
