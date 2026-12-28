//! Values that are made up as a request is sent, such as `{{$uuid}}` and `{{$datetime iso8601 -1 d}}`: ids, times and
//! random ones, by the names JetBrains' and VS Code's clients have for them.

use std::iter::repeat_with;

use anyhow::{Context, Result, bail, ensure};
use jiff::fmt::rfc2822;
use jiff::tz::TimeZone;
use jiff::{Span, ZonedDateTime};
use uuid::Uuid;

/// The names of all there are, as they are offered, with what they give.
pub const MADE: [(&str, &str); 14] = [
    ("$uuid", "a random UUID"),
    ("$timestamp", "seconds since 1970"),
    ("$isoTimestamp", "the time in UTC"),
    ("$datetime iso8601", "the time in UTC, also as rfc1123 or \"YYYY-MM-DD\", and -1 d for yesterday's"),
    ("$localDatetime iso8601", "the time here"),
    ("$randomInt 0 100", "a number below the second one"),
    ("$random.integer(0, 100)", "a number below the second one"),
    ("$random.float(0, 1)", "a number with decimals"),
    ("$random.alphabetic(8)", "letters"),
    ("$random.alphanumeric(8)", "letters and digits"),
    ("$random.hexadecimal(8)", "hexadecimal digits"),
    ("$random.email", "an address nobody has"),
    ("$processEnv NAME", "a variable of your shell"),
    ("$dotenv NAME", "a variable of the .env file"),
];

const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
/// Longer than anyone needs a random text to be.
const LONGEST: usize = 100_000;

/// The value of an expression, without the `$` before it.
pub fn made(expression: &str, now: &ZonedDateTime) -> Result<String> {
    let expression = expression.trim();
    if let Some(random) = expression.strip_prefix("random.") {
        return of_random(random).with_context(|| format!("{{{{${expression}}}}} is not known here"))?;
    }
    let (name, rest) = expression.split_once(char::is_whitespace).unwrap_or((expression, ""));
    let rest = rest.trim();
    Ok(match name {
        "uuid" | "guid" => Uuid::new_v4().to_string(),
        "randomInt" => {
            let numbers: Vec<i64> = rest.split_whitespace().map(str::parse).collect::<Result<_, _>>()?;
            between(&numbers)?.to_string()
        }
        "timestamp" => moved(now, rest)?.timestamp().as_second().to_string(),
        "isoTimestamp" => iso(now),
        "datetime" => written(&now.with_time_zone(TimeZone::UTC), rest)?,
        "localDatetime" => written(now, rest)?,
        _ => bail!("{{{{${expression}}}}} is not known here"),
    })
}

/// What `$random.` gives, or nothing for what it does not know.
fn of_random(random: &str) -> Option<Result<String>> {
    let (name, given) = random.split_once('(').unwrap_or((random, ""));
    let given: Vec<&str> = given.trim_end_matches(')').split(',').map(str::trim).filter(|it| !it.is_empty()).collect();
    let length = || given.first().and_then(|length| length.parse().ok()).unwrap_or(10).min(LONGEST);
    let of = |signs: &[u8]| repeat_with(|| char::from(signs[fastrand::usize(..signs.len())])).take(length()).collect();
    Some(Ok(match name {
        "uuid" => Uuid::new_v4().to_string(),
        "integer" => {
            let numbers: Result<Vec<i64>, _> = given.iter().map(|number| number.parse()).collect();
            return Some(numbers.map_err(Into::into).and_then(|numbers| Ok(between(&numbers)?.to_string())));
        }
        "float" => {
            let bound = |at: usize, otherwise| given.get(at).and_then(|it| it.parse().ok()).unwrap_or(otherwise);
            let (from, to): (f64, f64) = (bound(0, 0.0), bound(1, 1000.0));
            (from + fastrand::f64() * (to - from)).to_string()
        }
        "alphabetic" => of(LETTERS),
        "alphanumeric" => of(&[LETTERS, DIGITS].concat()),
        "hexadecimal" => of(b"0123456789abcdef"),
        "email" => {
            let name: String = repeat_with(|| char::from(LETTERS[fastrand::usize(..26)])).take(10).collect();
            format!("{name}@example.com")
        }
        _ => return None,
    }))
}

/// A random number from the first of two on and below the second, or below 1000.
fn between(numbers: &[i64]) -> Result<i64> {
    let (from, to) = match numbers {
        [] => (0, 1000),
        [from, to] => (*from, *to),
        _ => bail!("a random number is between two others"),
    };
    ensure!(from < to, "there is no number from {from} on that is below {to}");
    Ok(fastrand::i64(from..to))
}

fn iso(time: &ZonedDateTime) -> String {
    format!("{:.3}", time.timestamp())
}

/// A time that is some way from another one, such as `-3 h` or `1 M`.
fn moved(time: &ZonedDateTime, by: &str) -> Result<ZonedDateTime> {
    if by.is_empty() {
        return Ok(time.clone());
    }
    let wrong = || format!("{by} is no time to go on by, such as -3 h or 1 M");
    let digits = by.find(|c: char| c.is_alphabetic()).with_context(wrong)?;
    let number: i64 = by[..digits].trim().parse().with_context(wrong)?;
    let span = Span::new();
    let span = match by[digits..].trim() {
        "y" => span.try_years(number),
        "M" => span.try_months(number),
        "w" => span.try_weeks(number),
        "d" => span.try_days(number),
        "h" => span.try_hours(number),
        "m" => span.try_minutes(number),
        "s" => span.try_seconds(number),
        "ms" => span.try_milliseconds(number),
        _ => bail!(wrong()),
    };
    Ok(time.checked_add(span?)?)
}

