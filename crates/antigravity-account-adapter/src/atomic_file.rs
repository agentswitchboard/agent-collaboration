//! Publish a complete settings file in the already verified parent directory.
use crate::AntigravityAdapterError as Error;
use rustix::{
    fs::{AtFlags, Mode, OFlags, openat, renameat, unlinkat},
    io::Errno,
};
use std::fs::File;

const TEMPORARY_SLOTS: u32 = 64;

pub(crate) fn write_atomically(
    directory: &File,
    destination: &str,
    write: impl FnOnce(&mut File) -> Result<(), Error>,
) -> Result<(), Error> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    for slot in 0..TEMPORARY_SLOTS {
        let name = format!(".{destination}.{}.{slot}.tmp", std::process::id());
        let fd = match openat(
            directory,
            &name,
            flags,
            Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::ROTH,
        ) {
            Ok(fd) => fd,
            Err(Errno::EXIST) => continue,
            Err(errno) => return Err(std::io::Error::from(errno).into()),
        };
        let mut file = File::from(fd);
        let published = write(&mut file).and_then(|()| {
            file.sync_all()?;
            renameat(directory, &name, directory, destination).map_err(std::io::Error::from)?;
            Ok(())
        });
        if let Err(error) = published {
            let _removed = unlinkat(directory, &name, AtFlags::empty());
            return Err(error);
        }
        directory.sync_all()?;
        return Ok(());
    }
    Err(Error::InvalidProfileDirectory {
        reason: "no free temporary file name",
    })
}

#[cfg(test)]
#[path = "atomic_file_test.rs"]
mod tests;
