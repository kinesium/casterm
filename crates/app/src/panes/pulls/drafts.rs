//! What the user has written about pull requests and not sent. It stays until it is, wherever the pane is shown next and
//! also when Casterm quits meanwhile.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use casterm_git::github::Words;
use casterm_proto::paths;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::talk::About;
use crate::window::hub::fail;

/// The drafts of a project, which all of its worktrees share.
pub struct Drafts {
    file: PathBuf,
    kept: Kept,
    is_saved: bool,
    _save: Task<()>,
    _quit: Subscription,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// By the number of the pull request.
    pulls: BTreeMap<u64, Draft>,
    /// By the branch they are to be opened from.
    new: BTreeMap<String, New>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    /// What is about the pull request as a whole.
    pub said: String,
    pub writings: Vec<(About, String)>,
}

/// A pull request that is not opened yet.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct New {
    pub words: Words,
    pub is_draft: bool,
}

const SAVE_AFTER: Duration = Duration::from_millis(500);

impl Drafts {
    pub fn of(root: &Path, cx: &mut App) -> Entity<Self> {
        // Among the user's own files, as a project's folder may be a team's.
        let of = casterm_git::main_checkout(root).unwrap_or_else(|| root.to_owned());
        let file = paths::home().join("pull-requests").join(format!("{}.json", casterm_paper::name_of(&of)));
        let kept = std::fs::read(&file).ok().and_then(|kept| serde_json::from_slice(&kept).ok()).unwrap_or_default();
        cx.new(|cx| {
            let quit = cx.on_app_quit(|this: &mut Self, cx| {
                this.save(cx);
                async {}
            });
            cx.on_release(|this: &mut Self, cx| this.save(cx)).detach();
            Self { file, kept, is_saved: true, _save: Task::ready(()), _quit: quit }
        })
    }

    pub fn of_pull(&self, number: u64) -> Draft {
        self.kept.pulls.get(&number).cloned().unwrap_or_default()
    }

    pub fn of_branch(&self, branch: &str) -> Option<New> {
        self.kept.new.get(branch).cloned()
    }

    pub fn keep(&mut self, number: u64, draft: Draft, cx: &mut Context<Self>) {
        if self.of_pull(number) == draft {
            return;
        }
        match draft == Draft::default() {
            true => drop(self.kept.pulls.remove(&number)),
            false => drop(self.kept.pulls.insert(number, draft)),
        }
        self.save_soon(cx);
    }

    /// Keeps what is written for a new one, or lets go of it once that is opened.
    pub fn keep_new(&mut self, branch: &str, new: Option<New>, cx: &mut Context<Self>) {
        match new {
            Some(new) => drop(self.kept.new.insert(branch.to_owned(), new)),
            None => drop(self.kept.new.remove(branch)),
        }
        self.save_soon(cx);
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.is_saved = false;
        self._save = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        });
    }

    fn save(&mut self, cx: &mut App) {
        if std::mem::replace(&mut self.is_saved, true) {
            return;
        }
        let kept = serde_json::to_vec_pretty(&self.kept).unwrap_or_default();
        if let Err(error) = paths::write(&self.file, kept) {
            fail(format!("What you write about pull requests is not kept: {error}"), cx);
        }
    }
}
