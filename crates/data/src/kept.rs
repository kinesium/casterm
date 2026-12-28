//! What the user says of a project's databases: those they added, without the passwords, and which are open to agents.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use casterm_proto::paths;
use serde::{Deserialize, Serialize};

use crate::{Address, keychain};

const FILE: &str = "databases.json";

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Kept {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<Added>,
    /// The names of those that agents may change without asking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_to_agents: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Added {
    pub name: String,
    address: String,
}

impl Added {
    pub fn address(&self) -> Option<Address> {
        Address::read(&self.address, &paths::user_home())
            .or_else(|| Some(Address::Sqlite(paths::expand(&self.address))))
    }
}

impl Kept {
    pub fn read(folder: &Path) -> Result<Self> {
        let file = folder.join(FILE);
        match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("{} cannot be read", file.display())),
            Err(_) => Ok(Self::default()),
        }
    }

    pub fn write(&self, folder: &Path) -> Result<()> {
        Ok(paths::write(&folder.join(FILE), &serde_json::to_string_pretty(self)?)?)
    }

    /// Adds an address, with its password in the keychain, and gives the name it has from then on.
    pub fn add(&mut self, address: &str, root: &Path) -> Result<String> {
        let path = root.join(paths::expand(address));
        let read = Address::read(address, root).or_else(|| path.is_file().then_some(Address::Sqlite(path)));
        let address =
            read.context("this is no address of a database, such as postgres://me@example.com/shop or a file")?;
        let shown = address.to_string();
        if let Some(password) = address.password() {
            keychain::keep(&shown, password)?;
        }
        self.added.retain(|added| added.address != shown);
        let is_taken = |name: &str| self.added.iter().any(|added| added.name == name);
        let numbered = (2..).map(|number| format!("{} {number}", address.name()));
        let name = std::iter::once(address.name()).chain(numbered).find(|name| !is_taken(name));
        let name = name.context("there is no name left for it")?;
        ensure!(!name.is_empty(), "this names no database");
        self.added.push(Added { name: name.clone(), address: shown });
        Ok(name)
    }

    pub fn forget(&mut self, name: &str) {
        for added in self.added.extract_if(.., |added| added.name == name) {
            keychain::forget(&added.address);
        }
        self.open_to_agents.retain(|open| open != name);
    }
}
