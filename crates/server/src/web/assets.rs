//! The page's files, squeezed for mobile networks. Anybody may have them: they hold nothing until the page is let in.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::sync::LazyLock;

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use flate2::Compression;
use flate2::write::GzEncoder;

/// What the page may load, and nothing else: what an agent writes is shown in it, and whoever could run a script there
/// could type into every terminal.
const ONLY_ITS_OWN: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; \
     img-src 'self'; connect-src 'self' ws: wss:; manifest-src 'self'; base-uri 'none'; form-action 'none'; \
     frame-ancestors 'none'";

const SCRIPT: &str = "text/javascript; charset=utf-8";

/// Where the colors of the window's themes are, which change with those.
pub(super) const LOOK: &str = "/look.css";

macro_rules! file {
    ($path:literal, $kind:expr) => {
        file!($path, $kind, concat!("../../web/", $path))
    };
    ($path:literal, $kind:expr, $from:expr) => {
        (concat!("/", $path), $kind, include_bytes!($from).as_slice())
    };
}

const FILES: &[(&str, &str, &[u8])] = &[
    ("/", "text/html; charset=utf-8", include_bytes!("../../web/index.html")),
    file!("page.css", "text/css; charset=utf-8"),
    file!("first.js", SCRIPT),
    file!("page.js", SCRIPT),
    file!("link.js", SCRIPT),
    file!("parts.js", SCRIPT),
    file!("home.js", SCRIPT),
    file!("pane.js", SCRIPT),
    file!("talk.js", SCRIPT),
    file!("screen.js", SCRIPT),
    file!("say.js", SCRIPT),
    file!("below.js", SCRIPT),
    file!("xterm.mjs", SCRIPT),
    file!("icon.png", "image/png"),
    file!("commit-mono.otf", "font/otf", "../../../../assets/fonts/CommitMono-Regular.otf"),
    file!("commit-mono-bold.otf", "font/otf", "../../../../assets/fonts/CommitMono-Bold.otf"),
];

struct Asset {
    path: &'static str,
    kind: &'static str,
    squeezed: Vec<u8>,
    /// By which a phone that has the file already is told so.
    tag: String,
}

static ASSETS: LazyLock<Vec<Asset>> = LazyLock::new(|| {
    let squeeze = |&(path, kind, file): &(&'static str, &'static str, &[u8])| {
        let mut squeezing = GzEncoder::new(Vec::new(), Compression::best());
        let squeezed = squeezing.write_all(file).and_then(|()| squeezing.finish());
        let mut hash = DefaultHasher::new();
        file.hash(&mut hash);
        Asset { path, kind, squeezed: squeezed.unwrap_or_default(), tag: format!("\"{:016x}\"", hash.finish()) }
    };
    FILES.iter().map(squeeze).collect()
});

/// What tells this page from that of another version.
pub(super) fn version() -> String {
    let mut hash = DefaultHasher::new();
    ASSETS.iter().for_each(|asset| asset.tag.hash(&mut hash));
    format!("{:016x}", hash.finish())
}

pub(super) fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    ASSETS.iter().fold(Router::new(), |router, asset| {
        router.route(asset.path, get(move |headers: HeaderMap| async move { asset.answer(&headers) }))
    })
}

impl Asset {
    fn answer(&'static self, headers: &HeaderMap) -> Response {
        let known = headers.get(header::IF_NONE_MATCH).is_some_and(|known| known == self.tag.as_str());
        // It is asked for each time, since the next version of Casterm may have another one.
        let keep = [
            (header::ETAG, self.tag.as_str()),
            (header::CACHE_CONTROL, "no-cache"),
            (header::CONTENT_SECURITY_POLICY, ONLY_ITS_OWN),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ];
        if known {
            return (StatusCode::NOT_MODIFIED, keep).into_response();
        }
        let kind = [(header::CONTENT_TYPE, self.kind), (header::CONTENT_ENCODING, "gzip")];
        (keep, kind, self.squeezed.as_slice()).into_response()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use regex::Regex;

    use super::*;

    #[test]
    fn whatever_a_file_of_the_page_asks_for_is_there() {
        let asks = Regex::new(r#"(?:href="|src="|from "\./|import\("\./|url\()([\w.-]+)"#).unwrap();
        // Besides the files there are the colors of the window's themes.
        let there = FILES.iter().map(|(path, ..)| *path).chain([LOOK]);
        let there: BTreeSet<&str> = there.map(|path| path.trim_start_matches('/')).collect();
        let texts = FILES.iter().filter(|(path, kind, _)| kind.contains("utf-8") && !path.starts_with("/xterm"));
        let texts = texts.map(|(_, _, file)| std::str::from_utf8(file).unwrap());
        let asked: BTreeSet<&str> =
            texts.flat_map(|text| asks.captures_iter(text).map(|ask| ask.extract::<1>().1[0])).collect();
        let missing: Vec<_> = asked.difference(&there).collect();
        assert!(missing.is_empty() && asked.len() > 10, "{missing:?} of {asked:?}");
        let unused: Vec<_> = there.difference(&asked).filter(|file| !file.is_empty()).collect();
        assert!(unused.is_empty(), "{unused:?}");
    }
}
