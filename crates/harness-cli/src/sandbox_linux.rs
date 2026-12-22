//! The Linux sandbox for a worker.
//!
//! Landlock limits the files the worker may read, write and run, and keeps
//! it from signalling or tracing processes outside the sandbox. A seccomp
//! filter takes away sockets, so it has no network, and stops it changing a
//! file's mode, owner or extended attributes, which Landlock does not cover.
//! It also refuses the calls that only matter to a worker run as root, such
//! as loading a kernel module, mounting, rebooting or setting the clock, and
//! making namespaces, and those that would slow, pin or limit a process that
//! is not the worker's own, or run code that is not a named program.
//!
//! Both are applied to one thread made for the purpose, which then starts
//! the worker: a child inherits the restrictions of the thread that starts
//! it, and the rest of `lsh` is not restricted. No `unsafe` code is needed.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use landlock::{
    Access, AccessFs, BitFlags, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr,
    RulesetCreatedAttr, RulesetStatus, Scope, ABI,
};
use seccompiler::sock_filter;

/// What a path is opened for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    /// Read everything under it.
    Read,
    /// List the folder and those under it; read no file in it.
    List,
    /// Read and run the program.
    Run,
    /// Read, write, make and remove everything under it, but run nothing.
    /// The folder itself cannot be removed or renamed: that needs access to
    /// the folder above it.
    Work,
    /// `/dev/null`: read and write.
    Null,
}

/// The oldest Landlock ABI the sandbox needs: version 3 (Linux 6.2) is the
/// first that stops a worker truncating a file it cannot write.
const NEEDED: ABI = ABI::V3;

/// The newest Landlock ABI the sandbox uses where the system has it: device
/// ioctls (version 5) and signal scoping (version 6).
const WANTED: ABI = ABI::V6;

fn access(grant: Grant) -> BitFlags<AccessFs> {
    match grant {
        Grant::Read => AccessFs::ReadFile | AccessFs::ReadDir,
        Grant::List => AccessFs::ReadDir.into(),
        Grant::Run => AccessFs::Execute | AccessFs::ReadFile,
        Grant::Work => {
            // Not `MakeChar` or `MakeBlock`: a device made in the work area
            // could open a disk. Not `Execute`: nothing written there runs.
            AccessFs::ReadFile
                | AccessFs::ReadDir
                | AccessFs::WriteFile
                | AccessFs::RemoveDir
                | AccessFs::RemoveFile
                | AccessFs::MakeDir
                | AccessFs::MakeReg
                | AccessFs::MakeFifo
                | AccessFs::MakeSym
                | AccessFs::Refer
                | AccessFs::Truncate
        }
        Grant::Null => {
            AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::Truncate | AccessFs::IoctlDev
        }
    }
}

/// The ruleset every worker gets, before its paths are added.
fn ruleset() -> Result<Ruleset, String> {
    Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(NEEDED))
        .and_then(|ruleset| {
            ruleset
                .set_compatibility(CompatLevel::BestEffort)
                .handle_access(AccessFs::from_all(WANTED))
        })
        .and_then(|ruleset| ruleset.scope(Scope::Signal | Scope::AbstractUnixSocket))
        .map_err(|error| {
            format!("this system's kernel has no Landlock of version 3 or later (Linux 6.2) enabled: {error}")
        })
}

/// Whether the sandbox can be applied here: it is applied, with no paths, to
/// a thread made for the purpose, which then ends. The rest of `lsh` is not
/// restricted.
pub fn check() -> Result<(), String> {
    confined(&[], || Ok(()))
}

/// Starts `command` in the sandbox: it may use each path as granted, and
/// nothing else on the file system.
pub fn spawn(command: Command, grants: &[(PathBuf, Grant)]) -> Result<Child, String> {
    confined(grants, move || {
        let mut command = command;
        command.spawn().map_err(|error| error.to_string())
    })
}

/// Runs `then` on a new thread restricted to the grants and filtered, and
/// returns what it returns. The restrictions end with the thread, except in
/// what it starts.
fn confined<T: Send>(
    grants: &[(PathBuf, Grant)],
    then: impl FnOnce() -> Result<T, String> + Send,
) -> Result<T, String> {
    let filter = filter()?;
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                restrict(grants)?;
                seccompiler::apply_filter(&filter)
                    .map_err(|error| format!("its seccomp filter cannot be applied: {error}"))?;
                then()
            })
            .join()
            .unwrap_or_else(|_| Err("the thread that applies it stopped".to_owned()))
    })
}

