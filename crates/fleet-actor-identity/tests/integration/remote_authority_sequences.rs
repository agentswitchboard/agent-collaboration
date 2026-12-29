//! Generate a legal next operation from actor and grant availability. An
//! independent set of required transitions keeps rare refusals reachable
//! even on a minimal draw. Extra operations revisit already exercised states.
use super::{Action, CentralSessionId, Kind, SessionSecret, id};
use std::collections::BTreeMap;

use hegel::generators as gs;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Actor {
    Starter,
    Local,
    Remote,
    Helper,
    Grandchild,
    Outside,
}
use Actor::{Grandchild, Helper, Local, Remote, Starter};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Issue(Actor),
    Register(Actor),
    ForbiddenStart(Actor, Kind),
    CrossStart,
    CrossList,
    CrossStage,
    CrossPrompt,
    CrossReport,
    ForeignReport,
    CrossControl,
    Control(Actor, Action),
    ClosedReport,
    EndStarter,
}

// Draw a partial order, including repeated operations of variable length.
// Each pending start is separately schedulable. A report precedes reopen,
// and another caller can attempt either control before or after a real save.
pub(super) fn draw_history(case: &hegel::TestCase) -> Vec<Step> {
    use Step::{
        ClosedReport, Control, CrossControl, CrossList, CrossPrompt, CrossReport, CrossStage,
        CrossStart, EndStarter, ForbiddenStart, ForeignReport, Issue, Register,
    };
    let mut enabled = vec![
        Issue(Remote),
        Issue(Helper),
        CrossStart,
        CrossList,
        CrossStage,
        CrossPrompt,
        CrossReport,
        ForeignReport,
        CrossControl,
    ];
    let mut history = Vec::new();
    let mut extra = case.draw(gs::integers::<usize>().max_value(12));
    while !enabled.is_empty() {
        let index = case.draw(gs::integers::<usize>().max_value(enabled.len() - 1));
        let step = enabled.swap_remove(index);
        history.push(step);
        match step {
            Issue(actor) => enabled.push(Register(actor)),
            Register(Helper) => {
                enabled.extend([Issue(Grandchild), ForbiddenStart(Helper, Kind::Ordinary)])
            }
            Register(Grandchild) => enabled.extend([
                ForbiddenStart(Grandchild, Kind::Delegate),
                ForbiddenStart(Grandchild, Kind::Ordinary),
            ]),
            Register(Remote) => enabled.extend([
                Control(Starter, Action::Close),
                Control(Local, Action::Close),
                Control(Local, Action::Reopen),
            ]),
            Control(Starter, Action::Close) => enabled.push(ClosedReport),
            ClosedReport => enabled.push(Control(Starter, Action::Reopen)),
            _ => {}
        }
        if extra != 0 && case.draw(gs::booleans()) {
            let mut repeat = vec![
                CrossStart,
                CrossControl,
                CrossStage,
                CrossPrompt,
                CrossReport,
            ];
            if history.contains(&Register(Remote)) {
                repeat.extend([
                    Control(Local, Action::Close),
                    Control(Local, Action::Reopen),
                ]);
                if history.contains(&Control(Starter, Action::Reopen))
                    && !enabled
                        .iter()
                        .any(|next| matches!(next, Control(Starter, _) | ClosedReport))
                {
                    repeat.extend([
                        Control(Starter, Action::Close),
                        Control(Starter, Action::Reopen),
                    ]);
                }
            }
            enabled.push(case.draw(gs::sampled_from(repeat)));
            extra -= 1;
        }
    }
    history.push(EndStarter);
    history
}

pub(super) const LABELS: &[&str] = &[
    "ordinary local",
    "ordinary remote",
    "delegate",
    "grandchild",
    "too deep",
    "helper ordinary",
    "cross start",
    "cross list",
    "cross stage",
    "cross prompt",
    "cross report",
    "cross control",
    "grant mismatch",
    "starter close",
    "starter reopen",
    "other close",
    "other reopen",
    "independent ordinary",
    "closed report",
    "foreign report",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Active,
    Closed,
    Ended,
}
pub(super) struct ModelRow {
    pub(super) id: CentralSessionId,
    pub(super) secret: SessionSecret,
    pub(super) workspace: u16,
    pub(super) parent: Option<Actor>,
    pub(super) creator: Option<Actor>,
    pub(super) state: State,
}

pub(super) type Tree = BTreeMap<Actor, ModelRow>;

pub(super) fn depth(tree: &Tree, mut actor: Actor) -> usize {
    let mut depth = 0;
    while let Some(parent) = tree[&actor].parent {
        actor = parent;
        depth += 1;
    }
    depth
}

pub(super) type StoredRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);
pub(super) fn expected_rows(tree: &Tree) -> Vec<StoredRow> {
    let id_for = |actor| tree[&actor].id.as_str().to_owned();
    let mut expected: Vec<_> = tree
        .values()
        .map(|row| {
            let kind = if row.parent.is_some() {
                "delegate"
            } else {
                "ordinary"
            };
            let state = match row.state {
                State::Active => "active",
                State::Closed => "closed",
                State::Ended => "ended",
            };
            (
                row.id.as_str().to_owned(),
                id(row.workspace),
                kind.to_owned(),
                state.to_owned(),
                row.creator.map(id_for),
                row.parent.map(id_for),
            )
        })
        .collect();
    expected.sort_unstable();
    expected
}
