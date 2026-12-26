//! The value of one top-level key of a small YAML text, in the plain forms that people
//! write. It never guesses: a form it does not read is an error, unless the text cannot
//! spell the key at all.
use serde_json::{Map, Value};

/// The key could be there, in a form that is not read here.
#[derive(Debug)]
pub(super) struct Unreadable;

type Reading<T> = Result<T, Unreadable>;

/// Deeper than any real file, and far from the end of the stack.
const MAX_DEPTH: usize = 32;

/// Without the word itself, only an escape in a quoted text can write it.
pub(super) fn can_spell(text: &str, word: &str) -> bool {
    text.contains(word)
        || ["\\x", "\\u", "\\U", "\\\n", "\\\r"]
            .iter()
            .any(|escape| text.contains(escape))
}

/// Every value of the key: a text that repeats it is wrong YAML, but nothing is hidden.
pub(super) fn values_of_key(text: &str, key: &str) -> Reading<Vec<Value>> {
    let mut values = Vec::new();
    if !can_spell(text, key) {
        return Ok(values);
    }
    let lines: Vec<_> = lines(text).map(Line::new).collect();
    let mut started = false;
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        at += 1;
        if line.is_empty() || (!started && line.text == "---") {
            continue;
        }
        if line.indent > 0 || line.is_item() {
            // It belongs to the key above it. Without one, the whole map is indented.
            if started {
                continue;
            }
            return Err(Unreadable);
        }
        started = true;
        let Some((name, rest)) = split_key(line.text)? else {
            // Loose text cannot be a key. It only makes the YAML wrong.
            continue;
        };
        if name != key {
            continue;
        }
        let own = lines
            .iter()
            .skip(at)
            .take_while(|next| next.is_empty() || next.indent > 0 || next.is_item());
        let mut reader = Reader {
            lines: own.copied().collect(),
            at: 0,
        };
        values.push(reader.value(rest, 0, 0)?);
        if reader.next().is_some() {
            return Err(Unreadable);
        }
    }
    Ok(values)
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    // A line feed after a carriage return only adds an empty line.
    text.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
}

#[derive(Clone, Copy)]
struct Line<'a> {
    indent: usize,
    text: &'a str,
}

impl<'a> Line<'a> {
    fn new(line: &'a str) -> Self {
        let text = line.trim_start_matches(' ');
        Self {
            indent: line.len() - text.len(),
            text: text.trim_end(),
        }
    }

    fn is_empty(self) -> bool {
        self.text.is_empty() || self.text.starts_with('#')
    }

    fn is_item(self) -> bool {
        self.text == "-" || self.text.starts_with("- ")
    }
}

/// `key: rest`. None for text that is no key. Quotes are read; other special forms are not.
fn split_key(text: &str) -> Reading<Option<(String, &str)>> {
    if text.starts_with(['"', '\'']) {
        let (name, rest) = quoted(text)?;
        return Ok(rest.trim_start().strip_prefix(':').map(|rest| (name, rest)));
    }
    if text.starts_with("<<")
        || text.starts_with([
            '{', '}', '[', ']', '?', '&', '*', '!', '|', '>', '%', '@', '`', ',', '\t',
        ])
        || matches!(text, "---" | "...")
    {
        return Err(Unreadable);
    }
    Ok(text
        .match_indices(':')
        .find_map(|(index, _)| {
            let rest = text.get(index + 1..)?;
            (rest.is_empty() || rest.starts_with([' ', '\t'])).then_some((index, rest))
        })
        .and_then(|(index, rest)| Some((text.get(..index)?.trim_end().to_owned(), rest))))
}

/// A quoted text at the start, and what follows it.
fn quoted(text: &str) -> Reading<(String, &str)> {
    let mut characters = text.char_indices().peekable();
    let (_, quote) = characters.next().ok_or(Unreadable)?;
    let mut content = String::new();
    while let Some((index, character)) = characters.next() {
        if character == quote {
            if quote == '\'' && characters.next_if(|(_, next)| *next == '\'').is_some() {
                content.push('\'');
                continue;
            }
            return Ok((content, text.get(index + 1..).ok_or(Unreadable)?));
        }
        if quote == '"' && character == '\\' {
            content.push(match characters.next() {
                Some((_, escaped @ ('"' | '\\' | '/'))) => escaped,
                Some((_, 'n')) => '\n',
                Some((_, 't')) => '\t',
                Some(_) | None => return Err(Unreadable),
            });
        } else {
            content.push(character);
        }
    }
    Err(Unreadable)
}

/// The lines below one key.
struct Reader<'a> {
    lines: Vec<Line<'a>>,
    at: usize,
}

