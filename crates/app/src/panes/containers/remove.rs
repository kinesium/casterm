//! What is asked before anything is removed, with the names of what would go. Where data goes for good, Enter leaves it.

use casterm_containers::{Container, Image, Of, Project, Volume, is_unnamed, take_down, volumes_of};
use casterm_proto::words::size;
use gpui_kit::*;

use super::ContainersPane;
use super::engine::Doing;
use super::look::listed;
use crate::window::hub::fail;
use crate::window::island::{ask_before_loss, ask_which};

/// More names than this are counted, as nobody would read them.
const NAMED: usize = 30;

/// The volumes among some that have a name, and how many do not.
fn told_apart(volumes: &[String]) -> (Vec<String>, usize) {
    let (unnamed, named): (Vec<String>, Vec<String>) = volumes.iter().cloned().partition(|name| is_unnamed(name));
    (named, unnamed.len())
}

/// The first of some names, and how many more there are.
fn first_of(mut names: Vec<String>) -> Vec<String> {
    if names.len() > NAMED {
        let more = names.split_off(NAMED).len();
        names.push(format!("{more} more"));
    }
    names
}

/// Volumes as one says them, each by its name if it has one.
fn said(volumes: &[String]) -> String {
    let (named, unnamed) = told_apart(volumes);
    let mut named = first_of(named);
    match unnamed {
        0 => {}
        1 => named.push("an unnamed one".into()),
        count => named.push(format!("{count} unnamed ones")),
    }
    listed(&named)
}

/// What is gone with some volumes.
fn lost(volumes: &[Volume]) -> String {
    let them = if volumes.len() == 1 { "it" } else { "them" };
    match volumes.iter().map(|volume| volume.size).sum::<Option<u64>>() {
        Some(0) => format!("There is nothing in {them}."),
        Some(all) => format!("The {} in {them} are gone for good.", size(all)),
        None => format!("What is in {them} is gone for good."),
    }
}

