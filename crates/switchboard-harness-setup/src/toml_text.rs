//! Changes server tables in Codex's `config.toml` and leaves every other byte as it is.

use toml::{Table, Value};

/// The text is not TOML, or keeps its servers in a form that cannot be added to.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("it is not TOML, or has an unknown form where our servers belong")]
pub struct UnknownForm;

pub const SERVERS: &str = "mcp_servers";

pub fn read(text: &str) -> Result<Table, UnknownForm> {
    text.parse().map_err(|_| UnknownForm)
}

/// The text of one server's table, as it is put behind `text`.
#[must_use]
pub fn block(text: &str, name: &str, server: &Table) -> String {
    let gap = if text.is_empty() || text.ends_with("\n\n") {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{gap}[{SERVERS}.{name}]\n{server}")
}

/// Puts `block`, the table of the server `name`, behind everything else.
pub fn append(text: &str, name: &str, server: &Table, block: &str) -> Result<String, UnknownForm> {
    let after = format!("{text}{block}");
    changed(text, after, |config| {
        config
            .entry(SERVERS)
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()?
            .insert(name.to_owned(), Value::Table(server.clone()));
        Some(())
    })
}

/// Replaces the address of the server `name`. It stands on a line of its own in the server's
/// table.
pub fn replace_url(text: &str, name: &str, new: &str) -> Result<String, UnknownForm> {
    let (start, end) = table_of(text, name).ok_or(UnknownForm)?;
    let table = text.get(start..end).ok_or(UnknownForm)?;
    let mut at = start;
    for line in table.split_inclusive('\n') {
        let value = line
            .trim_start()
            .strip_prefix("url")
            .and_then(|rest| rest.trim_start().strip_prefix('='))
            .map(str::trim_start);
        if let Some(value) = value {
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
            let inner = quote.and_then(|quote| value.get(1..)?.find(quote));
            // Between the quotes only, so the person's own kind of quote stays.
            let from = at + (line.len() - value.len()) + 1;
            let to = from + inner.ok_or(UnknownForm)?;
            let after = [
                text.get(..from).ok_or(UnknownForm)?,
                new,
                text.get(to..).ok_or(UnknownForm)?,
            ]
            .concat();
            return changed(text, after, |config| {
                let server = config.get_mut(SERVERS)?.get_mut(name)?.as_table_mut()?;
                server.insert("url".to_owned(), Value::from(new));
                Some(())
            });
        }
        at += line.len();
    }
    Err(UnknownForm)
}

/// Takes out the server `name`: exactly `block` where it still stands so, else its table.
pub fn remove(text: &str, name: &str, block: &str) -> Result<String, UnknownForm> {
    let is_there = read(text)?
        .get(SERVERS)
        .is_some_and(|servers| servers.get(name).is_some());
    if !is_there {
        return Ok(text.to_owned());
    }
    let mut places = text.match_indices(block);
    let (start, end) = match (places.next(), places.next()) {
        // What another program put into our table stands right behind the block.
        (Some((at, _)), None) if ends_table(text.get(at + block.len()..).unwrap_or_default()) => {
            (at, at + block.len())
        }
        _ => table_of(text, name).ok_or(UnknownForm)?,
    };
    let after = [
        text.get(..start).ok_or(UnknownForm)?,
        text.get(end..).ok_or(UnknownForm)?,
    ]
    .concat();
    changed(text, after, |config| {
        let servers = config.get_mut(SERVERS)?.as_table_mut()?;
        servers.remove(name);
        Some(())
    })
}

fn is_header(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// Whether a table ends where `rest` begins: only blank lines and comments come before the
/// next one.
fn ends_table(rest: &str) -> bool {
    rest.lines()
        .find(|line| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with('#')
        })
        .is_none_or(is_header)
}

/// From the header of the server's own table to the last line of it and of the tables below it.
/// Blank lines and comments behind that belong to what follows.
fn table_of(text: &str, name: &str) -> Option<(usize, usize)> {
    let path = |line: &str| -> Option<Vec<String>> {
        let inner = line.trim_start().strip_prefix('[')?;
        let inner = inner.get(..inner.find(']')?)?;
        let parts = inner
            .split('.')
            .map(|part| part.trim().trim_matches(['"', '\'']));
        Some(parts.map(str::to_owned).collect())
    };
    let is_ours = |line: &str| {
        path(line).is_some_and(|path| {
            path.first().is_some_and(|first| first == SERVERS)
                && path.get(1).is_some_and(|second| second == name)
        })
    };
    let mut found: Option<(usize, usize)> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let end = at + line.len();
        let content = line.trim();
        match &mut found {
            None if is_header(line) && is_ours(line) => found = Some((at, end)),
            Some(_) if is_header(line) && !is_ours(line) => break,
            Some((_, last)) if !content.is_empty() && !content.starts_with('#') => *last = end,
            None | Some(_) => {}
        }
        at = end;
    }
    found
}

fn changed(
    before: &str,
    after: String,
    change: impl FnOnce(&mut Table) -> Option<()>,
) -> Result<String, UnknownForm> {
    let mut expected = read(before)?;
    change(&mut expected).ok_or(UnknownForm)?;
    let mut found = read(&after)?;
    // A `[mcp_servers]` with nothing in it says as much as none.
    for config in [&mut expected, &mut found] {
        let servers = config.get(SERVERS).and_then(Value::as_table);
        if servers.is_some_and(Table::is_empty) {
            config.remove(SERVERS);
        }
    }
    if found != expected {
        return Err(UnknownForm);
    }
    Ok(after)
}

#[cfg(test)]
#[path = "toml_text_test.rs"]
mod tests;
