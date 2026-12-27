//! Our servers and rules in a JSON settings file of Claude or Antigravity.

use crate::{
    json_text::{self, UnknownForm},
    owner_file::FileProblem,
    setup_record::{Added, AddedServer, Emptiness},
};
use serde_json::{Map, Value};
use switchboard_harness_baseline::{PlainServer, json_server_url};

const SERVERS: &str = "mcpServers";
const ALLOW: [&str; 2] = ["permissions", "allow"];

impl From<UnknownForm> for FileProblem {
    fn from(_: UnknownForm) -> Self {
        Self::UnknownForm
    }
}

/// Where a server's entry has its address. The programs know three names for it.
pub fn url_key(entry: &Value) -> Option<&'static str> {
    ["url", "serverUrl", "httpUrl"]
        .into_iter()
        .find(|key| entry.get(key).is_some())
}

/// One settings file while entries go in or out, with what of it is ours.
pub struct JsonSettings {
    text: String,
    added: Added,
}

fn owned(path: &[&str]) -> Vec<String> {
    path.iter().map(|&name| name.to_owned()).collect()
}

/// Forgets what is not ours any more. Where nothing is left, the person has written another
/// file there, and its containers are theirs. A text that cannot be read is left alone.
fn still_ours(text: &str, mut added: Added) -> Added {
    let Ok(value) = json_text::read(text) else {
        return added;
    };
    added.forget_changed_servers(|name| json_server_url(value.get(SERVERS)?.get(name)?));
    let has_rule = switchboard_harness_baseline::settings_rules(&value, "allow")
        .any(|rule| added.rules.iter().any(|ours| ours == rule));
    if has_rule || !added.servers.is_empty() || !added.corrected.is_empty() {
        added
    } else {
        Added::default()
    }
}

impl JsonSettings {
    /// A missing file and one with nothing in it are an empty object.
    pub fn open(text: Option<&str>, mut added: Added) -> Self {
        let before = match text {
            None => Some(Emptiness::Missing),
            Some(text) if text.trim().is_empty() => Some(Emptiness::Blank(text.to_owned())),
            Some(_) => None,
        };
        let text = match (&before, text) {
            (None, Some(text)) => {
                added = still_ours(text, added);
                text.to_owned()
            }
            (Some(_), _) | (None, None) => {
                // Whatever was ours in it is gone with the rest.
                added = Added {
                    before,
                    ..Added::default()
                };
                "{}\n".to_owned()
            }
        };
        Self { text, added }
    }

    pub fn finish(self) -> (Option<String>, Added) {
        let is_ours_alone = json_text::is_blank(&self.text, &[]);
        match (&self.added.before, is_ours_alone) {
            (Some(Emptiness::Missing), true) => (None, Added::default()),
            (Some(Emptiness::Blank(text)), true) => (Some(text.clone()), Added::default()),
            (Some(_), false) | (None, _) => (Some(self.text), self.added),
        }
    }

    pub fn value(&self) -> Result<Value, UnknownForm> {
        json_text::read(&self.text)
    }

    /// Remembers a container that is empty before our first entry goes in.
    fn note_if_empty(&mut self, path: &[&str], found: &Value) {
        let is_empty = found.as_array().is_some_and(Vec::is_empty)
            || found.as_object().is_some_and(Map::is_empty);
        let path = owned(path);
        if is_empty && !self.added.opened.contains(&path) && !self.added.filled.contains(&path) {
            self.added.filled.push(path);
        }
    }

    /// Makes sure that the member `name` of the object at `parent` is a container of the kind
    /// of `empty`.
    fn open_container(
        &mut self,
        parent: &[&str],
        name: &str,
        empty: &Value,
    ) -> Result<(), UnknownForm> {
        let value = self.value()?;
        let outer = parent
            .iter()
            .try_fold(&value, |value, name| value.get(name))
            .ok_or(UnknownForm)?;
        let path = [parent, &[name]].concat();
        match outer.get(name) {
            None => {
                self.note_if_empty(parent, outer);
                self.text = json_text::add_member(&self.text, parent, name, empty)?;
                self.added.opened.push(owned(&path));
            }
            Some(found)
                if found.is_array() == empty.is_array()
                    && found.is_object() == empty.is_object() =>
            {
                self.note_if_empty(&path, found);
            }
            Some(_) => return Err(UnknownForm),
        }
        Ok(())
    }

