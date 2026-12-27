//! Changes entries in a JSON text and leaves every other byte as it is, comments, order and
//! spacing included. What it adds, it can take out again.

use jsonc_parser::{
    ParseOptions,
    ast::{self, ObjectPropName},
    common::Ranged as _,
};
use serde_json::Value;
use std::{collections::BTreeSet, ops::Range};

/// The text is not JSON, or has something else where an entry belongs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("it is not JSON, or has an unknown form where our entries belong")]
pub struct UnknownForm;

const OPTIONS: ParseOptions = ParseOptions {
    allow_comments: true,
    allow_trailing_commas: true,
    allow_loose_object_property_names: false,
    allow_missing_commas: false,
    allow_single_quoted_strings: false,
    allow_hexadecimal_numbers: false,
    allow_unary_plus_numbers: false,
    allow_bare_decimal_point_numbers: false,
    allow_non_finite_numbers: false,
    allow_extended_string_escapes: false,
};

/// Reads the text; a member that stands twice is an unknown form, because it is not clear
/// which one a program takes.
pub fn read(text: &str) -> Result<Value, UnknownForm> {
    let root = parse(text)?;
    unique_members(&root)?;
    Ok(root.into())
}

fn parse(text: &str) -> Result<ast::Value<'_>, UnknownForm> {
    jsonc_parser::parse_to_ast(text, &Default::default(), &OPTIONS)
        .ok()
        .and_then(|parsed| parsed.value)
        .ok_or(UnknownForm)
}

fn unique_members(value: &ast::Value<'_>) -> Result<(), UnknownForm> {
    match value {
        ast::Value::Object(object) => {
            let mut names = BTreeSet::new();
            object.properties.iter().try_for_each(|member| {
                if !names.insert(member.name.as_str()) {
                    return Err(UnknownForm);
                }
                unique_members(&member.value)
            })
        }
        ast::Value::Array(array) => array.elements.iter().try_for_each(unique_members),
        ast::Value::StringLit(_)
        | ast::Value::NumberLit(_)
        | ast::Value::BooleanLit(_)
        | ast::Value::NullKeyword(_) => Ok(()),
    }
}

/// An object or a list, and where each of its items stands.
struct Container {
    range: Range<usize>,
    items: Vec<Range<usize>>,
}

fn range(ranged: &impl jsonc_parser::common::Ranged) -> Range<usize> {
    let range = ranged.range();
    range.start..range.end
}

fn member_range(member: &ast::ObjectProp<'_>) -> Range<usize> {
    let name = match &member.name {
        ObjectPropName::String(name) => name.range().start,
        ObjectPropName::Word(name) => name.range().start,
    };
    name..member.value.range().end
}

fn find<'a, 'b>(root: &'b ast::Value<'a>, path: &[&str]) -> Option<&'b ast::Value<'a>> {
    path.iter().try_fold(root, |value, name| {
        let ast::Value::Object(object) = value else {
            return None;
        };
        let mut members = object.properties.iter();
        members
            .find(|member| member.name.as_str() == *name)
            .map(|member| &member.value)
    })
}

fn container(value: &ast::Value<'_>) -> Result<Container, UnknownForm> {
    match value {
        ast::Value::Object(object) => Ok(Container {
            range: range(object),
            items: object.properties.iter().map(member_range).collect(),
        }),
        ast::Value::Array(array) => Ok(Container {
            range: range(array),
            items: array.elements.iter().map(range).collect(),
        }),
        ast::Value::StringLit(_)
        | ast::Value::NumberLit(_)
        | ast::Value::BooleanLit(_)
        | ast::Value::NullKeyword(_) => Err(UnknownForm),
    }
}

/// `text` from `range`; the parser's ranges always lie in it.
fn part(text: &str, range: Range<usize>) -> &str {
    text.get(range).unwrap_or_default()
}

/// The white space directly before `at`.
fn space_before(text: &str, at: usize) -> Range<usize> {
    let before = part(text, 0..at);
    before.trim_end_matches([' ', '\t', '\n', '\r']).len()..at
}

/// How the line on which `at` stands is indented.
fn indent_at(text: &str, at: usize) -> &str {
    let line = part(text, 0..at).rfind('\n').map_or(0, |end| end + 1);
    let rest = part(text, line..at);
    part(
        rest,
        0..rest.len() - rest.trim_start_matches([' ', '\t']).len(),
    )
}

