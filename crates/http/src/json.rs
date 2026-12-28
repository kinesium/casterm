//! JSON as it comes and as people write it: laid out for reading, without comments, and its parts by their paths.

use serde::de::IgnoredAny;
use serde_json::Value;

/// JSON with a line for each thing in it, whose numbers and the order of its fields stay as they came. Nothing for a text
/// that is no JSON.
pub fn laid_out(text: &str) -> Option<String> {
    serde_json::from_str::<IgnoredAny>(text).ok()?;
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    let (mut out, mut depth) = (String::with_capacity(text.len() * 3 / 2), 0);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push(c);
                let mut is_escaped = false;
                for c in chars.by_ref() {
                    out.push(c);
                    if c == '"' && !is_escaped {
                        break;
                    }
                    is_escaped = c == '\\' && !is_escaped;
                }
            }
            '{' | '[' => {
                out.push(c);
                while chars.next_if(|c| c.is_whitespace()).is_some() {}
                match chars.next_if(|c| matches!(c, '}' | ']')) {
                    Some(close) => out.push(close),
                    None => {
                        depth += 1;
                        line(&mut out, depth);
                    }
                }
            }
            '}' | ']' => {
                depth -= 1;
                line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    Some(out)
}

/// JSON as programs read it, of one that may have comments and commas behind the last of several things, as settings do.
pub fn strict(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Where a comma is that nothing has followed yet.
    let mut comma = None;
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                let mut last = ' ';
                for c in chars.by_ref().skip(1) {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ('"', _) => {
                comma = None;
                out.push(c);
                let mut is_escaped = false;
                for c in chars.by_ref() {
                    out.push(c);
                    if c == '"' && !is_escaped {
                        break;
                    }
                    is_escaped = c == '\\' && !is_escaped;
                }
            }
            _ => {
                if matches!(c, '}' | ']')
                    && let Some(comma) = comma
                {
                    out.remove(comma);
                }
                if !c.is_whitespace() {
                    comma = (c == ',').then_some(out.len());
                }
                out.push(c);
            }
        }
    }
    out
}

/// A part of a value by its path, such as `$.items[0].id`, `items[0].id` or `$..id`, of which the first counts.
pub fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim();
    let mut rest = path.strip_prefix('$').unwrap_or(path);
    let mut found = value;
    while !rest.is_empty() {
        if let Some(inside) = rest.strip_prefix('[') {
            let (key, after) = inside.split_once(']')?;
            let key = key.trim();
            let quoted = key.strip_prefix(['\'', '"']).and_then(|key| key.strip_suffix(['\'', '"']));
            found = match (quoted, found) {
                (Some(name), _) => found.get(name)?,
                (None, Value::Array(items)) if key == "*" => items.first()?,
                (None, Value::Array(items)) => {
                    let index: isize = key.parse().ok()?;
                    items.get(if index < 0 { items.len().checked_add_signed(index)? } else { index.unsigned_abs() })?
                }
                _ => return None,
            };
            rest = after;
            continue;
        }
        let is_anywhere = rest.starts_with("..");
        let name = rest.trim_start_matches('.');
        let end = name.find(['.', '[']).unwrap_or(name.len());
        found = if is_anywhere { anywhere(found, &name[..end])? } else { found.get(&name[..end])? };
        rest = &name[end..];
    }
    Some(found)
}

fn anywhere<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.get(name).or_else(|| match value {
        Value::Object(fields) => fields.values().find_map(|value| anywhere(value, name)),
        Value::Array(items) => items.iter().find_map(|value| anywhere(value, name)),
        _ => None,
    })
}

/// A value as it goes into a text: a string without its quotes.
pub fn text(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn json_is_laid_out_as_it_came() {
        let text = r#"{"b":1.50,"a":[1,{"x":"a, \"b\": {"}],"none":{},"big":12345678901234567890123, "e" : [ ] }"#;
        let expected = "{\n  \"b\": 1.50,\n  \"a\": [\n    1,\n    {\n      \"x\": \"a, \\\"b\\\": {\"\n    }\n  ],\n  \"none\": {},\n  \
             \"big\": 12345678901234567890123,\n  \"e\": []\n}";
        assert_eq!(laid_out(text).as_deref(), Some(expected));
        assert_eq!(laid_out(expected).as_deref(), Some(expected));
        assert_eq!((laid_out("{a}"), laid_out("5").as_deref()), (None, Some("5")));
    }

    #[test]
    fn comments_and_last_commas_go() {
        let text = "{ // why, {\n \"a\": \"// no, } \\\" /* x */\", /* b\n, */ \"b\": [1, 2, ],\n}";
        let read: Value = serde_json::from_str(&strict(text)).unwrap();
        assert_eq!(read, json!({ "a": "// no, } \" /* x */", "b": [1, 2] }));
    }

    #[test]
    fn a_part_is_found_by_its_path() {
        let value = json!({ "token": "t", "data": { "items": [{ "id": 7 }, { "id": 8, "a.b": true }] } });
        let at = |path: &str| at(&value, path).map(text);
        assert_eq!(at("$.token").as_deref(), Some("t"));
        assert_eq!(at("data.items[1].id").as_deref(), Some("8"));
        assert_eq!(at("$.data.items[-1]['a.b']").as_deref(), Some("true"));
        assert_eq!(at("$..id").as_deref(), Some("7"));
        assert_eq!(at("$.data.items[*]").as_deref(), Some(r#"{"id":7}"#));
        assert_eq!((at("$.data.items[2]"), at("$.token.x"), at("nothing")), (None, None, None));
    }
}
