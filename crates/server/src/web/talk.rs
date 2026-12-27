//! An agent's conversation on a phone: what of it is new as the agent goes on, and the rest as the phone asks for it.

use casterm_proto::PaneId;
use flume::Sender;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::block_in_place;

use super::Line;
use crate::conversation::{Changed, Followed, Part, What, file_of};
use crate::core::{Core, Message};
use crate::socket::Reader;

/// At least so many parts are sent first, from where the turn they are in begins, unless that is much further back.
const FIRST: usize = 60;
const MOST_FIRST: usize = 240;

/// What a phone asks for.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Wish {
    /// Whether the user looks at the conversation, for whom the agent's news is seen then.
    Looks(bool),
    /// What came before the first part it has.
    Earlier,
    /// All there is to a part.
    Part(String),
}

pub(super) async fn serve(mut line: Line, pane: PaneId, core: Sender<Message>) {
    let place = move |core: &mut Core| {
        let pane = core.state.panes.get(&pane)?;
        Some((file_of(pane.agent.as_ref()?)?, pane.cwd.clone()))
    };
    let Ok(Some((file, cwd))) = Core::then(&core, place).await else { return };
    let Ok(mut followed) = Followed::new(&file, cwd) else { return };
    let reader = Reader::new(pane, core);
    let mut first = 0;
    loop {
        // An agent that has only started has written nothing yet.
        let changed = block_in_place(|| followed.read()).unwrap_or(Changed::Parts([].into()));
        let parts = followed.parts();
        let news = match changed {
            Changed::Parts(changed) => {
                let changed: Vec<&Part> = changed.range(first..).filter_map(|at| parts.get(*at)).collect();
                (!changed.is_empty()).then(|| json!({ "parts": changed }))
            }
            Changed::All | Changed::Lost => {
                first = start(parts);
                Some(json!({ "anew": true, "earlier": first, "parts": parts[first..] }))
            }
        };
        if let Some(news) = news
            && !line.tell(&news).await
        {
            return;
        }
        loop {
            tokio::select! {
                () = followed.changed() => break,
                wish = line.next() => {
                    let Some(wish) = wish else { return };
                    let answer = match wish.to_text().ok().and_then(|wish| serde_json::from_str(wish).ok()) {
                        Some(Wish::Looks(looks)) => {
                            reader.looks(looks).await;
                            Value::Null
                        }
                        Some(Wish::Earlier) => {
                            let before = json!({ "before": followed.parts()[..first] });
                            first = 0;
                            before
                        }
                        Some(Wish::Part(part)) => match block_in_place(|| followed.detail(&part)) {
                            Ok(detail) => json!({ "detail": detail }),
                            Err(_) => json!({ "detail": { "id": part, "call": "It is no longer there" } }),
                        },
                        None => Value::Null,
                    };
                    if !answer.is_null() && !line.tell(&answer).await {
                        return;
                    }
                }
            }
        }
    }
}

/// Where what is sent first begins.
fn start(parts: &[Part]) -> usize {
    let (oldest, latest) = (parts.len().saturating_sub(MOST_FIRST), parts.len().saturating_sub(FIRST));
    let begins = parts[oldest..latest].iter().rposition(|part| matches!(part.what, What::You { .. }));
    begins.map_or(oldest, |at| oldest + at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_with_a_turn_that_is_not_far_back() {
        let part = |what| Part { id: String::new(), at: 0, ends: false, what };
        let conversation = |turns: &[usize]| {
            let turn = |parts: &usize| {
                let said = (1..*parts).map(|_| What::Note { note: String::new() });
                std::iter::once(What::You { you: String::new(), pictures: 0 }).chain(said).collect::<Vec<_>>()
            };
            turns.iter().flat_map(turn).map(part).collect::<Vec<_>>()
        };
        assert_eq!(start(&[]), 0);
        assert_eq!(start(&conversation(&[10, 20])), 0);
        assert_eq!(start(&conversation(&[100, 50, 30, 40])), 150);
        assert_eq!(start(&conversation(&[100, 1000])), 860);
    }
}
