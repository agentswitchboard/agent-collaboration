use super::*;
use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
};

/// How a setup ends early.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    Killed,
    /// The step is refused, as by a full disk.
    Refused,
}

struct WasKilled;

/// Looks at every step and counts them.
struct Watch {
    steps: usize,
    look: Box<dyn Fn()>,
}

thread_local! {
    static NEXT: Cell<Option<(usize, Stop)>> = const { Cell::new(None) };
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

pub fn step() -> io::Result<()> {
    WATCH.with_borrow_mut(|watch| {
        if let Some(watch) = watch {
            watch.steps += 1;
            (watch.look)();
        }
    });
    match NEXT.take() {
        None => Ok(()),
        Some((0, Stop::Killed)) => resume_unwind(Box::new(WasKilled)),
        Some((0, Stop::Refused)) => Err(io::Error::other("refused")),
        Some((left, stop)) => {
            NEXT.set(Some((left - 1, stop)));
            Ok(())
        }
    }
}

/// Runs `work` and looks at each step. Tells how many there were.
pub fn watched<T>(look: impl Fn() + 'static, work: impl FnOnce() -> T) -> (T, usize) {
    WATCH.set(Some(Watch {
        steps: 0,
        look: Box::new(look),
    }));
    let done = work();
    let steps = WATCH.take().map_or(0, |watch| watch.steps);
    (done, steps)
}

/// Runs `work` with a stop after `steps` steps, and tells whether the stop was reached.
pub fn stopped_at<T>(steps: usize, stop: Stop, work: impl FnOnce() -> T) -> (Option<T>, bool) {
    NEXT.set(Some((steps, stop)));
    let done = catch_unwind(AssertUnwindSafe(work));
    let was_reached = NEXT.take().is_none();
    match done {
        Ok(done) => (Some(done), was_reached),
        Err(cause) if cause.is::<WasKilled>() => (None, was_reached),
        Err(cause) => resume_unwind(cause),
    }
}

fn texts(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(path, text)| ((*path).to_owned(), installed(text)))
        .collect()
}

/// The person writes after the folder was read and before the new file takes its place.
#[test]
fn a_file_that_changed_after_the_look_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("skill");
    let (old, new) = (
        texts(&[("SKILL.md", "old\n")]),
        texts(&[("SKILL.md", "new\n")]),
    );
    replace(&folder, &BTreeMap::new(), &old).unwrap();
    fs::write(folder.join("SKILL.md"), "mine\n").unwrap();
    for wanted in [&new, &BTreeMap::new()] {
        assert!(replace(&folder, &old, wanted).is_err());
        assert_eq!(
            fs::read_to_string(folder.join("SKILL.md")).unwrap(),
            "mine\n"
        );
        let left: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["SKILL.md"], "nothing of ours is left beside it");
    }
    assert_eq!(look(&folder).unwrap(), Found::Persons);
}

/// `SKILL.md` is what a program reads. While it is there, so is everything that it names.
#[test]
fn the_skill_is_never_there_without_its_references() {
    let one = texts(&[("SKILL.md", "one\n"), ("references/a.md", "a\n")]);
    let two = texts(&[("SKILL.md", "two\n"), ("references/b.md", "b\n")]);
    let none = BTreeMap::new();
    for (had, wanted) in [(&none, &one), (&one, &two), (&two, &none)] {
        for steps in 0..40 {
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("skill");
            if !had.is_empty() {
                replace(&folder, &none, had).unwrap();
            }
            let (_, was_reached) = stopped_at(steps, Stop::Killed, || {
                let _ = replace(&folder, had, wanted);
            });
            if let Ok(main) = fs::read_to_string(folder.join("SKILL.md")) {
                let named = if main.starts_with("one") { "a" } else { "b" };
                assert!(
                    folder.join(format!("references/{named}.md")).exists(),
                    "after {steps} steps"
                );
            }
            assert_ne!(look(&folder).unwrap(), Found::Persons);
            if !was_reached {
                break;
            }
        }
    }
}
