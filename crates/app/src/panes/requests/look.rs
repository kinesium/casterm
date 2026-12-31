//! The signs and the colors of requests, which are the same in their pane and in the editor.

use casterm_http::{File, Is};
use casterm_proto::http::Outcome;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::{Rope, TextDecoration};
use gpui_kit::*;

use crate::window::theme::ActiveTones;

/// What became of a request the last time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Waits,
    Runs,
    Fine,
    /// The server refused it, or there was none.
    Bad,
    NotSent,
}

impl Sign {
    pub fn of(outcome: &Outcome) -> Self {
        match outcome {
            Outcome::Waits => Self::Waits,
            Outcome::Runs { .. } => Self::Runs,
            Outcome::Answered { status: ..400, .. } => Self::Fine,
            Outcome::Answered { .. } | Outcome::Failed { .. } => Self::Bad,
            Outcome::Stopped | Outcome::Refused { .. } => Self::NotSent,
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Waits => IconName::Hourglass,
            Self::Runs => IconName::LoaderCircle,
            Self::Fine => IconName::CircleCheck,
            Self::Bad => IconName::CircleX,
            Self::NotSent => IconName::CircleMinus,
        }
    }

    pub fn color(self, cx: &App) -> Hsla {
        let tones = cx.tones();
        match self {
            Self::Waits => cx.tones().asks.ink,
            Self::Runs => tones.works.ink,
            Self::Fine => tones.done.ink,
            Self::Bad => tones.failed.ink,
            Self::NotSent => tones.ink.faint,
        }
    }
}

pub fn method_color(method: &str, cx: &App) -> Hsla {
    let tones = cx.tones();
    match method {
        "GET" | "HEAD" | "OPTIONS" => tones.done.ink,
        "POST" | "GRAPHQL" => tones.modified,
        "PUT" | "PATCH" => tones.unsaved,
        "DELETE" => tones.failed.ink,
        _ => cx.tones().ink.soft,
    }
}

/// An address without its server, which most requests of a file share.
pub fn path_of(url: &str) -> &str {
    let rest = match url.strip_prefix("{{").and_then(|url| url.split_once("}}")) {
        Some((_, rest)) => rest,
        None => url.split_once("://").map_or(url, |(_, rest)| rest.find('/').map_or("", |at| &rest[at..])),
    };
    if rest.is_empty() { url } else { rest }
}

/// A longer body has no colors of its own.
const LARGEST: usize = 256 << 10;

/// The colors of a text with requests.
pub fn colors(text: &str, file: &File, cx: &App) -> Vec<TextDecoration> {
    let theme = &cx.theme().highlight_theme;
    let named = |is: Is| {
        let name = match is {
            Is::Separator | Is::Comment => "comment",
            Is::Title => "title",
            Is::Tag => "attribute",
            Is::Method | Is::Version => "keyword",
            Is::Address => "string",
            Is::HeaderName => "function",
            Is::HeaderValue => return None,
            Is::Variable | Is::Reference => "variable.special",
            Is::Script => "text.literal",
            Is::Path => "link_uri",
        };
        theme.style(name)
    };
    let mut colors: Vec<TextDecoration> =
        file.parts.iter().filter_map(|(at, is)| Some(TextDecoration::new(at.clone(), named(*is)?))).collect();
    for request in &file.requests {
        let kind = request.header("Content-Type").unwrap_or_default();
        let Some((at, language)) = request.body_at.clone().zip(language_of(kind)) else { continue };
        if at.len() > LARGEST {
            continue;
        }
        let mut highlighter = SyntaxHighlighter::new(language);
        highlighter.update(None, &Rope::from(&text[at.clone()]), None);
        let known = file.parts.iter().filter(|(part, _)| part.start < at.end && at.start < part.end);
        let known: Vec<_> = known.map(|(part, _)| part.clone()).collect();
        for (part, style) in highlighter.styles(&(0..at.len()), &**theme) {
            // What the text has of its own there, such as a variable, stays what it is.
            let (start, end) = (at.start + part.start, at.start + part.end);
            let mut from = start;
            for own in known.iter().filter(|own| own.start < end && start < own.end) {
                if from < own.start {
                    colors.push(TextDecoration::new(from..own.start, style));
                }
                from = own.end;
            }
            if from < end {
                colors.push(TextDecoration::new(from..end, style));
            }
        }
    }
    colors
}

/// The language the highlighter has for a kind of content.
pub fn language_of(kind: &str) -> Option<&'static str> {
    let kind = kind.split(';').next().unwrap_or_default().trim().to_lowercase();
    if kind.ends_with("json") {
        Some("json")
    } else if kind.ends_with("html") || kind.ends_with("xml") {
        Some("html")
    } else if kind.ends_with("css") {
        Some("css")
    } else if kind.ends_with("javascript") {
        Some("javascript")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{language_of, path_of};

    #[test]
    fn an_address_is_told_without_its_server() {
        assert_eq!(path_of("{{host}}/orders?a=1"), "/orders?a=1");
        assert_eq!(path_of("https://a.io/orders/{{id}}"), "/orders/{{id}}");
        assert_eq!((path_of("https://a.io"), path_of("{{url}}"), path_of("/x")), ("https://a.io", "{{url}}", "/x"));
    }

    #[test]
    fn a_body_has_the_colors_of_its_kind() {
        assert_eq!(language_of("application/problem+json; charset=utf-8"), Some("json"));
        assert_eq!(
            (language_of("image/svg+xml"), language_of("text/plain"), language_of("")),
            (Some("html"), None, None)
        );
    }
}
