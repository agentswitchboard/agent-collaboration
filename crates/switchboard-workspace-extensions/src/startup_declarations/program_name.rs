//! The program of a command, without anything that could be an argument or a value.

/// Shown when the command is more than one program with arguments.
const SHELL: &str = "sh";
const MAX_NAME_LENGTH: usize = 64;

/// The file name of the first word. Settings before it (`TOKEN=… node`) can hold a secret
/// and are skipped. Anything unusual is shown as the shell that runs it.
pub(super) fn program_name(command: &str) -> String {
    if command.contains(['|', '&', ';', '<', '>', '(', ')', '`', '\n', '\r', '\\']) {
        return SHELL.to_owned();
    }
    let mut rest = command.trim_start();
    loop {
        let Some((word, after)) = first_word(rest) else {
            return SHELL.to_owned();
        };
        if is_setting(&word) {
            rest = after.trim_start();
            continue;
        }
        let name = word.rsplit('/').next().unwrap_or_default();
        let plain = !name.is_empty()
            && name.len() <= MAX_NAME_LENGTH
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'));
        return if plain { name } else { SHELL }.to_owned();
    }
}

fn is_setting(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// The first word with its quotes removed, and what follows. None without a word, or with
/// a quote that never ends.
fn first_word(text: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut quote = None;
    for (index, character) in text.char_indices() {
        match quote {
            Some(open) if character == open => quote = None,
            Some(_) => word.push(character),
            None if matches!(character, '"' | '\'') => quote = Some(character),
            None if character.is_whitespace() => return Some((word, text.get(index..)?)),
            None => word.push(character),
        }
    }
    (quote.is_none() && !word.is_empty()).then_some((word, ""))
}

#[cfg(test)]
#[path = "program_name_test.rs"]
mod tests;
