//! What agents ask that waits for the user's word, or takes longer than a tool may wait. They are told to ask the same
//! again then, and one that does hears of the first rather than having it done twice.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use flume::Sender;
use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};

use crate::core::{Answer, Core, Message};

/// What became of something that was asked, once it is known.
type Told = Option<Result<Value, String>>;

#[derive(Default)]
pub(crate) struct Asks {
    /// Take the user's word on what waits for it.
    undecided: HashMap<u64, oneshot::Sender<bool>>,
    /// Tell those that listen, and one that asks the same again, what they have not heard yet, by what they asked.
    unheard: HashMap<String, (u64, Tells)>,
}

/// Tells whoever asked what became of it.
#[derive(Clone)]
pub(crate) struct Tells(Arc<watch::Sender<Told>>);

/// Something that was asked, to those who wait for it.
pub(crate) struct Asked {
    id: u64,
    told: watch::Receiver<Told>,
}

/// An agent that was told to ask again does so within this time. After that nobody waits for the user's word any more.
const ASKS_AGAIN_WITHIN: Duration = Duration::from_secs(120);

impl Asks {
    /// What was asked in the same words, if its answer was not heard yet.
    pub fn again(&self, what: &str) -> Option<Asked> {
        let (id, tells) = self.unheard.get(what)?;
        Some(Asked { id: *id, told: tells.0.subscribe() })
    }

    /// Takes something new, by a number of its own.
    pub fn begin(&mut self, id: u64, what: String) -> (Tells, Asked) {
        let (tell, told) = watch::channel(None);
        let tells = Tells(Arc::new(tell));
        self.unheard.insert(what, (id, tells.clone()));
        (tells, Asked { id, told })
    }

    /// Has something wait for the user's word, and gives what brings that.
    pub fn wait(&mut self, id: u64) -> oneshot::Receiver<bool> {
        let (word, decided) = oneshot::channel();
        self.undecided.insert(id, word);
        decided
    }

    /// Takes the user's word.
    pub fn decide(&mut self, id: u64, agrees: bool) -> Result<()> {
        let word = self.undecided.remove(&id).ok_or_else(|| anyhow!("it waits no more"))?;
        let _ = word.send(agrees);
        Ok(())
    }

    /// Takes note that something waits no more, whoever ended that.
    pub fn is_decided(&mut self, id: u64) {
        self.undecided.remove(&id);
    }

    fn heard(&mut self, id: u64) {
        self.unheard.retain(|_, (known, _)| *known != id);
    }
}

impl Tells {
    /// The user's word, or nothing once no agent has listened for it for a while.
    pub async fn word(&self, mut word: oneshot::Receiver<bool>) -> Option<bool> {
        loop {
            tokio::select! {
                word = &mut word => return word.ok(),
                () = self.0.closed() => {}
            }
            tokio::select! {
                word = &mut word => return word.ok(),
                () = tokio::time::sleep(ASKS_AGAIN_WITHIN) => {}
            }
            if self.0.is_closed() {
                return None;
            }
        }
    }

    /// Tells what became of it, and forgets that after a while: whoever asks the same then wants to know how it is then.
    pub async fn tell(
        self,
        id: u64,
        told: Result<Value, String>,
        core: &Sender<Message>,
        of: fn(&mut Core) -> &mut Asks,
    ) {
        self.0.send_replace(Some(told));
        tokio::time::sleep(ASKS_AGAIN_WITHIN).await;
        let _ = Core::then(core, move |core| of(core).heard(id)).await;
    }
}

impl Core {
    /// Answers whoever asks for as long as they are there: the work ends with them.
    pub(crate) fn answer_while_heard(
        &self,
        work: impl Future<Output = Result<Value>> + Send + 'static,
        mut answer: Answer,
    ) {
        self.runtime.spawn(async move {
            tokio::select! {
                done = work => drop(answer.send(done.map_err(|error| format!("{error:#}")))),
                () = answer.closed() => {}
            }
        });
    }

    /// Waits for what was asked, but not longer than whoever asks may. `undecided` is what they hear then of something
    /// that waits for the user.
    pub(crate) async fn hear(
        core: &Sender<Message>,
        of: fn(&mut Self) -> &mut Asks,
        mut asked: Asked,
        waits: Duration,
        undecided: &str,
    ) -> Result<Value> {
        let heard = tokio::time::timeout(waits, asked.told.wait_for(Option::is_some)).await;
        let id = asked.id;
        if let Ok(heard) = heard.map(|heard| heard.ok().and_then(|heard| heard.clone())) {
            Self::then(core, move |core| of(core).heard(id)).await?;
            return heard.unwrap_or_else(|| Err("the daemon is ending".into())).map_err(|error| anyhow!(error));
        }
        let is_undecided = Self::then(core, move |core| of(core).undecided.contains_key(&id)).await?;
        let why = if is_undecided { undecided } else { "It still runs." };
        Ok(json!({ "text": format!("{why} Ask the same again to go on waiting.") }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::{Instant, sleep};

    use super::{ASKS_AGAIN_WITHIN, Asks};

    #[tokio::test(start_paused = true)]
    async fn a_question_stays_as_long_as_an_agent_comes_back_for_it() {
        let mut asks = Asks::default();
        let (word, (tells, asked)) = (asks.wait(1), asks.begin(1, "same".into()));
        let started = Instant::now();
        let agent = async {
            // It is told to ask again, does so, and then the user stops it.
            drop(asked);
            sleep(ASKS_AGAIN_WITHIN / 2).await;
            let again = asks.again("same").unwrap();
            sleep(ASKS_AGAIN_WITHIN * 2).await;
            drop(again);
        };
        let (word, ()) = tokio::join!(tells.word(word), agent);
        assert_eq!(word, None);
        assert_eq!(started.elapsed().as_secs(), (ASKS_AGAIN_WITHIN * 7 / 2).as_secs());

        let (word, (tells, _asked)) = (asks.wait(2), asks.begin(2, "other".into()));
        asks.decide(2, true).unwrap();
        assert_eq!(tells.word(word).await, Some(true));
        assert!(started.elapsed() < ASKS_AGAIN_WITHIN * 7 / 2 + Duration::from_secs(1));
        assert!(asks.decide(2, true).is_err(), "it waits no more");
    }
}
