//! Our servers in `~/.claude.json`, which only Claude itself changes. It has no command to
//! change a server, so a present one is taken out and added again. The record has both entries
//! before the first step, and the next start finishes what was begun.

use crate::{
    json_settings::url_key,
    json_text,
    owner_file::{self, FileProblem},
    personal_settings::PersonalSettings,
    program_ports::ClaudeServers,
    server_kind::kind_of,
    setup_record::{Added, AddedServer, ServerSwap, SettingsFile, SetupRecord},
};
use serde_json::{Map, Value};
use switchboard_harness_baseline::{
    PlainServer, RouterEndpoints, RouterTools, claude_server, json_server_url,
};

const FILE: SettingsFile = SettingsFile::ClaudeServers;

pub struct ClaudeSetup<'a> {
    pub settings: &'a PersonalSettings,
    pub claude: &'a dyn ClaudeServers,
    pub record: &'a mut SetupRecord,
}

fn said(action: &str, reason: &str) -> FileProblem {
    FileProblem::Program(format!("claude mcp {action}: {reason}"))
}

/// What is ours once `swap` is made.
fn after_swap(mut added: Added, name: &str, swap: &ServerSwap) -> Added {
    let url = |entry: &Option<Value>| {
        entry
            .as_ref()
            .and_then(json_server_url)
            .unwrap_or_default()
            .to_owned()
    };
    match (&swap.old, &swap.new) {
        (None, Some(_)) => {
            let server = AddedServer {
                url: url(&swap.new),
                text: None,
            };
            added.servers.insert(name.to_owned(), server);
        }
        (_, None) => {
            added.servers.remove(name);
        }
        (Some(_), Some(_)) => added.note_address(name, &url(&swap.old), &url(&swap.new)),
    }
    added
}

/// The entry with all its own fields and another address, under the key that it has.
fn with_url(entry: &Value, url: &str) -> Value {
    let mut entry = entry.clone();
    if let Some(place) = url_key(&entry).and_then(|key| entry.get_mut(key)) {
        *place = Value::from(url);
    }
    entry
}

