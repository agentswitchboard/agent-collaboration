//! Watches which ports the programs below this process connect to. The production Router's are
//! forbidden: a run that reaches them ends at once.
use std::{collections::BTreeSet, process::Stdio, time::Duration};

use router_clock::{RuntimeClock as _, SystemRuntimeClock};
use tokio::{process::Command, sync::watch};

const PRODUCTION_PORTS: [u16; 3] = [19741, 19742, 19743];
const BETWEEN_LOOKS: Duration = Duration::from_millis(250);

pub(crate) struct ConnectionGuard {
    seen: watch::Receiver<BTreeSet<u16>>,
    _watching: tokio_util::task::AbortOnDropHandle<()>,
}

impl ConnectionGuard {
    pub(crate) fn start() -> Self {
        let (found, seen) = watch::channel(BTreeSet::new());
        let watching = tokio::spawn(async move {
            let clock = SystemRuntimeClock::new();
            loop {
                let ports = connected_ports().await;
                found.send_modify(|all: &mut BTreeSet<u16>| all.extend(ports));
                clock.sleep_for(BETWEEN_LOOKS).await;
            }
        });
        Self {
            seen,
            _watching: tokio_util::task::AbortOnDropHandle::new(watching),
        }
    }

    /// Answers `work`, unless a program connects to the production Router first.
    pub(crate) async fn during<T>(&self, work: impl Future<Output = T>) -> T {
        let mut seen = self.seen.clone();
        tokio::select! {
            done = work => done,
            _ = seen.wait_for(|ports| PRODUCTION_PORTS.iter().any(|port| ports.contains(port))) => {
                panic!("a program below this test is connected to the production Router")
            }
        }
    }

    /// Until a program below this process was seen connected to `port`. It looks only now and then,
    /// so a connection is seen some time after it was made. False when nobody looks any more.
    pub(super) async fn sees(&self, port: u16) -> bool {
        let mut seen = self.seen.clone();
        seen.wait_for(|ports| ports.contains(&port)).await.is_ok()
    }

    /// Every loopback port that a program below this process, or this process, was connected to.
    pub(crate) fn seen(&self) -> BTreeSet<u16> {
        self.seen.borrow().clone()
    }
}

async fn said(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program)
        .args(arguments)
        .stderr(Stdio::null())
        .output()
        .await
        .expect("the system tool runs");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// This process and everything below it, by number only: a command line can hold a token.
async fn processes() -> String {
    let table = said("/bin/ps", &["-axo", "pid=,ppid="]).await;
    let pairs: Vec<(u32, u32)> = table
        .lines()
        .filter_map(|line| {
            let mut numbers = line.split_whitespace().map(str::parse);
            Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
        })
        .collect();
    let mut below = BTreeSet::from([std::process::id()]);
    let mut has_grown = true;
    while has_grown {
        has_grown = false;
        for (process, parent) in &pairs {
            has_grown |= below.contains(parent) && below.insert(*process);
        }
    }
    let numbers: Vec<_> = below.iter().map(u32::to_string).collect();
    numbers.join(",")
}

async fn connected_ports() -> Vec<u16> {
    let processes = processes().await;
    let files = said(
        "/usr/sbin/lsof",
        &["-nP", "-a", "-p", &processes, "-iTCP", "-Fn"],
    )
    .await;
    files
        .lines()
        .filter_map(|line| {
            line.split_once("->")?
                .1
                .strip_prefix("127.0.0.1:")?
                .parse()
                .ok()
        })
        .collect()
}