/// Restricts the calling thread, and what it starts, to the grants.
fn restrict(grants: &[(PathBuf, Grant)]) -> Result<(), String> {
    let mut ruleset = ruleset()?
        .create()
        .map_err(|error| format!("a Landlock ruleset cannot be made: {error}"))?;
    for (path, grant) in grants {
        // A path the system does not have is left out.
        let Ok(fd) = PathFd::new(path) else {
            continue;
        };
        let mut allowed = access(*grant);
        if !fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
            allowed &= AccessFs::from_file(WANTED);
        }
        if allowed.is_empty() {
            continue;
        }
        ruleset = ruleset
            .add_rule(PathBeneath::new(fd, allowed))
            .map_err(|error| format!("{} cannot be granted: {error}", path.display()))?;
    }
    let status = ruleset
        .restrict_self()
        .map_err(|error| format!("Landlock cannot be applied: {error}"))?;
    if status.ruleset == RulesetStatus::NotEnforced || !status.no_new_privs {
        return Err("Landlock was not enforced".to_owned());
    }
    Ok(())
}

// Classic BPF, as `linux/filter.h` defines it: a word loaded from the call's
// data, jumps on a comparison with a constant, and a return.
const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JEQ_K: u16 = 0x15;
const BPF_JGE_K: u16 = 0x35;
const BPF_JSET_K: u16 = 0x45;
const BPF_RET_K: u16 = 0x06;
/// Offsets in `struct seccomp_data`: the call's number, the architecture,
/// and the low word of the first argument (on a little-endian system).
const SECCOMP_NR: u32 = 0;
const SECCOMP_ARCH: u32 = 4;
const SECCOMP_ARG0_LOW: u32 = 16;

/// The `clone` flags that make a new namespace. Not `CLONE_NEWTIME`, which
/// `clone` reads as part of the exit signal.
const CLONE_NAMESPACES: u32 = 0x0002_0000 // CLONE_NEWNS
    | 0x0200_0000 // CLONE_NEWCGROUP
    | 0x0400_0000 // CLONE_NEWUTS
    | 0x0800_0000 // CLONE_NEWIPC
    | 0x1000_0000 // CLONE_NEWUSER
    | 0x2000_0000 // CLONE_NEWPID
    | 0x4000_0000; // CLONE_NEWNET

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: Option<u32> = Some(0xC000_003E);
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: Option<u32> = Some(0xC000_00B7);
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const AUDIT_ARCH: Option<u32> = None;

/// What the filter does with a call.
#[derive(Clone, Copy)]
enum Answer {
    /// Fails with this error number.
    Fails(i32),
    /// Does nothing and reports success.
    DoesNothing,
    /// Fails with this error number unless its first argument is 0, which
    /// names the process that makes the call.
    OwnOnly(i32),
}

