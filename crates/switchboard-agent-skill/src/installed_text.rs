//! What tells our files from the person's: the last line has the digest of the text before it.
use sha2::{Digest as _, Sha512};

const BEGIN: &str = "<!-- Installed by Switchboard. sha512:";
const END: &str = " -->\n";

fn digest(text: &str) -> String {
    Sha512::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The text as it is written.
pub fn installed(text: &str) -> String {
    let mut text = text.to_owned();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let digest = digest(&text);
    format!("{text}{BEGIN}{digest}{END}")
}

/// Whether the file is as one of our versions wrote it, this one or another.
pub fn is_ours(file: &str) -> bool {
    let Some((text, line)) = file.rfind(BEGIN).map(|at| file.split_at(at)) else {
        return false;
    };
    line.strip_prefix(BEGIN)
        .and_then(|line| line.strip_suffix(END))
        .is_some_and(|written| written == digest(text))
}

#[cfg(test)]
#[path = "installed_text_test.rs"]
mod tests;
