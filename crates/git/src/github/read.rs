//! How GitHub's answers are read: a list comes as the nodes of a connection, a person by their login, and a time in
//! words.

use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::{Result, Trouble};

/// Who wrote something whose account is gone.
const GHOST: &str = "ghost";

/// A part of an answer.
pub fn part<T: DeserializeOwned>(answer: &Value) -> Result<T> {
    T::deserialize(answer).map_err(|error| Trouble::Said(format!("GitHub's answer is not understood: {error}")))
}

/// A list in an answer.
pub fn list<T: DeserializeOwned>(connection: &Value) -> Result<Vec<T>> {
    nodes(connection)
        .map_err(|error: serde_json::Error| Trouble::Said(format!("GitHub's answer is not understood: {error}")))
}

/// A list, in which what the user may not see is null, as is a list of nothing.
pub fn nodes<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> std::result::Result<Vec<T>, D::Error> {
    #[derive(Deserialize)]
    struct Connection<T> {
        nodes: Vec<Option<T>>,
    }
    let connection = Option::<Connection<T>>::deserialize(from)?;
    Ok(connection.into_iter().flat_map(|connection| connection.nodes).flatten().collect())
}

pub fn login<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<String, D::Error> {
    login_if_any(from).map(|login| login.unwrap_or_else(|| GHOST.into()))
}

pub fn login_if_any<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    struct Actor {
        login: String,
    }
    Ok(Option::<Actor>::deserialize(from)?.map(|actor| actor.login))
}

pub fn time<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<u64, D::Error> {
    let time = String::deserialize(from)?;
    seconds(&time).ok_or_else(|| D::Error::custom(format!("{time} is no time")))
}

pub fn time_if_any<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<Option<u64>, D::Error> {
    Ok(Option::<String>::deserialize(from)?.and_then(|time| seconds(&time)))
}

/// A time such as `2026-12-27T21:49:24Z` in seconds since the epoch.
pub fn seconds(time: &str) -> Option<u64> {
    let mut numbers = time.split(|c: char| !c.is_ascii_digit()).map(|number| number.parse::<u64>().ok());
    let mut next = || numbers.next().flatten();
    let (year, month, day, hour, minute, second) = (next()?, next()?, next()?, next()?, next()?, next()?);
    // Counted from March, so that the day a leap year has more is its last.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day;
    Some((((days - 719_469) * 24 + hour) * 60 + minute) * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::seconds;

    #[test]
    fn a_time_is_read_across_leap_days_and_years() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2024-02-29T12:00:01Z"), Some(1_709_208_001));
        assert_eq!(seconds("2024-03-01T00:00:00Z"), Some(1_709_251_200));
        assert_eq!(seconds("2026-12-27T13:59:23.3712470Z"), Some(1_798_379_963));
        assert_eq!(seconds("soon"), None);
    }
}