/// The calls the filter answers itself. Sockets: none, not even a pair (one
/// of a pair can send to any socket whose path it knows), so no network, and
/// io_uring, which could open one. A file's mode: the call does nothing,
/// since copying tools change modes as they copy, and a mode changed outside
/// the work area could lock `lsh` out of its own files. A file's owner and
/// extended attributes: refused. So are the calls that matter when a worker
/// runs as root, those that look into another process, and new namespaces.
/// `clone3` fails as if the kernel had none, so the C library falls back to
/// `clone`, whose flags the filter can read.
fn answered() -> Vec<(i64, Answer)> {
    use Answer::{DoesNothing, Fails, OwnOnly};
    let mut calls = vec![
        (libc::SYS_socket, Fails(libc::EACCES)),
        (libc::SYS_socketpair, Fails(libc::EACCES)),
        // The limits and processors of a process: a worker may set its own.
        (libc::SYS_prlimit64, OwnOnly(libc::EPERM)),
        (libc::SYS_sched_setaffinity, OwnOnly(libc::EPERM)),
        (libc::SYS_io_uring_setup, Fails(libc::EPERM)),
        (libc::SYS_io_uring_enter, Fails(libc::EPERM)),
        (libc::SYS_io_uring_register, Fails(libc::EPERM)),
        (libc::SYS_clone3, Fails(libc::ENOSYS)),
        (libc::SYS_fchmod, DoesNothing),
        (libc::SYS_fchmodat, DoesNothing),
        (libc::SYS_fchmodat2, DoesNothing),
        (libc::SYS_fchown, Fails(libc::EPERM)),
        (libc::SYS_fchownat, Fails(libc::EPERM)),
        (libc::SYS_setxattr, Fails(libc::EPERM)),
        (libc::SYS_lsetxattr, Fails(libc::EPERM)),
        (libc::SYS_fsetxattr, Fails(libc::EPERM)),
        (libc::SYS_removexattr, Fails(libc::EPERM)),
        (libc::SYS_lremovexattr, Fails(libc::EPERM)),
        (libc::SYS_fremovexattr, Fails(libc::EPERM)),
        // `setxattrat` and `removexattrat` (Linux 6.13), numbered alike on
        // every architecture.
        (463, Fails(libc::EPERM)),
        (466, Fails(libc::EPERM)),
    ];
    calls.extend(
        [
            // The machine itself.
            libc::SYS_reboot,
            libc::SYS_kexec_load,
            libc::SYS_kexec_file_load,
            libc::SYS_init_module,
            libc::SYS_finit_module,
            libc::SYS_delete_module,
            libc::SYS_bpf,
            libc::SYS_perf_event_open,
            libc::SYS_swapon,
            libc::SYS_swapoff,
            libc::SYS_syslog,
            libc::SYS_acct,
            libc::SYS_quotactl,
            libc::SYS_settimeofday,
            libc::SYS_clock_settime,
            libc::SYS_clock_adjtime,
            libc::SYS_adjtimex,
            libc::SYS_sethostname,
            libc::SYS_setdomainname,
            libc::SYS_lookup_dcookie,
            libc::SYS_keyctl,
            libc::SYS_add_key,
            libc::SYS_request_key,
            libc::SYS_userfaultfd,
            // Mounts and namespaces.
            libc::SYS_mount,
            libc::SYS_umount2,
            libc::SYS_pivot_root,
            libc::SYS_chroot,
            libc::SYS_open_tree,
            libc::SYS_move_mount,
            libc::SYS_fsopen,
            libc::SYS_fsconfig,
            libc::SYS_fsmount,
            libc::SYS_fspick,
            libc::SYS_mount_setattr,
            libc::SYS_unshare,
            libc::SYS_setns,
            // Another process, or a file by its handle and not its path.
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_name_to_handle_at,
            libc::SYS_open_by_handle_at,
            libc::SYS_pidfd_open,
            libc::SYS_pidfd_getfd,
            libc::SYS_pidfd_send_signal,
            libc::SYS_process_madvise,
            libc::SYS_process_mrelease,
            libc::SYS_kcmp,
            libc::SYS_get_robust_list,
            libc::SYS_move_pages,
            libc::SYS_migrate_pages,
            // The priority of any process of this account, `lsh` included.
            libc::SYS_setpriority,
            libc::SYS_ioprio_set,
            libc::SYS_sched_setscheduler,
            libc::SYS_sched_setparam,
            libc::SYS_sched_setattr,
            // A program that is no file, so that no grant names it.
            libc::SYS_memfd_create,
            libc::SYS_memfd_secret,
            libc::SYS_execveat,
        ]
        .map(|call| (call, Fails(libc::EPERM))),
    );
    #[cfg(target_arch = "x86_64")]
    calls.extend([
        (libc::SYS_chmod, DoesNothing),
        (libc::SYS_chown, Fails(libc::EPERM)),
        (libc::SYS_lchown, Fails(libc::EPERM)),
        (libc::SYS_iopl, Fails(libc::EPERM)),
        (libc::SYS_ioperm, Fails(libc::EPERM)),
    ]);
    calls
}

