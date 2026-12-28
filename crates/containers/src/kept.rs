//! What Docker keeps on the disk besides containers: volumes, images, and what builds leave behind.

use serde_json::Value;

use crate::engine::{Result, run};
use crate::project::Project;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// The largest of each that nothing uses first, and then the largest of the others.
    pub volumes: Vec<Volume>,
    pub images: Vec<Image>,
    /// How much of what builds have left could go.
    pub cache: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub name: String,
    /// The Compose project that it was made for.
    pub project: Option<String>,
    /// How much is in it, where the engine knows.
    pub size: Option<u64>,
    /// Whether a container has it, be it one that has ended.
    pub is_used: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub id: String,
    /// Its name with its tag; none for one whose name went to a newer one.
    pub name: Option<String>,
    pub size: u64,
    /// How much of it no other image has.
    pub own_size: u64,
    pub is_used: bool,
}

/// What the engine keeps. It looks through all of it for the sizes.
pub fn kept() -> Result<Kept> {
    let said = run(&["system", "df", "--verbose", "--format", "json"])?;
    Ok(Kept::read(&serde_json::from_str(&said).unwrap_or_default()))
}

/// Whether a volume has no name but the one the engine made up.
pub fn is_unnamed(volume: &str) -> bool {
    volume.len() == 64 && volume.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The volumes that were made for a project, by their names: those that its files name, and those that only its
/// containers know. One that is there for others as well is none of them.
pub fn volumes_of(project: &Project) -> Result<Vec<String>> {
    let label = format!("label=com.docker.compose.project={}", project.name);
    let made = run(&["volume", "ls", "--quiet", "--filter", &label])?;
    let mut volumes: Vec<String> = made.lines().map(str::to_owned).collect();
    let theirs = project.containers.iter().flat_map(|container| container.volumes());
    volumes.extend(theirs.filter(|name| is_unnamed(name)).map(str::to_owned));
    volumes.sort();
    volumes.dedup();
    Ok(volumes)
}

/// Deletes volumes with all that is in them. One that a container has stays.
pub fn delete_volumes(names: &[String]) -> Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    run(&given(&["volume", "rm"], names)).map(drop)
}

/// Deletes images, under all the names they have. One that a container was made from stays.
pub fn delete_images(ids: &[String]) -> Result<()> {
    let listed = run(&["image", "ls", "--all", "--no-trunc", "--format", "{{.ID}} {{.Repository}}:{{.Tag}}"])?;
    let named = |id: &String| {
        let of = listed.lines().filter_map(|line| line.split_once(' ')).filter(|(of, _)| of == id);
        let names: Vec<String> = of.map(|(_, name)| name.to_owned()).filter(|name| !name.contains(NONE)).collect();
        if names.is_empty() { vec![id.clone()] } else { names }
    };
    run(&given(&["image", "rm"], &ids.iter().flat_map(named).collect::<Vec<_>>())).map(drop)
}

/// Deletes what builds have left for the next ones.
pub fn clear_cache() -> Result<()> {
    run(&["builder", "prune", "--all", "--force"]).map(drop)
}

fn given<'a>(command: &[&'a str], names: &'a [String]) -> Vec<&'a str> {
    command.iter().copied().chain(names.iter().map(String::as_str)).collect()
}

/// What stands where there is no name.
const NONE: &str = "<none>";

