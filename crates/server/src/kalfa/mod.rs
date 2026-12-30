//! What [kalfa](https://github.com/kinesium/kalfa) has of a project: the one list of its work, which every agent and
//! harness has whether Casterm is there or not. Casterm shows it and changes it with kalfa's own commands.

mod cards;
pub mod work;

/// How kalfa calls Casterm where it names a session of it, after the program that `KALFA_HOST` names.
const HOST: &str = "casterm";
