#![forbid(unsafe_code)]

use super::*;
use futures_util::future::LocalBoxFuture;
use hegel::generators::{self as gs, Generator as _};
use reach_test_support::ReachTracker;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Wake, Waker},
};
use tokio::sync::oneshot;

fn session(name: &str) -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {"endpointId": "claude-local", "serviceId": "019abcde-f001-7a23-8b45-6789abcdef20"},
        "sessionId": name,
    }))
    .unwrap()
}

#[derive(Default)]
struct Woken(AtomicBool);
impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Runs tasks until none of them can go on, so each step of a history is over before the next.
#[derive(Clone, Default)]
struct Tasks {
    added: Rc<RefCell<Vec<LocalBoxFuture<'static, ()>>>>,
    waiting: Rc<RefCell<Vec<LocalBoxFuture<'static, ()>>>>,
}

impl Tasks {
    fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        self.added.borrow_mut().push(Box::pin(task));
    }

    fn run_until_all_wait(&self) {
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(Arc::clone(&woken));
        let mut context = Context::from_waker(&waker);
        loop {
            woken.0.store(false, Ordering::SeqCst);
            let mut tasks = self.waiting.take();
            tasks.append(&mut self.added.borrow_mut());
            tasks.retain_mut(|task| task.as_mut().poll(&mut context).is_pending());
            self.waiting.borrow_mut().append(&mut tasks);
            if !woken.0.load(Ordering::SeqCst) && self.added.borrow().is_empty() {
                return;
            }
        }
    }
}

#[test]
fn prompts_of_one_session_go_one_behind_the_other_and_another_session_does_not_wait() {
    let line = PromptsBeforeLoad::default();
    let (one, two) = (session("one"), session("two"));
    let join =
        |target: &SessionRef| line.join(target, OperationId::generate(), InputId::generate());
    let (first, second, third, elsewhere) = (join(&one), join(&one), join(&one), join(&two));

    assert!(first.is_first() && elsewhere.is_first());
    assert!(!second.is_first() && !third.is_first());
    drop(second);
    assert!(!third.is_first(), "one in the middle left");
    drop(first);
    assert!(third.is_first() && line.someone_waits(&one));
    drop(third);
    assert!(!line.someone_waits(&one));
    assert!(join(&one).is_first());
}

fn state_of(
    line: &PromptsBeforeLoad,
    target: &SessionRef,
    operation: &OperationId,
) -> Option<State> {
    let lines = line.lines();
    let mut places = lines.get(target)?.places.values();
    let prompt = places.find(|prompt| &prompt.operation == operation)?;
    let state = *prompt.state.borrow();
    Some(state)
}

/// Two calls with one operation ID stand in the line, and only the later one is admitted. A
/// cancel of that ID finds the admitted one, and waits as long as neither is.
#[test]
fn a_cancel_finds_the_admitted_one_of_two_calls_with_the_same_id() {
    let line = PromptsBeforeLoad::default();
    let (target, operation) = (session("one"), OperationId::generate());
    let (kept, repeated) = (InputId::generate(), InputId::generate());
    let first = line.join(&target, operation.clone(), repeated);
    let second = line.join(&target, operation.clone(), kept.clone());
    let found = Rc::new(RefCell::new(None));
    let tasks = Tasks::default();
    tasks.spawn({
        let found = Rc::clone(&found);
        async move {
            let prompt = line.before_owner(&target, &operation).await;
            *found.borrow_mut() = Some(prompt.map(|prompt| prompt.input_id.clone()));
        }
    });

    tasks.run_until_all_wait();
    assert_eq!(*found.borrow(), None, "neither is on record");
    second.admitted();
    tasks.run_until_all_wait();

    assert_eq!(*found.borrow(), Some(Some(kept)));
    drop((first, second));
}