impl Kept {
    fn read(of: &Value) -> Self {
        let each = |name: &str| of[name].as_array().cloned().unwrap_or_default();
        let size = |of: &Value| of.as_str().and_then(bytes);
        let is_none = |count: &Value| count == "0";
        let volumes = each("Volumes").into_iter().map(|volume| {
            let labels = volume["Labels"].as_str().unwrap_or_default().split(',');
            let project = labels.filter_map(|label| label.strip_prefix("com.docker.compose.project=")).next();
            Volume {
                name: volume["Name"].as_str().unwrap_or_default().to_owned(),
                project: project.map(str::to_owned),
                size: size(&volume["Size"]),
                is_used: !is_none(&volume["Links"]),
            }
        });
        let images = each("Images").into_iter().map(|image| {
            let part = |name: &str| image[name].as_str().filter(|part| *part != NONE);
            Image {
                id: image["ID"].as_str().unwrap_or_default().to_owned(),
                name: part("Repository").map(|name| format!("{name}:{}", part("Tag").unwrap_or("latest"))),
                size: size(&image["Size"]).unwrap_or(0),
                own_size: size(&image["UniqueSize"]).unwrap_or(0),
                is_used: !is_none(&image["Containers"]),
            }
        });
        let is_free = |part: &&Value| part["InUse"] != "true" && part["Shared"] != "true";
        let cache = each("BuildCache").iter().filter(is_free).filter_map(|part| size(&part["Size"])).sum();
        let (mut volumes, mut images): (Vec<_>, Vec<_>) = (volumes.collect(), images.collect());
        volumes.sort_by_key(|it| (it.is_used, std::cmp::Reverse(it.size), it.name.clone()));
        images.sort_by_key(|it| (it.is_used, std::cmp::Reverse(it.size), it.name.clone()));
        Self { volumes, images, cache }
    }
}

/// A size as docker writes it, such as `70.5MB`; none where it does not know one.
fn bytes(size: &str) -> Option<u64> {
    let unit = size.find(|c: char| c.is_ascii_alphabetic())?;
    let (number, unit) = size.split_at(unit);
    let factor = match unit {
        "B" => 1.0,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => return None,
    };
    Some((number.trim().parse::<f64>().ok()? * factor).round() as u64)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Kept, bytes, is_unnamed};

    #[test]
    fn what_nothing_uses_comes_first_and_the_largest_of_it() {
        let unnamed = "2c3163d47fd55ee459c8604bedb19f40fecca7095034eabd3da151fdd64f7b6e";
        let labels = "com.docker.compose.config-hash=22,com.docker.compose.project=shop,com.docker.compose.volume=db";
        let kept = Kept::read(&json!({
            "Volumes": [
                { "Name": "shop_db", "Labels": labels, "Links": "1", "Size": "2.32kB" },
                { "Name": "small", "Labels": "", "Links": "0", "Size": "0B" },
                { "Name": unnamed, "Labels": "com.docker.volume.anonymous=", "Links": "0", "Size": "70.5MB" },
            ],
            "Images": [
                { "ID": "sha256:1", "Repository": "postgres", "Tag": "17", "Size": "422MB", "UniqueSize": "421.7MB",
                  "Containers": "2" },
                { "ID": "sha256:2", "Repository": "<none>", "Tag": "<none>", "Size": "1.94GB", "UniqueSize": "1.9GB",
                  "Containers": "0" },
            ],
            "BuildCache": [
                { "Size": "4.1kB", "InUse": "false", "Shared": "false" },
                { "Size": "1.9MB", "InUse": "false", "Shared": "true" },
                { "Size": "8GB", "InUse": "true", "Shared": "false" },
            ],
        }));
        assert_eq!(kept.volumes.iter().map(|it| it.name.as_str()).collect::<Vec<_>>(), [unnamed, "small", "shop_db"]);
        assert_eq!((kept.volumes[2].project.as_deref(), kept.volumes[2].size), (Some("shop"), Some(2320)));
        assert!(is_unnamed(unnamed) && !is_unnamed("shop_db"));
        let images: Vec<_> = kept.images.iter().map(|it| (it.name.as_deref(), it.size, it.is_used)).collect();
        assert_eq!(images, [(None, 1_940_000_000, false), (Some("postgres:17"), 422_000_000, true)]);
        assert_eq!(kept.cache, 4100);
        assert_eq!((bytes("N/A"), bytes("0B"), bytes("697MB")), (None, Some(0), Some(697_000_000)));
    }
}