/// One step of indentation, as the first indented line of the file has it.
fn indent_step(text: &str) -> &str {
    text.lines()
        .map(|line| {
            part(
                line,
                0..line.len() - line.trim_start_matches([' ', '\t']).len(),
            )
        })
        .find(|indent| !indent.is_empty())
        .unwrap_or("  ")
}

/// Puts `items` behind the last item of `container`.
fn append(text: &str, container: &Container, items: &[String]) -> String {
    let mut added = String::new();
    let at = if let Some(last) = container.items.last() {
        let space = part(text, space_before(text, last.start));
        let space = if space.is_empty() { " " } else { space };
        for item in items {
            added.push(',');
            added.push_str(space);
            added.push_str(item);
        }
        last.end
    } else {
        let outer = indent_at(text, container.range.start);
        let step = indent_step(text);
        for (index, item) in items.iter().enumerate() {
            added.push_str(if index == 0 { "\n" } else { ",\n" });
            added.push_str(outer);
            added.push_str(step);
            added.push_str(item);
        }
        added.push('\n');
        added.push_str(outer);
        container.range.start + 1
    };
    splice(text, at..at, &added)
}

fn splice(text: &str, range: Range<usize>, new: &str) -> String {
    [
        part(text, 0..range.start),
        new,
        part(text, range.end..text.len()),
    ]
    .concat()
}

/// `value` as it stands on a line with the indentation `outer`.
fn written(text: &str, outer: &str, value: &Value) -> String {
    let Ok(pretty) = serde_json::to_string_pretty(value) else {
        return value.to_string();
    };
    let step = indent_step(text);
    let mut lines = pretty.lines();
    let mut written = lines.next().unwrap_or_default().to_owned();
    for line in lines {
        let content = line.trim_start_matches(' ');
        written.push('\n');
        written.push_str(outer);
        written.push_str(&step.repeat((line.len() - content.len()) / 2));
        written.push_str(content);
    }
    written
}

/// Adds the member `name` with `value` to the object at `path`, which is there.
pub fn add_member(
    text: &str,
    path: &[&str],
    name: &str,
    value: &Value,
) -> Result<String, UnknownForm> {
    let root = parse(text)?;
    let object = find(&root, path).ok_or(UnknownForm)?;
    if !matches!(object, ast::Value::Object(_)) {
        return Err(UnknownForm);
    }
    let container = container(object)?;
    let outer = match container.items.last() {
        Some(last) => indent_at(text, last.start).to_owned(),
        None => format!(
            "{}{}",
            indent_at(text, container.range.start),
            indent_step(text)
        ),
    };
    let member = format!("{}: {}", Value::from(name), written(text, &outer, value));
    changed(text, &append(text, &container, &[member]), |root| {
        let object = at_path(root, path)?.as_object_mut()?;
        object.insert(name.to_owned(), value.clone());
        Some(())
    })
}

/// Adds `values` behind the others of the list at `path`, which is there.
pub fn add_values(text: &str, path: &[&str], values: &[String]) -> Result<String, UnknownForm> {
    let root = parse(text)?;
    let list = find(&root, path).ok_or(UnknownForm)?;
    if !matches!(list, ast::Value::Array(_)) {
        return Err(UnknownForm);
    }
    let items: Vec<_> = values
        .iter()
        .map(|value| Value::from(value.as_str()).to_string())
        .collect();
    changed(text, &append(text, &container(list)?, &items), |root| {
        let list = at_path(root, path)?.as_array_mut()?;
        list.extend(values.iter().map(|value| Value::from(value.as_str())));
        Some(())
    })
}

/// Replaces the text value at `path`.
pub fn replace_text(text: &str, path: &[&str], new: &str) -> Result<String, UnknownForm> {
    let root = parse(text)?;
    let Some(old @ ast::Value::StringLit(_)) = find(&root, path) else {
        return Err(UnknownForm);
    };
    let after = splice(text, range(old), &Value::from(new).to_string());
    changed(text, &after, |root| {
        *at_path(root, path)? = Value::from(new);
        Some(())
    })
}

/// Takes the member `name` out of the object at `path`. Nothing happens where it is not.
pub fn remove_member(text: &str, path: &[&str], name: &str) -> Result<String, UnknownForm> {
    let root = parse(text)?;
    let Some(object @ ast::Value::Object(members)) = find(&root, path) else {
        return Ok(text.to_owned());
    };
    let mut names = members.properties.iter();
    let Some(index) = names.position(|member| member.name.as_str() == name) else {
        return Ok(text.to_owned());
    };
    changed(text, &without(text, &container(object)?, index)?, |root| {
        at_path(root, path)?.as_object_mut()?.remove(name);
        Some(())
    })
}