/// Nothing is cancelled when the admission fails: the prompt never was on record.
#[test]
fn a_cancel_finds_nothing_when_the_admission_fails() {
    let line = PromptsBeforeLoad::default();
    let (target, operation) = (session("one"), OperationId::generate());
    let place = line.join(&target, operation.clone(), InputId::generate());
    let found = Rc::new(RefCell::new(None));
    let tasks = Tasks::default();
    tasks.spawn({
        let found = Rc::clone(&found);
        async move {
            let prompt = line.before_owner(&target, &operation).await;
            *found.borrow_mut() = Some(prompt.is_some());
        }
    });

    tasks.run_until_all_wait();
    assert_eq!(*found.borrow(), None);
    drop(place);
    tasks.run_until_all_wait();

    assert_eq!(*found.borrow(), Some(false));
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// It joins the line. Its admission is another step.
    Prompt,
    AdmissionEnds {
        works: bool,
    },
    /// Of the newest prompts, counted from the last.
    Cancel(usize),
    CancelFirstInLine,
    Close,
    Reopen,
    LoadEnds {
        works: bool,
    },
    /// The account and the content of the first in line are ready.
    Prepared,
    OwnerAnswers {
        takes: bool,
    },
    /// Whatever the first in line waits for comes, so a history gets past its load.
    GoesOn {
        well: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    Sent,
    NotAdmitted,
    Ended(PromptNotHandedOver),
    /// The session was closed when it came, or when its load was about to start.
    WasClosed,
    LoadRefused,
    OwnerRefused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CancelAnswer {
    NotSent,
    AskedTheOwner,
}

struct Prompt {
    operation: OperationId,
    /// How often the session had been closed when it came.
    closes_before: usize,
    end: Option<End>,
    cancels: Vec<Option<CancelAnswer>>,
}

/// The stand-ins for the loader, the account and the session's owner.
struct World {
    open: bool,
    loaded: bool,
    closes: usize,
    loads: usize,
    refused_loads: usize,
    admissions: std::collections::VecDeque<oneshot::Sender<bool>>,
    load: Option<oneshot::Sender<bool>>,
    preparing: Option<oneshot::Sender<()>>,
    asking_owner: Option<oneshot::Sender<bool>>,
    prompts: Vec<Prompt>,
    sent: Vec<usize>,
}

#[derive(Clone)]
struct Rig {
    line: PromptsBeforeLoad,
    target: SessionRef,
    tasks: Tasks,
    world: Rc<RefCell<World>>,
}

impl Rig {
    fn new() -> Self {
        Self {
            line: PromptsBeforeLoad::default(),
            target: session("one"),
            tasks: Tasks::default(),
            world: Rc::new(RefCell::new(World {
                open: true,
                loaded: false,
                closes: 0,
                loads: 0,
                refused_loads: 0,
                admissions: std::collections::VecDeque::new(),
                load: None,
                preparing: None,
                asking_owner: None,
                prompts: Vec::new(),
                sent: Vec::new(),
            })),
        }
    }

    fn prompt(&self) {
        let operation = OperationId::generate();
        let place = self
            .line
            .join(&self.target, operation.clone(), InputId::generate());
        let number = {
            let mut world = self.world.borrow_mut();
            let closes_before = world.closes;
            world.prompts.push(Prompt {
                operation,
                closes_before,
                end: None,
                cancels: Vec::new(),
            });
            world.prompts.len() - 1
        };
        let (admit, admission) = oneshot::channel();
        self.world.borrow_mut().admissions.push_back(admit);
        let rig = self.clone();
        self.tasks.spawn(async move {
            let works = admission.await.unwrap();
            if !works || !rig.world.borrow().open {
                rig.end(
                    number,
                    if works {
                        End::WasClosed
                    } else {
                        End::NotAdmitted
                    },
                );
                return;
            }
            place.admitted();
            let load = |place| rig.load(place);
            let hand_over = |prompt| rig.hand_over(number, prompt);
            let end = match load_then_hand_over(place, load, hand_over).await {
                Ok(()) => End::Sent,
                Err(NotSent::Ended(reason)) => End::Ended(reason),
                Err(NotSent::Failed(end)) => end,
            };
            rig.end(number, end);
        });
    }

    fn end(&self, number: usize, end: End) {
        let earlier = self.world.borrow_mut().prompts[number].end.replace(end);
        assert_eq!(earlier, None, "a prompt ends once");
    }

    async fn load(&self, place: Arc<PlaceInLine>) -> Result<(), End> {
        let ended = {
            let mut world = self.world.borrow_mut();
            if world.loaded {
                return Ok(());
            }
            if !world.open {
                return Err(End::WasClosed);
            }
            assert!(world.load.is_none(), "two loads at once");
            let (end, ended) = oneshot::channel();
            world.load = Some(end);
            world.loads += 1;
            ended
        };
        let (tell, told) = oneshot::channel();
        let (world, closes) = (Rc::clone(&self.world), self.world.borrow().closes);
        self.tasks.spawn(async move {
            let works = ended.await.unwrap();
            {
                let mut world = world.borrow_mut();
                world.refused_loads += usize::from(!works);
                world.loaded = works && world.open && world.closes == closes;
            }
            let _the_prompt_may_have_ended = tell.send(works);
            drop(place);
        });
        if told.await.unwrap() {
            Ok(())
        } else {
            Err(End::LoadRefused)
        }
    }

    async fn hand_over(&self, number: usize, prompt: Arc<WaitingPrompt>) -> Result<(), End> {
        let (ready, prepared) = oneshot::channel();
        assert!(
            self.world.borrow_mut().preparing.replace(ready).is_none(),
            "two at once"
        );
        prepared.await.unwrap();
        // What is said here is not used when a cancel or a close came first.
        let handover = prompt.hand_over().ok_or(End::OwnerRefused)?;
        let (answer, answered) = oneshot::channel();
        assert!(
            self.world
                .borrow_mut()
                .asking_owner
                .replace(answer)
                .is_none(),
            "two at once"
        );
        if !answered.await.unwrap() {
            return Err(End::OwnerRefused);
        }
        handover.owner_took();
        let mut world = self.world.borrow_mut();
        let came_after = world.prompts[number].closes_before;
        assert_eq!(came_after, world.closes, "sent across a close");
        world.sent.push(number);
        Ok(())
    }

    fn cancel(&self, number: usize) {
        let operation = {
            let mut world = self.world.borrow_mut();
            world.prompts[number].cancels.push(None);
            world.prompts[number].operation.clone()
        };
        let index = self.world.borrow().prompts[number].cancels.len() - 1;
        let rig = self.clone();
        self.tasks.spawn(async move {
            let not_sent = match rig.line.before_owner(&rig.target, &operation).await {
                Some(prompt) => prompt.cancel().await,
                None => false,
            };
            rig.world.borrow_mut().prompts[number].cancels[index] = Some(if not_sent {
                CancelAnswer::NotSent
            } else {
                CancelAnswer::AskedTheOwner
            });
        });
    }

    fn first_in_line(&self) -> Option<usize> {
        let world = self.world.borrow();
        world.prompts.iter().position(|prompt| prompt.end.is_none())
    }

    fn waiting(&self) -> usize {
        let world = self.world.borrow();
        let waits = |prompt: &&Prompt| prompt.end.is_none();
        world.prompts.iter().filter(waits).count()
    }

    /// Labels are for the generated steps; the rest of a history runs without them.
    fn apply(&self, step: Step, reach: Option<&Mutex<ReachTracker>>) {
        let mark = |label| {
            if let Some(reach) = reach {
                reach.lock().unwrap().mark(label);
            }
        };
        let (loading, preparing, asking) = {
            let world = self.world.borrow();
            (
                world.load.is_some(),
                world.preparing.is_some(),
                world.asking_owner.is_some(),
            )
        };
        let step = match step {
            Step::GoesOn { well } if asking => Step::OwnerAnswers { takes: well },
            Step::GoesOn { .. } if preparing => Step::Prepared,
            Step::GoesOn { well } if loading => Step::LoadEnds { works: well },
            Step::GoesOn { well } => Step::AdmissionEnds { works: well },
            other => other,
        };
        match step {
            Step::Prompt => {
                self.prompt();
                self.tasks.run_until_all_wait();
            }
            Step::AdmissionEnds { works } => {
                let admission = self.world.borrow_mut().admissions.pop_front();
                if let Some(admission) = admission {
                    admission.send(works).unwrap();
                }
                self.tasks.run_until_all_wait();
            }
            Step::Cancel(back) => {
                let prompts = self.world.borrow().prompts.len();
                if let Some(number) = prompts.checked_sub(back + 1) {
                    self.cancel(number);
                }
                self.tasks.run_until_all_wait();
            }
            Step::CancelFirstInLine => {
                let Some(first) = self.first_in_line() else {
                    return;
                };
                let others = self.waiting() > 1;
                let operation = self.world.borrow().prompts[first].operation.clone();
                let state = state_of(&self.line, &self.target, &operation);
                self.cancel(first);
                self.tasks.run_until_all_wait();
                let answer = self.world.borrow().prompts[first].cancels.last().copied();
                if asking {
                    assert_eq!(answer, Some(None), "only the owner's answer decides");
                    mark("cancel during the handover");
                } else if state == Some(State::Joined) {
                    assert_eq!(answer, Some(None), "only its admission decides");
                    mark("cancel during the admission");
                } else if state == Some(State::Waiting) {
                    // A close or a cancel can have ended it while it is still being prepared.
                    assert_eq!(answer, Some(Some(CancelAnswer::NotSent)));
                    if preparing {
                        mark("cancel between the load and the owner");
                    } else if loading && others {
                        mark("cancel of the first during its load");
                    }
                }
            }
            Step::Close => {
                let waited = self.waiting();
                {
                    let mut world = self.world.borrow_mut();
                    if !world.open {
                        return;
                    }
                    (world.open, world.loaded) = (false, false);
                    world.closes += 1;
                }
                self.line.end_for_close(&self.target);
                self.tasks.run_until_all_wait();
                // Being prepared, a prompt ends at the handover; with the owner, the owner ends it.
                // One that is not on record yet ends with its admission.
                let may_wait =
                    usize::from(preparing || asking) + self.world.borrow().admissions.len();
                assert!(self.waiting() <= may_wait, "a close ends all at once");
                if waited > 1 && loading {
                    mark("close with several waiting");
                }
            }
            Step::Reopen => {
                let was_open = std::mem::replace(&mut self.world.borrow_mut().open, true);
                if loading && !was_open {
                    mark("reopened while the old load runs");
                }
            }
            Step::LoadEnds { works } => {
                let load = self.world.borrow_mut().load.take();
                if let Some(load) = load {
                    load.send(works).unwrap();
                }
                self.tasks.run_until_all_wait();
            }
            // `GoesOn` is one of the others by now.
            Step::Prepared | Step::GoesOn { .. } => {
                let ready = self.world.borrow_mut().preparing.take();
                if let Some(ready) = ready {
                    ready.send(()).unwrap();
                }
                self.tasks.run_until_all_wait();
            }
            Step::OwnerAnswers { takes } => {
                let answer = {
                    let mut world = self.world.borrow_mut();
                    // An owner whose session is closed takes nothing.
                    let takes = takes && world.loaded;
                    world.asking_owner.take().map(|answer| (answer, takes))
                };
                if let Some((answer, takes)) = answer {
                    answer.send(takes).unwrap();
                }
                self.tasks.run_until_all_wait();
            }
        }
    }

    fn let_everything_end(&self) {
        while self.waiting() > 0 || self.world.borrow().load.is_some() {
            for step in [
                Step::AdmissionEnds { works: true },
                Step::LoadEnds { works: true },
                Step::Prepared,
                Step::OwnerAnswers { takes: true },
            ] {
                self.apply(step, None);
            }
        }
    }

    /// How the prompts have ended so far.
    fn mark_ends(&self, reach: &Mutex<ReachTracker>) {
        let mut reach = reach.lock().unwrap();
        let world = self.world.borrow();
        let mut behind_a_cancelled_one = false;
        for prompt in &world.prompts {
            match prompt.end {
                Some(End::Sent) => {
                    reach.mark("sent");
                    if prompt.closes_before > 0 {
                        reach.mark("sent after a reopen");
                    }
                    if behind_a_cancelled_one {
                        reach.mark("sent behind a cancelled one");
                    }
                }
                Some(End::NotAdmitted) => reach.mark("not admitted"),
                Some(End::WasClosed) => reach.mark("came while closed"),
                Some(End::LoadRefused) => reach.mark("load refused"),
                Some(End::OwnerRefused) => reach.mark("owner refused"),
                Some(End::Ended(_)) | None => {}
            }
            behind_a_cancelled_one = prompt.end == Some(End::Ended(PromptNotHandedOver::Cancelled));
        }
    }

    fn check(&self) {
        let world = self.world.borrow();
        assert!(!self.line.someone_waits(&self.target), "nobody is left");
        assert!(
            world.sent.is_sorted(),
            "sent in their order: {:?}",
            world.sent
        );
        assert!(
            world.loads <= 1 + world.closes + world.refused_loads,
            "{} loads for {} closes and {} refusals",
            world.loads,
            world.closes,
            world.refused_loads
        );
        for (number, prompt) in world.prompts.iter().enumerate() {
            let end = prompt.end.expect("every prompt ends");
            assert_eq!(end == End::Sent, world.sent.contains(&number));
            let closed_since = world.closes > prompt.closes_before;
            match end {
                End::Ended(PromptNotHandedOver::SessionClosed) => assert!(closed_since),
                End::LoadRefused => assert!(world.refused_loads > 0),
                End::Sent
                | End::NotAdmitted
                | End::WasClosed
                | End::OwnerRefused
                | End::Ended(PromptNotHandedOver::Cancelled) => {}
                End::Ended(PromptNotHandedOver::Refused) => {
                    panic!("a refusal has its own reason")
                }
            }
            let cancelled = prompt
                .cancels
                .iter()
                .map(|answer| answer.expect("every cancel is answered"))
                .filter(|answer| *answer == CancelAnswer::NotSent)
                .count();
            assert_eq!(
                cancelled,
                usize::from(end == End::Ended(PromptNotHandedOver::Cancelled)),
                "\"not sent\" is said exactly for a prompt that a cancel ended: {end:?}"
            );
        }
    }
}

/// Any order of prompts, admissions, cancels, closes, reopens, ends of loads and answers of the owner.
#[test]
fn every_prompt_ends_once_truly_and_in_order_whatever_comes_between() {
    let reach = Mutex::new(ReachTracker::new(&[
        "sent",
        "sent after a reopen",
        "sent behind a cancelled one",
        "not admitted",
        "came while closed",
        "cancel during the admission",
        "load refused",
        "owner refused",
        "cancel of the first during its load",
        "cancel between the load and the owner",
        "cancel during the handover",
        "close with several waiting",
        "reopened while the old load runs",
    ]));
    hegel::Hegel::new(|tc| {
        // Most of what is waited for goes well, or few histories would get past a load.
        let mostly = || gs::integers::<u8>().max_value(5).map(|drawn| drawn != 0);
        let step = hegel::one_of!(
            gs::just(Step::Prompt),
            gs::just(Step::Prompt),
            gs::just(Step::Prompt),
            gs::booleans().map(|works| Step::AdmissionEnds { works }),
            gs::integers::<usize>()
                .min_value(0)
                .max_value(3)
                .map(Step::Cancel),
            gs::just(Step::CancelFirstInLine),
            gs::just(Step::Close),
            gs::just(Step::Reopen),
            gs::booleans().map(|works| Step::LoadEnds { works }),
            gs::just(Step::Prepared),
            gs::booleans().map(|takes| Step::OwnerAnswers { takes }),
            mostly().map(|well| Step::GoesOn { well }),
            mostly().map(|well| Step::GoesOn { well }),
            mostly().map(|well| Step::GoesOn { well }),
            mostly().map(|well| Step::GoesOn { well }),
            mostly().map(|well| Step::GoesOn { well }),
            mostly().map(|well| Step::GoesOn { well }),
        );
        let steps = tc.draw(gs::vecs(step).max_size(40));
        let rig = Rig::new();
        for step in steps {
            rig.apply(step, Some(&reach));
            rig.mark_ends(&reach);
        }
        rig.let_everything_end();
        rig.check();
    })
    .settings(hegel::Settings::new().test_cases(3000).database(None))
    .run();
    reach.lock().unwrap().assert_all_reached();
}
