//! The processes and sockets of this user, read with `libproc.h`. No command is run and no
//! command line is read.

use crate::loopback_caller::{
    AncestorProgram, Ancestry, CallerUnknown, LoopbackConnection, ProgramRun, StartTime,
};
use libc::{c_int, c_short, c_void, proc_bsdinfo, proc_fdinfo};
use std::ffi::{OsStr, c_char};
use std::mem::{MaybeUninit, offset_of, size_of};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// `PROC_UID_ONLY`, `PROX_FDTYPE_SOCKET`, `PROC_PIDFDSOCKETINFO`, `PROC_PIDT_SHORTBSDINFO`,
/// `SOCKINFO_TCP`, `TSI_S_ESTABLISHED` and `INI_IPV4` of `sys/proc_info.h`, which `libc` leaves
/// out.
const PROCESSES_OF_USER: u32 = 4;
const SOCKET_DESCRIPTOR: u32 = 2;
const SOCKET_OF_DESCRIPTOR: c_int = 3;
const SHORT_PROCESS_RECORD: c_int = 13;
const TCP_SOCKET: c_int = 2;
const ESTABLISHED: c_int = 4;
const USES_IPV4: u8 = 1;

const FIRST_PROCESS: i32 = 1;
/// More programs than ever stand above one another; a bound for the walk.
const MOST_ANCESTORS: usize = 64;

/// `struct socket_fdinfo` with the TCP member of its union, and only the named fields.
#[repr(C)]
#[derive(Clone, Copy)]
struct SocketRecord {
    file_and_status: [u8; 160],
    handles: [u64; 2],
    type_protocol_family: [c_int; 3],
    options: [c_short; 8],
    out_of_band_mark: u32,
    buffers: [[u8; 24]; 2],
    kind: c_int,
    reserved: u32,
    /// Both ports are in network byte order.
    foreign_port: c_int,
    local_port: c_int,
    generation: u64,
    flags_and_flow: [u32; 2],
    ip_version: u8,
    time_to_live: u8,
    reserved_address: u32,
    foreign_address: [u8; 16],
    local_address: [u8; 16],
    ip_details: [u32; 4],
    state: c_int,
    rest: [u8; 444],
}
const _: () = assert!(size_of::<SocketRecord>() == 792);
const _: () = assert!(offset_of!(SocketRecord, kind) == 256);
const _: () = assert!(offset_of!(SocketRecord, foreign_port) == 264);
const _: () = assert!(offset_of!(SocketRecord, foreign_address) == 296);
const _: () = assert!(offset_of!(SocketRecord, state) == 344);

/// `struct proc_bsdshortinfo`: what macOS says about a process of another user too.
#[repr(C)]
#[derive(Clone, Copy)]
struct ShortProcessRecord {
    process: u32,
    parent: u32,
    group: u32,
    status: u32,
    name: [c_char; 16],
    flags: u32,
    user: u32,
    rest: [u32; 6],
}
const _: () = assert!(size_of::<ShortProcessRecord>() == 64);
const _: () = assert!(offset_of!(ShortProcessRecord, user) == 36);

struct Process {
    parent: i32,
    name: String,
    user: u32,
    /// Unknown for a process of another user.
    started: Option<StartTime>,
}

pub(crate) fn program_holding(
    connection: &LoopbackConnection,
) -> Result<ProgramRun, CallerUnknown> {
    let mut holders = Vec::new();
    for number in processes_of_this_user() {
        let Some(process) = process_of(number) else {
            continue;
        };
        let Some(started) = process.started else {
            continue;
        };
        let run = ProgramRun {
            process: number,
            started,
        };
        // The same run before and after: the descriptors were those of this program.
        if holds_caller_end(number, connection) && run_of(number) == Some(run) {
            holders.push((run, process));
        }
    }
    if holders.is_empty() {
        return Err(CallerUnknown::NotHeld);
    }
    let caller = holders.iter().find(|(run, program)| {
        holders
            .iter()
            .all(|(other_run, other)| other_run == run || is_copy_of(other, run, program))
    });
    caller
        .map(|(run, _)| *run)
        .ok_or(CallerUnknown::SeveralHolders)
}

