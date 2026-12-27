//! One list of the threads in several Codex folders: the owner's own and those of the managed
//! accounts. One cursor, a time and a thread id, holds for all of them.
use crate::{StoredThreadCatalog, StoredThreadCursor, StoredThreadQuery, StoredThreadSort};
use futures_util::future::join_all;
use sqlx::{Row as _, sqlite::SqliteRow};
use std::path::{Path, PathBuf};

/// Whose folder a thread is stored in.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ThreadFolder {
    Owner,
    /// The account at this place in the list that the catalogues were opened with.
    Account(usize),
}

pub struct MergedThread {
    pub folder: ThreadFolder,
    /// The cursor for everything after this thread.
    pub position: StoredThreadCursor,
    pub row: SqliteRow,
}

pub struct MergedThreadPage {
    pub threads: Vec<MergedThread>,
    pub has_more: bool,
}

struct OpenFolder {
    folder: ThreadFolder,
    catalogue: StoredThreadCatalog,
}

pub struct MergedThreadCatalogs {
    open: Vec<OpenFolder>,
    incomplete: bool,
}

impl MergedThreadCatalogs {
    /// The owner's catalogue has to open, unless there are accounts and the owner never ran
    /// Codex outside of them. An account in which Codex never ran has none, and is
    /// left out. Any other account that cannot be read makes the list incomplete.
    pub async fn open(owner: &Path, accounts: &[PathBuf]) -> Result<Self, sqlx::Error> {
        let mut merged = Self {
            open: Vec::with_capacity(accounts.len() + 1),
            incomplete: false,
        };
        if accounts.is_empty() || tokio::fs::try_exists(owner.join("state_5.sqlite")).await? {
            merged.open.push(OpenFolder {
                folder: ThreadFolder::Owner,
                catalogue: StoredThreadCatalog::open(owner).await?,
            });
        }
        let opened = join_all(accounts.iter().map(|home| open_account(home))).await;
        for (index, opened) in opened.into_iter().enumerate() {
            match opened {
                Ok(None) => {}
                Ok(Some(catalogue)) => merged.open.push(OpenFolder {
                    folder: ThreadFolder::Account(index),
                    catalogue,
                }),
                Err(_) => merged.incomplete = true,
            }
        }
        Ok(merged)
    }

    /// Whether threads of an account are missing from the pages so far.
    #[must_use]
    pub fn is_incomplete(&self) -> bool {
        self.incomplete
    }

    /// The next threads of all folders in the order of the query. The query's filters hold in
    /// every folder, so the page is the same as one merged first and filtered afterwards.
    pub async fn read_page(
        &mut self,
        query: &StoredThreadQuery,
    ) -> Result<MergedThreadPage, sqlx::Error> {
        let reads = self.open.iter().map(|open| read_folder(open, query));
        let mut pages = Vec::with_capacity(self.open.len());
        let reads = join_all(reads).await;
        for (open, read) in self.open.iter().zip(reads) {
            match read {
                Ok(threads) => pages.push(threads),
                Err(error) if open.folder == ThreadFolder::Owner => return Err(error),
                Err(_) => self.incomplete = true,
            }
        }
        let (threads, has_more) =
            merge_pages(pages, query.page_size, |thread: &MergedThread| Position {
                time: thread.position.sort_value,
                id: &thread.position.session_id,
                folder: thread.folder,
            });
        Ok(MergedThreadPage { threads, has_more })
    }

    pub async fn close(self) {
        for open in self.open {
            open.catalogue.close().await;
        }
    }
}

async fn open_account(home: &Path) -> Result<Option<StoredThreadCatalog>, sqlx::Error> {
    if !tokio::fs::try_exists(home.join("state_5.sqlite")).await? {
        return Ok(None);
    }
    StoredThreadCatalog::open_with_short_wait(home)
        .await
        .map(Some)
}

async fn read_folder(
    open: &OpenFolder,
    query: &StoredThreadQuery,
) -> Result<Vec<MergedThread>, sqlx::Error> {
    let time_column = match query.sort {
        StoredThreadSort::Created => "created_at_ms",
        StoredThreadSort::Updated => "recency_at_ms",
    };
    let rows = open.catalogue.read_page(query).await?;
    rows.into_iter()
        .map(|row| {
            Ok(MergedThread {
                folder: open.folder,
                position: StoredThreadCursor {
                    sort_value: row.try_get(time_column)?,
                    session_id: row.try_get("id")?,
                },
                row,
            })
        })
        .collect()
}

/// Where a thread stands in the list: newest first, those without a time last, then by id.
#[derive(Eq, PartialEq)]
struct Position<'a> {
    time: Option<i64>,
    id: &'a str,
    folder: ThreadFolder,
}

impl Position<'_> {
    fn before(&self, other: &Self) -> std::cmp::Ordering {
        (other.time, other.id, self.folder).cmp(&(self.time, self.id, other.folder))
    }
}

/// Each folder gave its first threads after the same cursor, at most a page of them. So the
/// first page of all of them together is here, and a folder with a full page may have more.
///
/// The cursor cannot tell two folders apart. A thread that stands at the same place in two of
/// them, such as in a copied folder, is therefore listed once, for the first folder.
fn merge_pages<T>(
    pages: Vec<Vec<T>>,
    page_size: usize,
    position: impl for<'a> Fn(&'a T) -> Position<'a>,
) -> (Vec<T>, bool) {
    let full_folder = pages.iter().any(|page| page.len() >= page_size);
    let mut threads: Vec<T> = pages.into_iter().flatten().collect();
    threads.sort_by(|left, right| position(left).before(&position(right)));
    threads.dedup_by(|later, first| {
        let (later, first) = (position(later), position(first));
        (later.time, later.id) == (first.time, first.id)
    });
    let has_more = full_folder || threads.len() > page_size;
    threads.truncate(page_size);
    (threads, has_more)
}

#[cfg(test)]
#[path = "merged_thread_catalogs_test.rs"]
mod tests;