fn statement(code: u16, k: u32) -> sock_filter {
    sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

fn jump(code: u16, k: u32, jt: u8, jf: u8) -> sock_filter {
    sock_filter { code, jt, jf, k }
}

/// The seccomp filter, as a BPF program. A call made for another
/// architecture ends the process; on x86_64, so does nothing else, but a
/// call by the x32 numbering fails, since it could bypass the numbers below.
/// A `clone` that makes a namespace is refused.
fn filter() -> Result<Vec<sock_filter>, String> {
    let arch = AUDIT_ARCH.ok_or_else(|| {
        format!(
            "the linux sandbox is built for x86_64 and aarch64, not {}",
            std::env::consts::ARCH
        )
    })?;
    let errno = |code: i32| libc::SECCOMP_RET_ERRNO | u32::try_from(code).unwrap_or(1);
    let mut program = vec![
        statement(BPF_LD_W_ABS, SECCOMP_ARCH),
        jump(BPF_JEQ_K, arch, 1, 0),
        statement(BPF_RET_K, libc::SECCOMP_RET_KILL_PROCESS),
        statement(BPF_LD_W_ABS, SECCOMP_NR),
    ];
    if cfg!(target_arch = "x86_64") {
        program.push(jump(BPF_JGE_K, 0x4000_0000, 0, 1));
        program.push(statement(BPF_RET_K, errno(libc::ENOSYS)));
    }
    for (call, answer) in answered() {
        let call =
            u32::try_from(call).map_err(|_| format!("the call number {call} is too large"))?;
        let answer = match answer {
            Answer::Fails(code) => errno(code),
            Answer::DoesNothing => libc::SECCOMP_RET_ERRNO,
            Answer::OwnOnly(code) => {
                program.extend([
                    // Not this call: on to the next one's comparison.
                    jump(BPF_JEQ_K, call, 0, 4),
                    statement(BPF_LD_W_ABS, SECCOMP_ARG0_LOW),
                    jump(BPF_JEQ_K, 0, 0, 1),
                    statement(BPF_RET_K, libc::SECCOMP_RET_ALLOW),
                    statement(BPF_RET_K, errno(code)),
                ]);
                continue;
            }
        };
        program.push(jump(BPF_JEQ_K, call, 0, 1));
        program.push(statement(BPF_RET_K, answer));
    }
    let clone = u32::try_from(libc::SYS_clone)
        .map_err(|_| "the call number of clone is too large".to_owned())?;
    program.extend([
        // Not `clone`: on to the last statement, which allows the call.
        jump(BPF_JEQ_K, clone, 0, 3),
        statement(BPF_LD_W_ABS, SECCOMP_ARG0_LOW),
        jump(BPF_JSET_K, CLONE_NAMESPACES, 0, 1),
        statement(BPF_RET_K, errno(libc::EPERM)),
        statement(BPF_RET_K, libc::SECCOMP_RET_ALLOW),
    ]);
    Ok(program)
}

/// The program loader an ELF program names (`PT_INTERP`), which the kernel
/// runs with it. A script, a static program, or a file that cannot be read
/// names none.
pub fn interpreter(program: &Path) -> Option<PathBuf> {
    let mut header = [0u8; 64];
    let mut file = fs::File::open(program).ok()?;
    file.read_exact(&mut header).ok()?;
    // A 64-bit, little-endian ELF file.
    if header.get(..6)? != b"\x7fELF\x02\x01" {
        return None;
    }
    let u16_at = |bytes: &[u8], at: usize| -> Option<u64> {
        Some(u64::from(u16::from_le_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let u32_at = |bytes: &[u8], at: usize| -> Option<u64> {
        Some(u64::from(u32::from_le_bytes(
            bytes.get(at..at + 4)?.try_into().ok()?,
        )))
    };
    let u64_at = |bytes: &[u8], at: usize| -> Option<u64> {
        Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
    };
    let table = u64_at(&header, 0x20)?;
    let size = u16_at(&header, 0x36)?;
    let count = u16_at(&header, 0x38)?;
    if size < 56 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(table.checked_add(size.checked_mul(count)?)?.min(1 << 20))
        .read_to_end(&mut bytes)
        .ok()?;
    let mut all = header.to_vec();
    all.extend(bytes);
    for index in 0..count {
        let at = usize::try_from(table.checked_add(index.checked_mul(size)?)?).ok()?;
        // `PT_INTERP`
        if u32_at(&all, at)? != 3 {
            continue;
        }
        let offset = u64_at(&all, at + 0x08)?;
        let length = u64_at(&all, at + 0x20)?.min(4096);
        let mut name = vec![0u8; usize::try_from(length).ok()?];
        let mut file = fs::File::open(program).ok()?;
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset)).ok()?;
        file.read_exact(&mut name).ok()?;
        let name = name.split(|byte| *byte == 0).next()?;
        let name = std::str::from_utf8(name).ok()?;
        return fs::canonicalize(name).ok();
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Runs the filter on one call, as the kernel would.
    fn answer(program: &[sock_filter], arch: u32, call: i64, flags: u32) -> u32 {
        let call = u32::try_from(call).unwrap();
        let mut at = 0;
        let mut word = 0;
        loop {
            let step = &program[at];
            at += 1;
            match step.code {
                BPF_LD_W_ABS => {
                    word = match step.k {
                        SECCOMP_NR => call,
                        SECCOMP_ARCH => arch,
                        SECCOMP_ARG0_LOW => flags,
                        other => panic!("no word at {other}"),
                    }
                }
                BPF_JEQ_K | BPF_JGE_K | BPF_JSET_K => {
                    let taken = match step.code {
                        BPF_JEQ_K => word == step.k,
                        BPF_JGE_K => word >= step.k,
                        _ => word & step.k != 0,
                    };
                    at += usize::from(if taken { step.jt } else { step.jf });
                }
                BPF_RET_K => return step.k,
                other => panic!("no statement {other:#x}"),
            }
        }
    }

    #[test]
    fn the_filter_answers_each_call_as_it_says() {
        let program = filter().unwrap();
        let arch = AUDIT_ARCH.unwrap();
        let refused = libc::SECCOMP_RET_ERRNO | 1;
        let run = |call, flags| answer(&program, arch, call, flags);
        for call in [
            libc::SYS_reboot,
            libc::SYS_init_module,
            libc::SYS_finit_module,
            libc::SYS_delete_module,
            libc::SYS_kexec_load,
            libc::SYS_bpf,
            libc::SYS_mount,
            libc::SYS_umount2,
            libc::SYS_pivot_root,
            libc::SYS_swapon,
            libc::SYS_swapoff,
            libc::SYS_ptrace,
            libc::SYS_unshare,
            libc::SYS_settimeofday,
            libc::SYS_open_by_handle_at,
            libc::SYS_fchown,
            libc::SYS_io_uring_setup,
            libc::SYS_pidfd_open,
            libc::SYS_setpriority,
            libc::SYS_ioprio_set,
            libc::SYS_sched_setscheduler,
            libc::SYS_sched_setattr,
            libc::SYS_memfd_create,
            libc::SYS_execveat,
        ] {
            assert_eq!(run(call, 0), refused, "call {call}");
        }
        // Its own limits and processors, but no other process's.
        for call in [libc::SYS_prlimit64, libc::SYS_sched_setaffinity] {
            assert_eq!(run(call, 0), libc::SECCOMP_RET_ALLOW, "call {call}");
            assert_eq!(run(call, 4321), refused, "call {call}");
        }
        #[cfg(target_arch = "x86_64")]
        for call in [libc::SYS_iopl, libc::SYS_ioperm, libc::SYS_chown] {
            assert_eq!(run(call, 0), refused, "call {call}");
        }
        for call in [libc::SYS_socket, libc::SYS_socketpair] {
            assert_eq!(run(call, 0), libc::SECCOMP_RET_ERRNO | 13); // EACCES
        }
        assert_eq!(run(libc::SYS_fchmodat, 0), libc::SECCOMP_RET_ERRNO);
        assert_eq!(
            run(libc::SYS_clone3, 0),
            libc::SECCOMP_RET_ERRNO | 38 // ENOSYS
        );
        // A thread, as the C library makes one, and a new process.
        let thread = 0x003d_0f00;
        assert_eq!(run(libc::SYS_clone, thread), libc::SECCOMP_RET_ALLOW);
        assert_eq!(run(libc::SYS_clone, 17), libc::SECCOMP_RET_ALLOW);
        for namespace in [0x0002_0000, 0x1000_0000, 0x4000_0000] {
            assert_eq!(run(libc::SYS_clone, 17 | namespace), refused);
        }
        for call in [libc::SYS_read, libc::SYS_write, libc::SYS_openat] {
            assert_eq!(run(call, 0), libc::SECCOMP_RET_ALLOW, "call {call}");
        }
        assert_eq!(
            answer(&program, arch ^ 1, libc::SYS_read, 0),
            libc::SECCOMP_RET_KILL_PROCESS
        );
        #[cfg(target_arch = "x86_64")]
        assert_eq!(
            run(0x4000_0000 + libc::SYS_read, 0),
            libc::SECCOMP_RET_ERRNO | 38
        );
    }

    #[test]
    fn the_sandbox_can_be_applied_here_and_leaves_lsh_unrestricted() {
        check().unwrap();
        // This thread was not restricted: it can still open a socket and
        // read a file the check's thread was not granted.
        std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        fs::read("/etc/hostname")
            .or_else(|_| fs::read("/etc/passwd"))
            .unwrap();
    }

    #[test]
    fn the_loader_of_a_system_program_is_found() {
        let shell = fs::canonicalize("/bin/sh").unwrap();
        let loader = interpreter(&shell).unwrap();
        assert!(loader.is_file(), "{}", loader.display());
        assert!(interpreter(Path::new("/etc/passwd")).is_none());
    }
}
