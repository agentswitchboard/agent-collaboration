//! Real connections of real programs. `nc -d` holds its connection until the other end closes
//! it, so every program that a test starts ends with the test's own end.

use super::{ancestry, program_holding};
use crate::loopback_caller::{CallerUnknown, LoopbackConnection, ProgramRun, StartTime};
use std::io::{Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

const LOOPBACKS: [&str; 2] = ["127.0.0.1", "::1"];

fn this_process() -> i32 {
    std::process::id().cast_signed()
}

fn accepted(listener: &TcpListener) -> (TcpStream, LoopbackConnection) {
    let (stream, caller) = listener.accept().expect("a caller");
    let connection = LoopbackConnection {
        caller,
        listener: stream.local_addr().expect("the listener's address"),
    };
    (stream, connection)
}

/// The command by which a program connects to `listener` and stays.
fn connect(listener: &TcpListener) -> String {
    let address = listener.local_addr().expect("address");
    format!("/usr/bin/nc -d {} {}", address.ip(), address.port())
}

fn shell(command: &str) -> Child {
    Command::new("/bin/bash")
        .args(["-c", command])
        .stdin(Stdio::null())
        .spawn()
        .expect("a shell")
}

fn names(run: ProgramRun) -> Vec<String> {
    let ancestry = ancestry(run).expect("ancestry");
    let programs = ancestry.programs.into_iter();
    programs.map(|program| program.name).collect()
}

#[test]
fn a_child_and_a_grandchild_are_found_with_what_they_stand_below() {
    for loopback in LOOPBACKS {
        let listener = TcpListener::bind((loopback, 0)).expect("listener");
        let command = connect(&listener);
        // The shell of the first line becomes the program; that of the second one waits for it.
        for (line, between) in [
            (format!("exec {command}"), None),
            (format!("{command}; exit 0"), Some("bash")),
        ] {
            let mut child = shell(&line);
            let (stream, connection) = accepted(&listener);

            let run = program_holding(&connection).expect("the one holder");
            let above = ancestry(run).expect("ancestry");

            let expected: Vec<_> = ["nc"].into_iter().chain(between).collect();
            assert_eq!(names(run)[..expected.len()], expected, "{loopback} {line}");
            assert_eq!(above.programs[expected.len()].process, this_process());
            let started = child.id().cast_signed();
            assert_eq!(above.programs[expected.len() - 1].process, started);
            let file = above.programs[0].file.as_deref();
            assert_eq!(file, Some("/usr/bin/nc".as_ref()));
            assert!(above.programs[0].is_of_this_user, "{above:?}");
            assert!(above.reaches_the_top, "{above:?}");
            drop(stream);
            child.wait().expect("the program ends");
        }
    }
}

#[test]
fn a_program_whose_parent_has_ended_stands_below_nobody() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let mut parent = shell(&format!("{} &", connect(&listener)));
    parent.wait().expect("the parent ends");
    let (stream, connection) = accepted(&listener);

    let run = program_holding(&connection).expect("the one holder");

    let above = ancestry(run).expect("ancestry");
    assert_eq!(names(run), ["nc"]);
    assert!(above.reaches_the_top);
    drop(stream);
}

#[test]
fn only_this_connection_counts() {
    // Arrange: two programs at one listener, and a third with a connection to another one.
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let elsewhere = TcpListener::bind("127.0.0.1:0").expect("listener");
    let mut first = shell(&format!("exec {}", connect(&listener)));
    let (first_stream, first_connection) = accepted(&listener);
    let mut second = shell(&format!("exec {}", connect(&listener)));
    let (second_stream, second_connection) = accepted(&listener);
    let mut third = shell(&format!("exec {}", connect(&elsewhere)));
    let (third_stream, third_connection) = accepted(&elsewhere);

    // Act and assert
    for (connection, program) in [
        (first_connection, &first),
        (second_connection, &second),
        (third_connection, &third),
    ] {
        let run = program_holding(&connection).expect("the one holder");
        assert_eq!(run.process, program.id().cast_signed());
    }
    let mixed = LoopbackConnection {
        caller: first_connection.caller,
        listener: third_connection.listener,
    };
    assert_eq!(program_holding(&mixed), Err(CallerUnknown::NotHeld));

    drop((first_stream, second_stream, third_stream));
    for program in [&mut first, &mut second, &mut third] {
        program.wait().expect("the program ends");
    }
}

