//! What Docker keeps on the disk: volumes, images, and what builds have left. What nothing uses comes first.

use std::collections::{BTreeMap, HashMap};

use casterm_containers::{Container, Image, Volume, is_unnamed};
use casterm_proto::words::size;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::*;

use super::ContainersPane;
use super::look::listed;
use crate::ui::{Looks, Pill, icon_button, nothing, pill, rows};
use crate::window::theme::ActiveTones;

const ROW: Pixels = px(32.0);

/// Who has each volume and each image: the containers' names, by their projects.
type Users = HashMap<String, BTreeMap<Option<String>, Vec<String>>>;

#[derive(Clone, Copy)]
enum Row {
    Space,
    Volumes,
    Volume(usize),
    Images,
    Image(usize),
    Cache,
}

fn users(containers: &[Container]) -> Users {
    let mut users = Users::new();
    for container in containers {
        let project = container.part.as_ref().map(|part| part.project.clone());
        for used in container.volumes().chain([container.image.as_str()]) {
            let of = users.entry(used.to_owned()).or_default().entry(project.clone()).or_default();
            of.push(container.title());
            of.sort();
        }
    }
    users
}

/// Those who use something, as one says it.
fn used_by(users: &BTreeMap<Option<String>, Vec<String>>) -> String {
    let each = users.iter().map(|(project, names)| match project {
        Some(project) => format!("{} of {project}", listed(names)),
        None => listed(names),
    });
    format!("used by {}", each.collect::<Vec<_>>().join("; "))
}

impl ContainersPane {
    pub fn render_storage(&self, cx: &mut Context<Self>) -> AnyElement {
        let engine = self.engine.read(cx);
        let (Some(kept), Some(containers)) = (engine.kept().cloned(), engine.containers()) else {
            return nothing("Looking through what Docker keeps…", cx).into_any_element();
        };
        let users = users(containers);
        let volumes = (0..kept.volumes.len()).map(Row::Volume);
        let images = (0..kept.images.len()).map(Row::Image);
        let all: Vec<Row> = [Row::Volumes]
            .into_iter()
            .chain(volumes)
            .chain([Row::Space, Row::Images])
            .chain(images)
            .chain([Row::Space, Row::Cache])
            .collect();
        let list = rows("storage", all.len(), cx, move |this, index, cx| match all[index] {
            Row::Space => div().h(ROW).into_any_element(),
            Row::Volumes => this.render_volumes(&kept.volumes, cx),
            Row::Volume(at) => this.render_volume(index, &kept.volumes[at], &users, cx),
            Row::Images => this.render_images(&kept.images, cx),
            Row::Image(at) => this.render_image(index, &kept.images[at], &users, cx),
            Row::Cache => this.render_cache(kept.cache, cx),
        });
        div()
            .size_full()
            .px(px(6.0))
            .pb(px(6.0))
            .child(list.size_full().track_scroll(&self.kept_scroll))
            .into_any_element()
    }

    fn render_volumes(&self, volumes: &[Volume], cx: &mut Context<Self>) -> AnyElement {
        // One with a name may be all that is left of something that is only down, so each of those goes on its own.
        let nobodys: Vec<Volume> = volumes.iter().filter(|it| !it.is_used && is_unnamed(&it.name)).cloned().collect();
        let act = (!nobodys.is_empty()).then(|| {
            pill("volumes", format!("Delete {} unnamed and unused…", nobodys.len()), Pill::Soft)
                .on_click(cx.listener(move |this, _, window, cx| this.delete_volumes(&nobodys, window, cx)))
        });
        let all = size(volumes.iter().filter_map(|volume| volume.size).sum());
        render_title("Volumes", format!("{} with {all}", volumes.len()), act, cx)
    }

    fn render_images(&self, images: &[Image], cx: &mut Context<Self>) -> AnyElement {
        let unused: Vec<Image> = images.iter().filter(|image| !image.is_used).cloned().collect();
        let act = (!unused.is_empty()).then(|| {
            let frees = size(unused.iter().map(|image| image.own_size).sum());
            pill("images", format!("Delete {} unused with {frees}…", unused.len()), Pill::Soft)
                .on_click(cx.listener(move |this, _, window, cx| this.delete_images(&unused, window, cx)))
        });
        render_title("Images", images.len().to_string(), act, cx)
    }