/// A time as its form and what may follow that say: `rfc1123 1 d`, `"YYYY-MM-DD"`.
fn written(time: &ZonedDateTime, how: &str) -> Result<String> {
    let (form, by) = match how.chars().next() {
        Some(quote @ ('"' | '\'')) => how[1..].split_once(quote).context("the form of the time has no end")?,
        // What it is moved by may come without a form.
        Some(c) if c == '-' || c.is_ascii_digit() => ("iso8601", how),
        _ => how.split_once(char::is_whitespace).unwrap_or((how, "")),
    };
    let time = moved(time, by.trim())?;
    Ok(match form {
        "" | "iso8601" if time.offset().is_zero() => iso(&time),
        "" | "iso8601" => time.strftime("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string(),
        "rfc1123" if time.offset().is_zero() => {
            rfc2822::DateTimePrinter::new().timestamp_to_rfc9110_string(&time.timestamp())?
        }
        "rfc1123" => time.strftime("%a, %d %b %Y %H:%M:%S %z").to_string(),
        form => in_form(&time, form),
    })
}

/// A time in a form of the user's, whose letters are Day.js's, or .NET's where a year in small letters says so.
fn in_form(time: &ZonedDateTime, form: &str) -> String {
    const DAYJS: [(&str, &str); 24] = [
        ("YYYY", "%Y"),
        ("YY", "%y"),
        ("MMMM", "%B"),
        ("MMM", "%b"),
        ("MM", "%m"),
        ("M", "%-m"),
        ("DD", "%d"),
        ("D", "%-d"),
        ("dddd", "%A"),
        ("ddd", "%a"),
        ("HH", "%H"),
        ("H", "%-H"),
        ("hh", "%I"),
        ("h", "%-I"),
        ("mm", "%M"),
        ("m", "%-M"),
        ("ss", "%S"),
        ("s", "%-S"),
        ("SSS", "%3f"),
        ("A", "%p"),
        ("a", "%P"),
        ("ZZ", "%z"),
        ("Z", "%:z"),
        ("X", "%s"),
    ];
    const DOTNET: [(&str, &str); 8] = [
        ("yyyy", "%Y"),
        ("yy", "%y"),
        ("dddd", "%A"),
        ("ddd", "%a"),
        ("dd", "%d"),
        ("d", "%-d"),
        ("fff", "%3f"),
        ("tt", "%p"),
    ];
    let dotnet = if form.contains("yy") { &DOTNET[..] } else { &[] };
    let (mut out, mut rest) = (String::new(), form);
    while let Some(c) = rest.chars().next() {
        // Words in brackets are no form.
        if let Some((words, after)) = rest.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            out.push_str(words);
            rest = after;
            continue;
        }
        if let Some((letters, code)) = dotnet.iter().chain(&DAYJS).find(|(letters, _)| rest.starts_with(letters)) {
            out.push_str(&time.strftime(code).to_string());
            rest = &rest[letters.len()..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_and_moved_as_they_are_asked_for() {
        let now: ZonedDateTime = "2026-01-31T15:04:05.678+01:00[Europe/Skopje]".parse().unwrap();
        let made = |expression: &str| made(expression, &now).unwrap();
        assert_eq!(made("timestamp"), "1769868245");
        assert_eq!(made("timestamp -3 h"), (1769868245 - 3 * 3600).to_string());
        assert_eq!(made("isoTimestamp"), "2026-01-31T14:04:05.678Z");
        assert_eq!(made("datetime"), "2026-01-31T14:04:05.678Z");
        assert_eq!(made("datetime iso8601 1 M"), "2026-02-28T14:04:05.678Z");
        assert_eq!(made("datetime rfc1123 -1 y"), "Fri, 31 Jan 2025 14:04:05 GMT");
        assert_eq!(made("localDatetime"), "2026-01-31T15:04:05.678+01:00");
        assert_eq!(made("localDatetime rfc1123"), "Sat, 31 Jan 2026 15:04:05 +0100");
        assert_eq!(made("datetime \"DD-MM-YYYY\" 1 d"), "01-02-2026");
        assert_eq!(made("localDatetime 'dddd, MMM D [at] h:mm A'"), "Saturday, Jan 31 at 3:04 PM");
        assert_eq!(made("datetime \"dd-MM-yyyy HH:mm:ss.fff\""), "31-01-2026 14:04:05.678");
    }

    #[test]
    fn random_values_are_what_they_are_asked_to_be() {
        let made = |expression: &str| made(expression, &ZonedDateTime::now());
        for _ in 0..50 {
            assert!((3..5).contains(&made("randomInt 3 5").unwrap().parse::<i64>().unwrap()));
            assert!((-2..0).contains(&made("random.integer(-2, 0)").unwrap().parse::<i64>().unwrap()));
            assert!((0..1000).contains(&made("randomInt").unwrap().parse::<i64>().unwrap()));
            assert!((1.5..2.0).contains(&made("random.float(1.5, 2)").unwrap().parse::<f64>().unwrap()));
        }
        assert_eq!(made("uuid").unwrap().len(), 36);
        assert!(made("random.alphabetic(20)").unwrap().chars().all(char::is_alphabetic));
        assert_eq!(made("random.hexadecimal(7)").unwrap().len(), 7);
        assert!(made("random.email").unwrap().ends_with("@example.com"));
        assert_eq!(made("random.beer.name").unwrap_err().to_string(), "{{$random.beer.name}} is not known here");
        assert!(made("randomInt 5 3").is_err() && made("aadToken new").is_err() && made("timestamp 3 q").is_err());
    }
}