/// Takes the last `value` out of the list at `path`. Nothing happens where it is not.
pub fn remove_value(text: &str, path: &[&str], value: &str) -> Result<String, UnknownForm> {
    let root = parse(text)?;
    let Some(list @ ast::Value::Array(elements)) = find(&root, path) else {
        return Ok(text.to_owned());
    };
    let is_value = |element: &ast::Value<'_>| match element {
        ast::Value::StringLit(found) => found.value.as_ref() == value,
        _ => false,
    };
    let Some(index) = elements.elements.iter().rposition(is_value) else {
        return Ok(text.to_owned());
    };
    changed(text, &without(text, &container(list)?, index)?, |root| {
        at_path(root, path)?.as_array_mut()?.remove(index);
        Some(())
    })
}

/// An object or list that [`append`] filled and that has no item left, as it was before.
pub fn close_emptied(text: &str, path: &[&str]) -> Result<String, UnknownForm> {
    let root = parse(text)?;
    let Some(value) = find(&root, path) else {
        return Ok(text.to_owned());
    };
    let container = container(value)?;
    if !container.items.is_empty() {
        return Ok(text.to_owned());
    }
    let inside = container.range.start + 1..container.range.end - 1;
    let added = format!("\n{}", indent_at(text, container.range.start));
    let after = match part(text, inside.clone()).strip_prefix(&added) {
        Some(rest) => splice(text, inside, rest),
        None => text.to_owned(),
    };
    changed(text, &after, |_| Some(()))
}

/// Whether nothing is in the object or list at `path`, not even a comment.
#[must_use]
pub fn is_blank(text: &str, path: &[&str]) -> bool {
    let Ok(root) = parse(text) else { return false };
    let Some(Ok(container)) = find(&root, path).map(container) else {
        return false;
    };
    part(text, container.range.start + 1..container.range.end - 1)
        .trim()
        .is_empty()
}

fn without(text: &str, container: &Container, index: usize) -> Result<String, UnknownForm> {
    let item = container.items.get(index).cloned().ok_or(UnknownForm)?;
    if let Some(before) = index.checked_sub(1).and_then(|at| container.items.get(at)) {
        // The comma that led to it goes too. A comment between the two stays.
        let comma = comma_after(text, before.end).ok_or(UnknownForm)?;
        let space = space_before(text, item.start);
        let space = space.start.max(comma + 1)..item.end;
        let text = splice(text, space, "");
        return Ok(splice(&text, comma..comma + 1, ""));
    }
    if let Some(next) = container.items.get(index + 1) {
        let comma = comma_after(text, item.end).ok_or(UnknownForm)?;
        let after = part(text, comma + 1..next.start);
        let space = after.len() - after.trim_start_matches([' ', '\t', '\n', '\r']).len();
        return Ok(splice(text, item.start..comma + 1 + space, ""));
    }
    let end = comma_after(text, item.end).map_or(item.end, |comma| comma + 1);
    Ok(splice(text, space_before(text, item.start).start..end, ""))
}

/// The comma behind an item, over white space and comments.
fn comma_after(text: &str, from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        let rest = text.get(at..)?;
        let skipped = rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
        let rest = rest.get(skipped..)?;
        at += skipped;
        if rest.starts_with(',') {
            return Some(at);
        }
        at += if rest.starts_with("//") {
            rest.find('\n')?
        } else if rest.starts_with("/*") {
            rest.find("*/")? + 2
        } else {
            return None;
        };
    }
}

fn at_path<'a>(root: &'a mut Value, path: &[&str]) -> Option<&'a mut Value> {
    path.iter()
        .try_fold(root, |value, name| value.get_mut(name))
}

/// `after`, if it says exactly what `before` said with `change` made. A text that came out
/// otherwise is never written.
fn changed(
    before: &str,
    after: &str,
    change: impl FnOnce(&mut Value) -> Option<()>,
) -> Result<String, UnknownForm> {
    let mut expected = read(before)?;
    change(&mut expected).ok_or(UnknownForm)?;
    if read(after)? != expected {
        return Err(UnknownForm);
    }
    Ok(after.to_owned())
}

#[cfg(test)]
#[path = "json_text_test.rs"]
mod tests;