#[test]
fn a_connection_that_ends_has_no_holder() {
    for loopback in LOOPBACKS {
        let listener = TcpListener::bind((loopback, 0)).expect("listener");
        let caller = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
        let (_stream, connection) = accepted(&listener);
        let run = program_holding(&connection).expect("the one holder");
        assert_eq!(run.process, this_process());

        // Still open, but no longer established.
        caller.shutdown(Shutdown::Write).expect("half closed");
        assert_eq!(program_holding(&connection), Err(CallerUnknown::NotHeld));
        drop(caller);
        assert_eq!(program_holding(&connection), Err(CallerUnknown::NotHeld));
    }
}

#[test]
fn a_program_that_ends_after_it_was_found_has_no_ancestry() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let mut child = shell(&format!("exec {}", connect(&listener)));
    let (_stream, connection) = accepted(&listener);
    let run = program_holding(&connection).expect("the one holder");

    child.kill().expect("kill");
    child.wait().expect("ended");

    assert_eq!(ancestry(run), Err(CallerUnknown::Ended));
}

#[test]
fn another_run_with_the_same_process_number_is_not_the_program() {
    let earlier = ProgramRun {
        process: this_process(),
        started: StartTime {
            seconds: 1,
            microseconds: 0,
        },
    };

    assert_eq!(ancestry(earlier), Err(CallerUnknown::Ended));
    let start = Some(earlier.started);
    assert_eq!(super::file_of_run(earlier.process, start), None);
}

#[test]
fn a_connection_that_two_programs_hold_names_neither() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let caller = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
    let (stream, connection) = accepted(&listener);
    let shared = OwnedFd::from(caller.try_clone().expect("second handle"));
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::from(shared))
        .stdout(Stdio::null())
        .spawn()
        .expect("cat");

    assert_eq!(
        program_holding(&connection),
        Err(CallerUnknown::SeveralHolders)
    );

    drop((stream, caller));
    child.wait().expect("cat ends");
}

#[test]
fn a_program_of_another_user_is_named_as_theirs_without_its_start() {
    let first = super::process_of(super::FIRST_PROCESS).expect("the first process");

    assert_eq!(first.name, "launchd");
    assert_eq!(first.user, 0);
    assert_eq!(first.started, None);
    assert_eq!(super::file_of_run(super::FIRST_PROCESS, None), None);
}

#[test]
fn the_copy_of_a_program_that_starts_another_one_is_not_a_second_holder() {
    // Arrange: a child that stops after the copying and before it becomes `true`.
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let caller = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
    let (stream, connection) = accepted(&listener);
    let (mut copied, tell) = std::io::pipe().expect("pipe");
    let (wait, mut go_on) = std::io::pipe().expect("pipe");
    let mut command = Command::new("/usr/bin/true");
    #[expect(
        unsafe_code,
        reason = "the hook calls only write and read, both allowed there"
    )]
    unsafe {
        command.pre_exec(move || {
            (&tell).write_all(b"!")?;
            (&wait).read_exact(&mut [0])
        });
    }

    // Act: `spawn` returns only when the child has become `true`.
    let (while_copied, copies_hold, mut child) = std::thread::scope(|threads| {
        let starting = threads.spawn(|| command.spawn());
        copied.read_exact(&mut [0]).expect("the copy exists");
        let holders = super::processes_of_this_user().into_iter();
        let holders = holders.filter(|process| super::holds_caller_end(*process, &connection));
        let copies_hold = holders.count() == 2;
        let while_copied = program_holding(&connection);
        go_on.write_all(b"!").expect("the copy goes on");
        let child = starting.join().expect("no panic").expect("started");
        (while_copied, copies_hold, child)
    });

    // Assert
    assert!(copies_hold, "the copy did not hold the connection");
    assert_eq!(while_copied.map(|run| run.process), Ok(this_process()));
    child.wait().expect("the child ends");
    drop((stream, caller));
}