impl ClaudeSetup<'_> {
    /// The servers that Claude has for every folder.
    pub fn servers(&self) -> Result<Map<String, Value>, FileProblem> {
        let Some(text) = owner_file::read(&self.settings.path(FILE))? else {
            return Ok(Map::new());
        };
        match json_text::read(&text)?
            .get_mut("mcpServers")
            .map(Value::take)
        {
            None => Ok(Map::new()),
            Some(Value::Object(servers)) => Ok(servers),
            Some(_) => Err(FileProblem::UnknownForm),
        }
    }

    /// Finishes what an earlier setup began. Without `router` everything of ours goes, so a
    /// server of the person's comes back with the address that it had first.
    pub async fn settle(&mut self, router: Option<&RouterEndpoints>) -> Result<(), FileProblem> {
        for (name, swap) in self.record.swaps() {
            let now = self.servers()?.remove(&name);
            let added = self.record.added(FILE);
            if now == swap.new {
                let added = after_swap(added, &name, &swap);
                self.record.end_swap(&name, Some(&added))?;
                continue;
            }
            // It was not begun, or the person has put another one there.
            let (None, Some(old)) = (now, &swap.old) else {
                self.record.end_swap(&name, None)?;
                continue;
            };
            let current = RouterTools::ALL
                .into_iter()
                .find(|tools| tools.plain_server() == name)
                .zip(router)
                .map(|(tools, router)| router.url(tools));
            let url = match current {
                Some(url) => Some(url),
                None if added.servers.contains_key(&name) => {
                    let gone = ServerSwap {
                        old: swap.old.clone(),
                        new: None,
                    };
                    let added = after_swap(added, &name, &gone);
                    self.record.end_swap(&name, Some(&added))?;
                    continue;
                }
                None => added
                    .corrected
                    .get(&name)
                    .map(|address| address.from.as_str()),
            };
            let back = url.map_or_else(|| old.clone(), |url| with_url(old, url));
            let swap = ServerSwap {
                old: Some(old.clone()),
                new: Some(back.clone()),
            };
            self.record.begin_swap(&name, &swap)?;
            let put = self.claude.add(&name, &back).await;
            put.map_err(|reason| {
                FileProblem::Program(format!(
                    "claude mcp add-json: {reason}. {name} was taken out for its new address and is not back yet; the next start tries again"
                ))
            })?;
            let mut added = after_swap(added, &name, &swap);
            if router.is_none() {
                added.corrected.remove(&name);
            }
            self.record.end_swap(&name, Some(&added))?;
        }
        Ok(())
    }

    pub async fn place(&mut self, router: &RouterEndpoints) -> Result<(), FileProblem> {
        let servers = self.servers()?;
        let mut added = self.record.added(FILE);
        added.forget_changed_servers(|name| json_server_url(servers.get(name)?));
        self.record.set_added(FILE, &added)?;
        for tools in RouterTools::ALL {
            let (name, url) = (tools.plain_server(), router.url(tools));
            let swap = match servers.get(name) {
                None => ServerSwap {
                    old: None,
                    new: Some(claude_server(url)),
                },
                Some(found)
                    if kind_of(Some(router), name, json_server_url(found))
                        == PlainServer::Earlier =>
                {
                    ServerSwap {
                        old: Some(found.clone()),
                        new: Some(with_url(found, url)),
                    }
                }
                Some(_) => continue,
            };
            self.swap(name, &swap).await?;
        }
        Ok(())
    }

    pub async fn remove(&mut self) -> Result<(), FileProblem> {
        let mut added = self.record.added(FILE);
        if added == Added::default() {
            return Ok(());
        }
        let servers = self.servers()?;
        added.forget_changed_servers(|name| json_server_url(servers.get(name)?));
        let router_entry = |name: &str| {
            servers
                .get(name)
                .filter(|entry| kind_of(None, name, json_server_url(entry)) != PlainServer::Persons)
        };
        for name in added.servers.keys() {
            if let Some(entry) = router_entry(name) {
                let swap = ServerSwap {
                    old: Some(entry.clone()),
                    new: None,
                };
                self.swap(name, &swap).await?;
            }
        }
        for (name, address) in &added.corrected {
            if let Some(entry) = router_entry(name) {
                let swap = ServerSwap {
                    old: Some(entry.clone()),
                    new: Some(with_url(entry, &address.from)),
                };
                self.swap(name, &swap).await?;
            }
        }
        // What is left is not there any more, or is the person's by now.
        self.record.set_added(FILE, &Added::default())
    }

    async fn swap(&mut self, name: &str, swap: &ServerSwap) -> Result<(), FileProblem> {
        if self.servers()?.get(name) != swap.old.as_ref() {
            return Err(FileProblem::Program(format!(
                "{name} was changed meanwhile, so it was left"
            )));
        }
        self.record
            .keep_first_copy(FILE, &self.settings.path(FILE))?;
        self.record.begin_swap(name, swap)?;
        if swap.old.is_some()
            && let Err(reason) = self.claude.remove(name).await
        {
            // It can have been stopped after it did its work. Then the next start goes on.
            if self.servers()?.get(name).is_some() {
                self.record.end_swap(name, None)?;
            }
            return Err(said("remove", &reason));
        }
        if let Some(new) = &swap.new
            && let Err(reason) = self.claude.add(name, new).await
        {
            let now = self.servers()?.remove(name);
            if now.as_ref() != Some(new) {
                if now.is_none()
                    && let Some(old) = &swap.old
                    && let Err(again) = self.claude.add(name, old).await
                {
                    return Err(FileProblem::Program(format!(
                        "claude mcp add-json: {reason}. {name} was taken out for its new address and could not be put back: {again}. The next start tries again"
                    )));
                }
                self.record.end_swap(name, None)?;
                return Err(said("add-json", &reason));
            }
        }
        let added = after_swap(self.record.added(FILE), name, swap);
        self.record.end_swap(name, Some(&added))
    }
}