/// A program that starts another one copies itself first. Until the copy has become the other
/// program it has the name and all connections of the first. Antigravity was seen in this state while
/// it connected to its tool servers at the start of a session.
fn is_copy_of(copy: &Process, run: &ProgramRun, program: &Process) -> bool {
    copy.parent == run.process && copy.name == program.name
}

pub(crate) fn ancestry(run: ProgramRun) -> Result<Ancestry, CallerUnknown> {
    let first = process_of(run.process).filter(|process| process.started == Some(run.started));
    let mut current = first.ok_or(CallerUnknown::Ended)?;
    let mut number = run.process;
    let mut programs = Vec::new();
    loop {
        let (parent, started) = (current.parent, current.started);
        programs.push(AncestorProgram {
            process: number,
            name: current.name,
            file: file_of_run(number, started),
            is_of_this_user: current.user == this_user(),
        });
        let reaches_the_top = parent <= FIRST_PROCESS;
        let above = (!reaches_the_top && programs.len() < MOST_ANCESTORS)
            .then(|| process_of(parent))
            .flatten()
            // A later start is another program, which got the number of the ended parent.
            .filter(|above| !matches!((above.started, started), (Some(a), Some(b)) if a > b));
        let Some(above) = above else {
            return Ok(Ancestry {
                programs,
                reaches_the_top,
            });
        };
        (current, number) = (above, parent);
    }
}

pub(crate) fn run_of(process: i32) -> Option<ProgramRun> {
    let started = process_of(process)?.started?;
    Some(ProgramRun { process, started })
}

fn process_of(process: i32) -> Option<Process> {
    if let Some(record) = full_record(process) {
        return Some(Process {
            parent: i32::try_from(record.pbi_ppid).ok()?,
            name: text(&record.pbi_comm),
            user: record.pbi_uid,
            started: Some(StartTime {
                seconds: record.pbi_start_tvsec,
                microseconds: record.pbi_start_tvusec,
            }),
        });
    }
    let record = short_record(process)?;
    Some(Process {
        parent: i32::try_from(record.parent).ok()?,
        name: text(&record.name),
        user: record.user,
        started: None,
    })
}