impl ContainersPane {
    pub fn remove(&mut self, container: &Container, window: &mut Window, cx: &mut Context<Self>) {
        let volumes: Vec<String> = container.volumes().map(str::to_owned).collect();
        let (named, unnamed) = told_apart(&volumes);
        let runs = if container.state.is_up() { "It runs, and ends with this. " } else { "" };
        let mut detail = format!("{runs}What it wrote outside of volumes goes with it.");
        if !named.is_empty() {
            detail += &format!(" {} {}.", listed(&named), if named.len() == 1 { "stays" } else { "stay" });
        }
        let choices: &'static [&'static str] = match unnamed {
            0 => &["Remove it"],
            1 => &["Remove it", "Remove it and that volume"],
            _ => &["Remove it", "Remove it and those volumes"],
        };
        detail += &match unnamed {
            0 => String::new(),
            1 => " It also has a volume without a name, which nothing else knows.".to_owned(),
            count => format!(" It also has {count} volumes without a name, which nothing else knows."),
        };
        let answer = ask_which(format!("Remove {}?", container.name), detail, choices, window, cx);
        let (engine, id) = (self.engine.clone(), container.id.clone());
        cx.spawn(async move |_, cx| {
            let Some(choice) = answer.await else { return };
            engine.update(cx, |engine, cx| {
                let removes = Some((Of::Container(id.clone()), Doing::Remove));
                engine.have(removes, move || casterm_containers::remove(&id, choice == 1), cx);
            });
        })
        .detach();
    }

    pub fn take_down(&mut self, project: &Project, window: &mut Window, cx: &mut Context<Self>) {
        let (engine, project) = (self.engine.clone(), project.clone());
        let asked = project.clone();
        let looking = cx.background_spawn(async move { volumes_of(&asked) });
        cx.spawn_in(window, async move |_, cx| {
            let volumes = match looking.await {
                Ok(volumes) => volumes,
                Err(trouble) => return cx.update(|_, cx| fail(trouble, cx)).unwrap_or_default(),
            };
            let names: Vec<String> = project.containers.iter().map(Container::title).collect();
            let mut detail = format!("Its containers go, with what they wrote outside of volumes: {}.", listed(&names));
            let choices: &'static [&'static str] = match volumes.len() {
                0 => &["Take it down"],
                _ => &["Take it down", "Take it down and delete its volumes"],
            };
            if !volumes.is_empty() {
                detail += &format!(" Its data stays, unless you delete that too: {}.", said(&volumes));
            }
            let question = format!("Take {} down?", project.name);
            let Ok(answer) = cx.update(|window, cx| ask_which(question, detail, choices, window, cx)) else { return };
            let Some(choice) = answer.await else { return };
            let _ = cx.update(|_, cx| {
                engine.update(cx, |engine, cx| {
                    let removes = Some((Of::Project(project.name.clone()), Doing::Remove));
                    let volumes = if choice == 1 { volumes } else { Vec::new() };
                    engine.have(removes, move || take_down(&project.name, &volumes), cx);
                });
            });
        })
        .detach();
    }

    pub fn delete_volumes(&mut self, volumes: &[Volume], window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = volumes.iter().map(|volume| volume.name.clone()).collect();
        let lost = lost(volumes);
        let (question, detail) = match volumes {
            [Volume { name, .. }] if is_unnamed(name) => {
                ("Delete this volume?".to_owned(), format!("It has no name, and no container has it. {lost}"))
            }
            [Volume { name, project, .. }] => {
                let of = project.as_ref().map(|of| format!("It was made for {of}. ")).unwrap_or_default();
                let detail = format!("{of}No container has it now. {lost}");
                (format!("Delete the volume {name}?"), detail)
            }
            _ => {
                (format!("Delete {} volumes?", names.len()), format!("None of them has a name or a container. {lost}"))
            }
        };
        let answer = ask_before_loss(question, detail, &["Delete for good"], window, cx);
        self.delete_once(answer, move || casterm_containers::delete_volumes(&names), cx);
    }

    pub fn delete_images(&mut self, images: &[Image], window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<String> = images.iter().map(|image| image.id.clone()).collect();
        let names: Vec<String> = images.iter().filter_map(|image| image.name.clone()).collect();
        let question = match (names.as_slice(), ids.len()) {
            ([name], 1) => format!("Delete the image {name}?"),
            (_, 1) => "Delete this image?".into(),
            (_, count) => format!("Delete {count} images?"),
        };
        let detail = match ids.len() {
            1 => "What needs it again has to fetch or build it.".to_owned(),
            _ if names.is_empty() => "What needs one of them again has to fetch or build it.".to_owned(),
            _ => {
                format!("{}. What needs one of them again has to fetch or build it.", listed(&first_of(names.clone())))
            }
        };
        let answer = ask_which(question, detail, &["Delete"], window, cx);
        self.delete_once(answer, move || casterm_containers::delete_images(&ids), cx);
    }

    pub fn clear_cache(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = "Clear what builds have left?".to_owned();
        let answer = ask_which(question, "The next ones take longer.", &["Clear it"], window, cx);
        self.delete_once(answer, casterm_containers::clear_cache, cx);
    }

    /// Has the engine delete something, once the user says so.
    fn delete_once(
        &self,
        answer: impl Future<Output = Option<usize>> + 'static,
        delete: impl FnOnce() -> casterm_containers::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        cx.spawn(async move |_, cx| {
            if answer.await.is_some() {
                engine.update(cx, |engine, cx| engine.have(None, delete, cx));
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::said;

    #[test]
    fn every_volume_is_named_that_has_a_name() {
        let unnamed = |digit: &str| digit.repeat(64);
        assert_eq!(said(&["shop_db".into(), unnamed("a")]), "shop_db and an unnamed one");
        assert_eq!(
            said(&[unnamed("a"), "shop_db".into(), "shop_cache".into(), unnamed("b")]),
            "shop_db, shop_cache and 2 unnamed ones"
        );
        let many: Vec<String> = (0..33).map(|at| format!("v{at}")).collect();
        assert!(said(&many).ends_with("v28, v29 and 3 more"));
    }
}