    fn render_cache(&self, cache: u64, cx: &mut Context<Self>) -> AnyElement {
        let act = (cache > 0).then(|| {
            pill("cache", "Clear…", Pill::Soft)
                .on_click(cx.listener(|this, _, window, cx| this.clear_cache(window, cx)))
        });
        render_title("Left by builds", size(cache), act, cx)
    }

    fn render_volume(&self, index: usize, volume: &Volume, users: &Users, cx: &mut Context<Self>) -> AnyElement {
        let name = match is_unnamed(&volume.name) {
            true => format!("unnamed, {}", &volume.name[..12]),
            false => volume.name.clone(),
        };
        let unused = || volume.project.as_ref().map_or("unused".to_owned(), |of| format!("unused, made for {of}"));
        let used = users.get(&volume.name).map_or_else(unused, used_by);
        let own = volume.clone();
        let delete = (!volume.is_used).then(|| {
            icon_button(("delete", index), IconName::Trash, "Delete it…").size(px(22.0)).on_click(
                cx.listener(move |this, _, window, cx| this.delete_volumes(std::slice::from_ref(&own), window, cx)),
            )
        });
        render_kept(index, IconName::HardDrive, name, used, volume.size.map(size), delete, cx)
    }

    fn render_image(&self, index: usize, image: &Image, users: &Users, cx: &mut Context<Self>) -> AnyElement {
        let id = image.id.trim_start_matches("sha256:");
        let name = image.name.clone().unwrap_or_else(|| format!("unnamed, {}", &id[..id.len().min(12)]));
        let users =
            image.name.as_ref().and_then(|name| users.get(name).or(users.get(name.trim_end_matches(":latest"))));
        let used = match users {
            Some(users) => used_by(users),
            None => if image.is_used { "used" } else { "unused" }.to_owned(),
        };
        let own = image.clone();
        let delete = (!image.is_used).then(|| {
            icon_button(("delete", index), IconName::Trash, "Delete it…").size(px(22.0)).on_click(
                cx.listener(move |this, _, window, cx| this.delete_images(std::slice::from_ref(&own), window, cx)),
            )
        });
        render_kept(index, IconName::Layers, name, used, Some(size(image.size)), delete, cx)
    }
}

/// The title of a group, with how much is in it and what can be done with all of that.
fn render_title(title: &'static str, said: String, act: Option<impl IntoElement>, cx: &App) -> AnyElement {
    let ink = cx.tones().ink;
    h_flex()
        .w_full()
        .h(ROW)
        .px(px(8.0))
        .gap(px(8.0))
        .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(title))
        .child(div().flex_1().min_w_0().truncate().text_color(ink.faint).child(said))
        .children(act)
        .into_any_element()
}

/// Something that is kept, with who uses it and how large it is.
fn render_kept(
    index: usize,
    icon: IconName,
    name: String,
    used: String,
    size: Option<String>,
    delete: Option<impl IntoElement>,
    cx: &App,
) -> AnyElement {
    let ink = cx.tones().ink;
    let group = SharedString::from(format!("kept-{index}"));
    h_flex()
        .id(index)
        .group(group.clone())
        .w_full()
        .h(ROW)
        .px(px(8.0))
        .gap(px(8.0))
        .rounded(px(7.0))
        .choice(false, cx)
        .child(Icon::new(icon).flex_none().size(px(14.0)).text_color(ink.faint))
        .child(div().flex_none().max_w(relative(0.5)).truncate().child(name))
        .child(div().flex_1().min_w_0().truncate().text_color(ink.faint).child(used))
        .child(div().flex_none().w(px(26.0)).invisible().group_hover(group, |it| it.visible()).children(delete))
        .children(size.map(|size| div().flex_none().text_color(ink.soft).child(size)))
        .into_any_element()
}
