//! One line of `git ls-tree -z`, with or without `-l`.
use crate::{PluginError, plugin_reference::is_plain_file_name};

/// The longest path that the Mac's disk takes is not much longer.
const MAX_PATH_LENGTH: usize = 900;

pub(crate) struct TreeEntry {
    pub(crate) path: String,
    pub(crate) object: TreeObject,
}

pub(crate) enum TreeObject {
    Folder {
        object: String,
    },
    File {
        object: String,
        size: u64,
        executable: bool,
    },
    Link,
    Submodule,
}

pub(crate) fn parse_tree_entry(record: &[u8]) -> Result<TreeEntry, PluginError> {
    let text = std::str::from_utf8(record)
        .map_err(|_| PluginError::invalid("a file name is not readable text"))?;
    let unreadable = || PluginError::SourceUnreadable("the folder is not readable");
    let (fields, path) = text.split_once('\t').ok_or_else(unreadable)?;
    if path.len() > MAX_PATH_LENGTH || !path.split('/').all(is_plain_file_name) {
        return Err(PluginError::invalid(
            "a file name is too long or not usable on this Mac",
        ));
    }
    let mut fields = fields.split_whitespace();
    let (Some(mode), Some(_kind), Some(object)) = (fields.next(), fields.next(), fields.next())
    else {
        return Err(unreadable());
    };
    let object = object.to_owned();
    let object = match mode {
        "040000" => TreeObject::Folder { object },
        "120000" => TreeObject::Link,
        "160000" => TreeObject::Submodule,
        "100644" | "100664" | "100755" => TreeObject::File {
            object,
            size: match fields.next() {
                Some(size) => size.parse().map_err(|_| unreadable())?,
                None => 0,
            },
            executable: mode == "100755",
        },
        _ => return Err(unreadable()),
    };
    Ok(TreeEntry {
        path: path.to_owned(),
        object,
    })
}
