//! The plain servers in Codex's `config.toml`.

use crate::{
    owner_file::FileProblem,
    server_kind::kind_of,
    setup_record::{Added, Emptiness},
    toml_text::{self, SERVERS, UnknownForm},
};
use switchboard_harness_baseline::{PlainServer, RouterTools, codex_server};
use toml::{Table, Value};

impl From<UnknownForm> for FileProblem {
    fn from(_: UnknownForm) -> Self {
        Self::UnknownForm
    }
}

pub fn servers(text: &str) -> Result<Table, UnknownForm> {
    match toml_text::read(text)?.remove(SERVERS) {
        None => Ok(Table::new()),
        Some(Value::Table(servers)) => Ok(servers),
        Some(_) => Err(UnknownForm),
    }
}

/// The address of an entry that has nothing else as its target.
pub fn server_url(entry: &Value) -> Option<&str> {
    if entry.get("command").is_some() {
        return None;
    }
    entry.get("url")?.as_str()
}

pub struct CodexSettings {
    text: String,
    added: Added,
}

impl CodexSettings {
    pub fn open(text: Option<&str>, mut added: Added) -> Self {
        if text.is_none() {
            added = Added {
                before: Some(Emptiness::Missing),
                ..Added::default()
            };
        }
        Self {
            text: text.unwrap_or_default().to_owned(),
            added,
        }
    }

    pub fn finish(self) -> (Option<String>, Added) {
        if self.text.is_empty() && self.added.before == Some(Emptiness::Missing) {
            return (None, Added::default());
        }
        (Some(self.text), self.added)
    }

    pub fn has_persons_server(&self) -> Result<bool, UnknownForm> {
        let servers = servers(&self.text)?;
        Ok(RouterTools::ALL.into_iter().any(|tools| {
            let name = tools.plain_server();
            servers
                .get(name)
                .is_some_and(|entry| kind_of(None, name, server_url(entry)) == PlainServer::Persons)
        }))
    }

    pub fn place_servers(
        &mut self,
        wanted: &[(&'static str, &str)],
        kind: impl Fn(&str, Option<&str>) -> PlainServer,
    ) -> Result<(), UnknownForm> {
        let servers = servers(&self.text)?;
        self.added
            .servers
            .retain(|name, _| servers.contains_key(name));
        for (name, url) in wanted {
            let Some(found) = servers.get(*name) else {
                let entry = codex_server(url);
                let block = toml_text::block(&self.text, name, &entry);
                self.text = toml_text::append(&self.text, name, &entry, &block)?;
                self.added.servers.insert((*name).to_owned(), block);
                continue;
            };
            let old = server_url(found);
            if let (PlainServer::Earlier, Some(old)) = (kind(name, old), old) {
                self.text = toml_text::replace_url(&self.text, name, url)?;
                if let Some(block) = self.added.servers.get_mut(*name) {
                    *block = block.replace(old, url);
                } else {
                    let corrected = &mut self.added.corrected;
                    corrected
                        .entry((*name).to_owned())
                        .or_insert(old.to_owned());
                }
            }
        }
        Ok(())
    }

    pub fn remove_servers(
        &mut self,
        kind: impl Fn(&str, Option<&str>) -> PlainServer,
    ) -> Result<(), UnknownForm> {
        let servers = servers(&self.text)?;
        let is_router = |name: &str| {
            servers
                .get(name)
                .is_some_and(|entry| kind(name, server_url(entry)) != PlainServer::Persons)
        };
        for (name, block) in std::mem::take(&mut self.added.servers) {
            if is_router(&name) {
                self.text = toml_text::remove(&self.text, &name, &block)?;
            }
        }
        for (name, old) in std::mem::take(&mut self.added.corrected) {
            if is_router(&name) {
                self.text = toml_text::replace_url(&self.text, &name, &old)?;
            }
        }
        Ok(())
    }
}