impl<'a> Reader<'a> {
    fn next(&mut self) -> Option<Line<'a>> {
        while self.lines.get(self.at)?.is_empty() {
            self.at += 1;
        }
        self.lines.get(self.at).copied()
    }

    /// What stands behind `key:` or in the lines below it.
    fn value(&mut self, rest: &str, indent: usize, depth: usize) -> Reading<Value> {
        let rest = rest.trim();
        if !rest.is_empty() && !rest.starts_with('#') {
            return self.scalar(rest, indent);
        }
        match self.next() {
            Some(line) if line.indent > indent => self.node(indent + 1, depth),
            Some(line) if line.indent == indent && line.is_item() => self.list(indent, depth),
            Some(_) | None => Ok(Value::Null),
        }
    }

    fn node(&mut self, least: usize, depth: usize) -> Reading<Value> {
        let line = self.next().ok_or(Unreadable)?;
        if depth > MAX_DEPTH || line.indent < least || line.text.starts_with('\t') {
            return Err(Unreadable);
        }
        if line.is_item() {
            return self.list(line.indent, depth);
        }
        // A quoted text can go on in the next line. A key cannot.
        let open = line.text.starts_with(['"', '\'']) && quoted(line.text).is_err();
        if open || line.text.starts_with(['{', '[', '|', '>']) || split_key(line.text)?.is_none() {
            self.at += 1;
            return self.scalar(line.text, least - 1);
        }
        self.map(line.indent, depth)
    }

    fn list(&mut self, indent: usize, depth: usize) -> Reading<Value> {
        let mut items = Vec::new();
        while let Some(line) = self.next() {
            if line.indent != indent || !line.is_item() {
                break;
            }
            let after = line.text.get(1..).ok_or(Unreadable)?;
            let text = after.trim_start_matches(' ');
            if text.is_empty() || text.starts_with('#') {
                self.at += 1;
                items.push(match self.next() {
                    Some(next) if next.indent > indent => self.node(indent + 1, depth + 1)?,
                    Some(_) | None => Value::Null,
                });
                continue;
            }
            // The rest of the line is the first line of the item.
            let slot = self.lines.get_mut(self.at).ok_or(Unreadable)?;
            *slot = Line {
                indent: indent + 1 + (after.len() - text.len()),
                text,
            };
            items.push(self.node(indent + 1, depth + 1)?);
        }
        self.ended(indent)?;
        Ok(Value::Array(items))
    }

    fn map(&mut self, indent: usize, depth: usize) -> Reading<Value> {
        let mut fields = Map::new();
        while let Some(line) = self.next() {
            if line.indent != indent || line.is_item() {
                break;
            }
            let (name, rest) = split_key(line.text)?.ok_or(Unreadable)?;
            self.at += 1;
            let value = self.value(rest, indent, depth + 1)?;
            if fields.insert(name, value).is_some() {
                return Err(Unreadable);
            }
        }
        self.ended(indent)?;
        Ok(Value::Object(fields))
    }

    /// Nothing deeper may be left over.
    fn ended(&mut self, indent: usize) -> Reading<()> {
        match self.next() {
            Some(line) if line.indent > indent => Err(Unreadable),
            Some(_) | None => Ok(()),
        }
    }

    /// One value, with the deeper lines that continue it.
    fn scalar(&mut self, first: &str, indent: usize) -> Reading<Value> {
        let start = self.at;
        while self
            .lines
            .get(self.at)
            .is_some_and(|line| line.text.is_empty() || line.indent > indent)
        {
            self.at += 1;
        }
        let more = self
            .lines
            .get(start..self.at)
            .unwrap_or_default()
            .iter()
            .map(|line| line.text);
        if first.starts_with(['|', '>']) {
            let lines = more.collect::<Vec<_>>().join("\n");
            return Ok(Value::String(lines.trim_end().to_owned()));
        }
        let text = std::iter::once(first)
            .chain(more)
            .collect::<Vec<_>>()
            .join(" ");
        if first.starts_with(['{', '[']) {
            return serde_json::from_str(&text).map_err(|_| Unreadable);
        }
        if first.starts_with(['"', '\'']) {
            let (content, rest) = quoted(&text)?;
            let rest = rest.trim();
            return if rest.is_empty() || rest.starts_with('#') {
                Ok(Value::String(content))
            } else {
                Err(Unreadable)
            };
        }
        if first.starts_with(['&', '*', '!', '%', '@', '`']) {
            return Err(Unreadable);
        }
        let plain = text.split(" #").next().unwrap_or_default().trim_end();
        if plain.contains(": ") || plain.ends_with(':') {
            return Err(Unreadable);
        }
        Ok(match plain {
            "~" | "null" => Value::Null,
            plain => Value::String(plain.to_owned()),
        })
    }
}

#[cfg(test)]
#[path = "yaml_key_test.rs"]
mod tests;
