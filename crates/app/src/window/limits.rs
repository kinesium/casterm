//! The limits of the accounts that agents run on, below the sessions: of each account the one that is closest to running
//! out, as its agents say. They share what they know, so any of them knows it, also one that does nothing.

use std::time::UNIX_EPOCH;

use casterm_proto::{Limit, State};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::theme::ActiveTones;

/// More accounts than this are not worth the room, and the first ones are the ones to know of.
const MOST: usize = 3;
/// From how much on, in percent, a limit is something to think of, and to act on. Castro's own bars turn at the same.
const NEARS: u16 = 60;
const ENDS: u16 = 85;

const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;

/// Of each account the limit that is closest to running out, those first that are the closest. One that has begun anew
/// since it was told is nothing any more.
fn tightest(state: &State, now: u64) -> Vec<Limit> {
    let mut known: Vec<Limit> = Vec::new();
    for limit in state.panes.values().filter_map(|pane| pane.agent.as_ref()?.limit.as_ref()) {
        if limit.resets.is_some_and(|at| at <= now) {
            continue;
        }
        match known.iter_mut().find(|it| it.account == limit.account) {
            // An agent that knows of less has not heard yet, as a limit is only ever used further.
            Some(it) if it.used < limit.used => *it = limit.clone(),
            Some(_) => {}
            None => known.push(limit.clone()),
        }
    }
    known.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.account.cmp(&b.account)));
    known.truncate(MOST);
    known
}

/// How long it is until then, as briefly as is clear.
fn until(then: u64, now: u64) -> String {
    let minutes = then.saturating_sub(now).div_ceil(60);
    match then.saturating_sub(now) {
        0..HOUR => format!("{minutes}m"),
        HOUR..DAY => format!("{}h {:02}m", minutes / 60, minutes % 60),
        left => format!("{}d {}h", left / DAY, left % DAY / HOUR),
    }
}

pub fn render(state: &State, cx: &App) -> Option<impl IntoElement + use<>> {
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    let limits = tightest(state, now);
    let tones = *cx.tones();
    let rows: Vec<_> =
        limits
            .into_iter()
            .enumerate()
            .map(|(index, limit)| {
                let Limit { account, window, used, resets } = limit;
                let (ink, light) = match used {
                    ENDS.. => (tones.failed.ink, tones.failed.light),
                    NEARS.. => (tones.asks.ink, tones.asks.light),
                    _ => (tones.ink.soft, tones.ink.soft),
                };
                let left = resets.map(|at| until(at, now));
                let tip = left.as_ref().map(|left| format!(", which begins anew in {left}")).unwrap_or_default();
                let tip = SharedString::from(format!("{account} has used {used}% of its {window} limit{tip}"));
                v_flex()
                    .id(("limit", index))
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .line_height(px(16.0))
                            .child(div().flex_1().min_w_0().truncate().text_color(tones.ink.soft).child(account))
                            .child(window)
                            .child(div().text_color(ink).child(format!("{used}%")))
                            .children(left),
                    )
                    .child(
                        div().h(px(3.0)).w_full().rounded_full().bg(tones.ink.faint.opacity(0.5)).child(
                            div().h_full().rounded_full().bg(light).w(relative(f32::from(used.min(100)) / 100.0)),
                        ),
                    )
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .collect();
    (!rows.is_empty()).then(|| v_flex().flex_none().gap(px(8.0)).px(px(16.0)).pt(px(10.0)).pb(px(6.0)).children(rows))
}

#[cfg(test)]
mod tests {
    use casterm_proto::{Agent, Limit, Pane, PaneContent, State};

    use super::{DAY, HOUR, tightest, until};

    fn limit(account: &str, window: &str, used: u16, resets: Option<u64>) -> Option<Limit> {
        Some(Limit { account: account.into(), window: window.into(), used, resets })
    }

    fn state(limits: Vec<Option<Limit>>) -> State {
        let pane = |(id, limit): (usize, Option<Limit>)| {
            let id = id as u64;
            let agent = Agent {
                name: "castro".into(),
                state: Default::default(),
                message: None,
                ask: None,
                progress: None,
                since: 0,
                resume: None,
                limit,
            };
            let content = PaneContent::Debug;
            (id, Pane { id, content, title: String::new(), cwd: "/".into(), agent: Some(agent), exited: None })
        };
        State { panes: limits.into_iter().enumerate().map(pane).collect(), ..State::default() }
    }

    #[test]
    fn each_account_has_the_limit_that_is_closest_to_running_out() {
        let limits = vec![
            limit("work", "5h", 40, Some(200)),
            limit("home", "week", 62, Some(500)),
            None,
            limit("work", "week", 55, Some(500)),
            // What this one says was so before the limit began anew.
            limit("home", "5h", 97, Some(100)),
        ];
        let shown: Vec<_> = tightest(&state(limits), 100).into_iter().map(|it| (it.account, it.window)).collect();
        assert_eq!(shown, [("home".into(), "week".into()), ("work".into(), "week".to_string())]);
        assert!(tightest(&state(vec![None]), 0).is_empty());
    }

    #[test]
    fn the_time_until_then_is_as_brief_as_is_clear() {
        let of = |left| until(1000 + left, 1000);
        assert_eq!([of(30), of(59 * 60), of(HOUR), of(2 * HOUR + 605)], ["1m", "59m", "1h 00m", "2h 11m"]);
        assert_eq!([of(DAY), of(4 * DAY + 3 * HOUR + 5)], ["1d 0h", "4d 3h"]);
    }
}