    /// Closes what was opened or filled for our entries and has none left.
    fn close_containers(&mut self) -> Result<(), UnknownForm> {
        for path in self.added.opened.clone().iter().rev() {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            if json_text::is_blank(&self.text, &path)
                && let Some((name, parent)) = path.split_last()
            {
                self.text = json_text::remove_member(&self.text, parent, name)?;
            }
        }
        for path in self.added.filled.clone() {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            self.text = json_text::close_emptied(&self.text, &path)?;
        }
        Ok(())
    }

    pub fn allow(&mut self, rules: &[String]) -> Result<(), UnknownForm> {
        let value = self.value()?;
        let had: Vec<&str> =
            switchboard_harness_baseline::settings_rules(&value, "allow").collect();
        let missing: Vec<String> = rules
            .iter()
            .filter(|rule| !had.contains(&rule.as_str()))
            .cloned()
            .collect();
        // What the person took out again is not ours any more until it is put back.
        self.added.rules.retain(|rule| had.contains(&rule.as_str()));
        if missing.is_empty() {
            return Ok(());
        }
        let [permissions, allow] = ALLOW;
        self.open_container(&[], permissions, &Value::Object(Map::new()))?;
        self.open_container(&[permissions], allow, &Value::Array(Vec::new()))?;
        self.text = json_text::add_values(&self.text, &ALLOW, &missing)?;
        self.added.rules.extend(missing);
        Ok(())
    }

    /// Takes out the rules that we added and that `take` names.
    pub fn disallow(&mut self, take: impl Fn(&str) -> bool) -> Result<(), UnknownForm> {
        let (ours, kept) = std::mem::take(&mut self.added.rules)
            .into_iter()
            .partition(|rule| take(rule));
        self.added.rules = kept;
        for rule in ours {
            self.text = json_text::remove_value(&self.text, &ALLOW, &rule)?;
        }
        self.close_containers()
    }

    pub fn servers(&self) -> Result<Map<String, Value>, UnknownForm> {
        match self.value()?.get_mut(SERVERS).map(Value::take) {
            None => Ok(Map::new()),
            Some(Value::Object(servers)) => Ok(servers),
            Some(_) => Err(UnknownForm),
        }
    }

    /// Adds each server that is missing, and corrects an earlier address of this Mac's Router.
    /// `kind` tells what an address under a name is.
    pub fn place_servers(
        &mut self,
        wanted: &[(&'static str, &str, Value)],
        kind: impl Fn(&str, Option<&str>) -> PlainServer,
    ) -> Result<(), UnknownForm> {
        let servers = self.servers()?;
        for (name, url, entry) in wanted {
            let Some(found) = servers.get(*name) else {
                self.open_container(&[], SERVERS, &Value::Object(Map::new()))?;
                self.text = json_text::add_member(&self.text, &[SERVERS], name, entry)?;
                let server = AddedServer {
                    url: (*url).to_owned(),
                    text: None,
                };
                self.added.servers.insert((*name).to_owned(), server);
                continue;
            };
            let old = json_server_url(found);
            if let (PlainServer::Earlier, Some(old)) = (kind(name, old), old) {
                self.replace_url(name, found, url)?;
                self.added.note_address(name, old, url);
            }
        }
        Ok(())
    }

    fn replace_url(&mut self, name: &str, entry: &Value, url: &str) -> Result<(), UnknownForm> {
        let key = url_key(entry).ok_or(UnknownForm)?;
        self.text = json_text::replace_text(&self.text, &[SERVERS, name, key], url)?;
        Ok(())
    }

    /// Takes out the servers that we added and gives the corrected ones their address back.
    /// A server that the person has changed into one of their own stays.
    pub fn remove_servers(
        &mut self,
        kind: impl Fn(&str, Option<&str>) -> PlainServer,
    ) -> Result<(), UnknownForm> {
        let servers = self.servers()?;
        let is_router = |name: &str| {
            servers
                .get(name)
                .is_some_and(|entry| kind(name, json_server_url(entry)) != PlainServer::Persons)
        };
        for name in std::mem::take(&mut self.added.servers).into_keys() {
            if is_router(&name) {
                self.text = json_text::remove_member(&self.text, &[SERVERS], &name)?;
            }
        }
        for (name, address) in std::mem::take(&mut self.added.corrected) {
            if let Some(entry) = servers.get(&name).filter(|_| is_router(&name)) {
                self.replace_url(&name, entry, &address.from)?;
            }
        }
        self.close_containers()
    }

    /// Forgets the containers once nothing of ours is in the file.
    pub fn forget_containers(&mut self) {
        self.added.opened.clear();
        self.added.filled.clear();
    }
}
