//! What a file's scripts take out of an answer. They are JavaScript for JetBrains' client, of which only this one use is
//! known: `client.global.set("token", response.body.token)`.

use std::sync::LazyLock;

use casterm_proto::http::Details;
use regex::Regex;
use serde_json::Value;

use crate::parse::pattern;
use crate::{answers, json};

static KEEPS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"client\.global\.set\(\s*["'`]([^"'`]+)["'`]\s*,\s*((?:[^()"'`;]|"[^"]*"|'[^']*'|`[^`]*`|\((?:[^()"'`]|"[^"]*"|'[^']*'|`[^`]*`)*\))+)\)\s*;?"#,
    )
});
static COMMENTS: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?m)^\s*//.*$|/\*(?s:.*?)\*/"));
static HEADER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"^response\.headers\.valueOf\(\s*["'`]([^"'`]+)["'`]\s*\)$"#));

/// The variables that scripts keep, with their values, and whether that is all the scripts do.
pub fn kept(scripts: &[String], answer: &Details) -> (Vec<(String, String)>, bool) {
    let body = LazyLock::new(|| serde_json::from_str(&answers::body(answer).ok()?).ok());
    let (mut kept, mut is_all) = (Vec::new(), true);
    for script in scripts {
        let script = COMMENTS.replace_all(script, "");
        for keeps in KEEPS.captures_iter(&script) {
            match value(keeps[2].trim(), answer, &body) {
                Some(value) => kept.push((keeps[1].to_owned(), value)),
                None => is_all = false,
            }
        }
        is_all &= KEEPS.replace_all(&script, "").trim().is_empty();
    }
    (kept, is_all)
}

fn value(expression: &str, answer: &Details, body: &Option<Value>) -> Option<String> {
    if let Some(path) = expression.strip_prefix("response.body") {
        let is_path = path.is_empty() || path.starts_with(['.', '[']);
        return is_path.then(|| json::at(body.as_ref()?, path).map(json::text)).flatten();
    }
    if let Some(header) = HEADER.captures(expression) {
        return answer.header(&header[1]).map(str::to_owned);
    }
    let quoted = expression.strip_prefix(['"', '\'']).and_then(|text| text.strip_suffix(['"', '\'']));
    quoted.map(str::to_owned).or_else(|| expression.parse::<f64>().ok().map(|_| expression.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_an_answer_is_kept_and_nothing_else_is_known() {
        let folder = tempfile::tempdir().unwrap();
        let body = folder.path().join("body");
        std::fs::write(&body, r#"{ "token": "t", "items": [{ "id": 7 }] }"#).unwrap();
        let answer = Details { body: Some(body), headers: vec![("X-Next".into(), "n".into())], ..Details::default() };
        let kept = |script: &str| {
            let (kept, is_all) = kept(&[script.to_owned()], &answer);
            (kept.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join(" "), is_all)
        };
        let script = "\n  // the token\n  client.global.set(\"token\", response.body.token);\n client.global.set('id', response.body.items[0].id)\n\
            client.global.set(\"next\", response.headers.valueOf(\"X-Next\")); client.global.set(\"n\", 5)";
        assert_eq!(kept(script), ("token=t id=7 next=n n=5".into(), true));
        assert_eq!(kept("client.global.set(\"a\", response.body.nothing)"), (String::new(), false));
        assert_eq!(
            kept(
                "client.test(\"ok\", () => client.assert(response.status === 200)); client.global.set('t', response.body['token'])"
            ),
            ("t=t".into(), false)
        );
    }
}
