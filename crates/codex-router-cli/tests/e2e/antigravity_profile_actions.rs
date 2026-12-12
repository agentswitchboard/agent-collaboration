//! The expected routing comes from the fixture quotas and the creation history.
//! Check both the independent SQLite pin and the ACP traffic after every step.
use super::{Fixture, Host, ReachTracker, SessionRef, fs, gs, orphan_trial};
use uuid::Uuid;

const SEED: u64 = 0xa674;
const LABELS: [&str; 3] = ["first", "second", "third"];

#[derive(Clone, Copy, Debug)]
enum Action {
    AddThird,
    Create,
    Prompt(u8),
    SignIn(SignIn),
    Restart,
}

#[derive(Clone, Copy, Debug)]
enum SignIn {
    Mismatch,
    Orphan,
    Login,
}

struct Model {
    ids: Vec<Uuid>,
    sessions: Vec<(SessionRef, usize)>,
    selected: usize,
    creates: [usize; 3],
    prompts: [usize; 3],
}

impl Model {
    fn new(fixture: &Fixture) -> Self {
        let ids = LABELS
            .iter()
            .take(2)
            .map(|name| fixture.account_id(name))
            .collect();
        Self {
            ids,
            sessions: vec![],
            selected: 0,
            creates: [0; 3],
            prompts: [0; 3],
        }
    }

    async fn create(&mut self, host: &Host) {
        let account = self.selected;
        let session = host.create().await;
        self.creates[account] += 1;
        let expected = format!(
            "019f0000-0000-7000-8000-{}{:011}",
            account + 1,
            self.creates[account]
        );
        assert_eq!(String::from(session.session_id.clone()), expected);
        self.sessions.push((session, account));
    }

    async fn prompt(&mut self, host: &Host, index: usize) {
        let (session, account) = &self.sessions[index];
        host.prompt(session, true).await;
        self.prompts[*account] += 1;
    }

    async fn check(&self, fixture: &Fixture) {
        for (session, account) in &self.sessions {
            fixture.assert_pin(session, self.ids[*account]).await;
        }
        for (i, label) in LABELS.iter().enumerate().take(self.ids.len()) {
            let calls = fs::read_to_string(fixture.profile(label).join("calls")).unwrap();
            let count = |method: &str| calls.lines().filter(|line| *line == method).count();
            assert_eq!(count("session/new"), self.creates[i], "{label}");
            assert_eq!(count("session/prompt"), self.prompts[i], "{label}");
        }
    }
}

async fn run_actions(actions: Vec<Action>, reach: &mut ReachTracker) {
    let fixture = Fixture::new();
    fixture.add("first", "private-principal-a", "1", "0.9", true);
    fixture.add("second", "private-principal-b", "2", "0.8", true);
    fixture.add("duplicate", "private-principal-a", "4", "1", false);
    let mut model = Model::new(&fixture);
    let mut host = fixture.start().await;
    model.create(&host).await;
    model.check(&fixture).await;
    let mut pending_third = None;
    let home = fixture.profile("first");
    for action in actions {
        let label = match action {
            Action::AddThird => {
                fixture.add("third", "private-principal-c", "3", "0.1", true);
                pending_third = Some(fixture.account_id("third"));
                "third"
            }
            Action::Create => {
                model.create(&host).await;
                "create"
            }
            Action::Prompt(raw) => {
                model
                    .prompt(&host, usize::from(raw) % model.sessions.len())
                    .await;
                "prompt"
            }
            Action::SignIn(sign_in) => {
                let starts = || {
                    fs::read_to_string(home.join("starts"))
                        .unwrap()
                        .lines()
                        .count()
                };
                let previous = starts();
                let before = fs::read(home.join("calls")).unwrap();
                let target = &model.sessions[0].0;
                let label = match sign_in {
                    SignIn::Orphan => {
                        orphan_trial(&fixture, &host, target).await;
                        "orphan"
                    }
                    SignIn::Mismatch => {
                        fixture.login("private-principal-b", false);
                        host.prompt(target, false).await;
                        model.check(&fixture).await;
                        fixture.login("private-principal-a", true);
                        "mismatch"
                    }
                    SignIn::Login => {
                        fixture.login("private-principal-a", true);
                        "login"
                    }
                };
                assert_eq!(
                    before,
                    fs::read(home.join("calls")).unwrap(),
                    "no dispatch before successful revalidation"
                );
                model.prompt(&host, 0).await;
                assert_eq!(
                    starts(),
                    previous + 1,
                    "a new child must serve the new revision"
                );
                label
            }
            Action::Restart => {
                host.stop().await;
                fs::write(home.join("quota"), "0").unwrap();
                model.selected = 1;
                host = fixture.start().await;
                if let Some(id) = pending_third.take() {
                    model.ids.push(id);
                }
                model.check(&fixture).await;
                for (target, _) in &model.sessions {
                    host.load(target).await;
                }
                model.create(&host).await;
                model.prompt(&host, 0).await;
                model.prompt(&host, model.sessions.len() - 1).await;
                "restart"
            }
        };
        model.check(&fixture).await;
        reach.mark(label);
    }
    host.stop().await;
}

#[test]
fn generated_profile_histories() {
    eprintln!("CLI profile seed={SEED:#x}");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut reach = ReachTracker::new(&[
        "create", "prompt", "login", "orphan", "mismatch", "third", "restart",
    ]);
    let mut histories = 0;
    hegel::Hegel::new(|case| {
        let third = case.draw(gs::booleans());
        let steps = case.draw(gs::integers::<u8>().min_value(3).max_value(6));
        let mut actions: Vec<_> = (0..steps)
            .map(|_| match case.draw(gs::integers::<u8>().max_value(4)) {
                0 => Action::Create,
                1 => Action::Prompt(case.draw(gs::integers::<u8>())),
                2 => Action::SignIn(SignIn::Mismatch),
                3 => Action::SignIn(SignIn::Orphan),
                _ => Action::SignIn(SignIn::Login),
            })
            .collect();
        let restart = case.draw(gs::integers::<u8>().max_value(steps));
        actions.insert(usize::from(restart), Action::Restart);
        if third {
            let add = case.draw(gs::integers::<u8>().max_value(restart));
            actions.insert(usize::from(add), Action::AddThird);
        }
        rt.block_on(run_actions(actions, &mut reach));
        histories += 1;
    })
    .settings(
        hegel::Settings::new()
            .test_cases(18)
            .seed(Some(SEED))
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    assert!(histories >= 15);
    eprintln!("{histories} histories {reach:?}");
    reach.assert_all_reached();
}