fn text(name: &[c_char]) -> String {
    let bytes: Vec<u8> = name
        .iter()
        .map(|byte| byte.cast_unsigned())
        .take_while(|byte| *byte != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn holds_caller_end(process: i32, connection: &LoopbackConnection) -> bool {
    descriptors_of(process)
        .iter()
        .filter(|descriptor| descriptor.proc_fdtype == SOCKET_DESCRIPTOR)
        .filter_map(|descriptor| socket_record(process, descriptor.proc_fd))
        .any(|socket| is_caller_end(&socket, connection))
}

fn is_caller_end(socket: &SocketRecord, connection: &LoopbackConnection) -> bool {
    socket.kind == TCP_SOCKET
        && socket.state == ESTABLISHED
        && is_address(
            socket,
            socket.local_port,
            socket.local_address,
            connection.caller,
        )
        && is_address(
            socket,
            socket.foreign_port,
            socket.foreign_address,
            connection.listener,
        )
}

fn is_address(socket: &SocketRecord, port: c_int, address: [u8; 16], expected: SocketAddr) -> bool {
    let ip = if socket.ip_version & USES_IPV4 != 0 {
        let [.., a, b, c, d] = address;
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    } else {
        IpAddr::V6(Ipv6Addr::from(address)).to_canonical()
    };
    u16::try_from(port).is_ok_and(|port| u16::from_be(port) == expected.port())
        && ip == expected.ip().to_canonical()
}

fn processes_of_this_user() -> Vec<i32> {
    let user = this_user();
    filled_list(|buffer, bytes| {
        #[expect(unsafe_code, reason = "macOS writes at most `bytes` into `buffer`")]
        unsafe {
            libc::proc_listpids(PROCESSES_OF_USER, user, buffer, bytes)
        }
    })
}

fn descriptors_of(process: i32) -> Vec<proc_fdinfo> {
    filled_list(|buffer, bytes| {
        #[expect(unsafe_code, reason = "macOS writes at most `bytes` into `buffer`")]
        unsafe {
            libc::proc_pidinfo(process, libc::PROC_PIDLISTFDS, 0, buffer, bytes)
        }
    })
}

/// A list of unknown length: asked again with more room until it does not fill the buffer.
fn filled_list<TItem: Copy>(ask: impl Fn(*mut c_void, c_int) -> c_int) -> Vec<TItem> {
    let mut list: Vec<TItem> = Vec::with_capacity(1024);
    loop {
        let Ok(bytes) = c_int::try_from(list.capacity() * size_of::<TItem>()) else {
            return Vec::new();
        };
        let Ok(written) = usize::try_from(ask(list.as_mut_ptr().cast(), bytes)) else {
            return Vec::new();
        };
        let length = written / size_of::<TItem>();
        if length < list.capacity() {
            #[expect(unsafe_code, reason = "macOS has written `length` whole items")]
            unsafe {
                list.set_len(length);
            }
            return list;
        }
        list.reserve(list.capacity() * 2);
    }
}

fn full_record(process: i32) -> Option<proc_bsdinfo> {
    record(|buffer, bytes| {
        #[expect(unsafe_code, reason = "macOS writes at most `bytes` into `buffer`")]
        unsafe {
            libc::proc_pidinfo(process, libc::PROC_PIDTBSDINFO, 0, buffer, bytes)
        }
    })
}

fn short_record(process: i32) -> Option<ShortProcessRecord> {
    record(|buffer, bytes| {
        #[expect(unsafe_code, reason = "macOS writes at most `bytes` into `buffer`")]
        unsafe {
            libc::proc_pidinfo(process, SHORT_PROCESS_RECORD, 0, buffer, bytes)
        }
    })
}

fn socket_record(process: i32, descriptor: c_int) -> Option<SocketRecord> {
    record(|buffer, bytes| {
        #[expect(unsafe_code, reason = "macOS writes at most `bytes` into `buffer`")]
        unsafe {
            libc::proc_pidfdinfo(process, descriptor, SOCKET_OF_DESCRIPTOR, buffer, bytes)
        }
    })
}

/// One record of fixed size, if macOS has filled all of it. Used for the three records above,
/// which are integers and arrays of integers.
fn record<TRecord: Copy>(ask: impl Fn(*mut c_void, c_int) -> c_int) -> Option<TRecord> {
    let mut record = MaybeUninit::<TRecord>::zeroed();
    let bytes = c_int::try_from(size_of::<TRecord>()).ok()?;
    (ask(record.as_mut_ptr().cast(), bytes) == bytes).then(|| {
        #[expect(
            unsafe_code,
            reason = "all bytes are written, and any integers are valid"
        )]
        unsafe {
            record.assume_init()
        }
    })
}

fn this_user() -> u32 {
    #[expect(unsafe_code, reason = "getuid has no arguments and cannot fail")]
    unsafe {
        libc::getuid()
    }
}

/// The file of the run that started at `started`. None if another program has got the number since,
/// or if that cannot be told.
fn file_of_run(process: i32, started: Option<StartTime>) -> Option<PathBuf> {
    let file = file_of(process)?;
    let still = process_of(process)?.started;
    (started.is_some() && still == started).then_some(file)
}

/// The file that `process` runs, unless it is gone or cannot be named.
fn file_of(process: i32) -> Option<PathBuf> {
    let mut path = vec![0_u8; 4096];
    let bytes = u32::try_from(path.len()).ok()?;
    #[expect(unsafe_code, reason = "macOS writes at most `bytes` into `path`")]
    let length = unsafe { libc::proc_pidpath(process, path.as_mut_ptr().cast(), bytes) };
    let length = usize::try_from(length).ok().filter(|length| *length > 0)?;
    path.truncate(length);
    Some(PathBuf::from(OsStr::from_bytes(&path)))
}

#[cfg(test)]
#[path = "macos_processes_test.rs"]
mod tests;
