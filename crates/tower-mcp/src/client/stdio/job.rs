//! A Windows Job Object that owns a launched process tree.
//!
//! All unsafe code behind [`StdioClientTransport::spawn_command_in_job`] is
//! here. Every handle is an [`OwnedHandle`], so it closes on every path, and
//! closing the last handle to a [`Job`] ends the processes in it.
//!
//! [`StdioClientTransport::spawn_command_in_job`]:
//!     super::StdioClientTransport::spawn_command_in_job

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use tokio::process::{Child, Command};
use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_SUSPENDED, DEBUG_ONLY_THIS_PROCESS, DEBUG_PROCESS,
    GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SUSPEND_RESUME,
};

/// Exit code of terminated processes, the one `std` uses for `Child::kill`.
const TERMINATED: u32 = 1;

/// A private job. Dropping it terminates every process still in it.
pub(super) struct Job(OwnedHandle);

impl Job {
    /// Create an empty, unnamed job that ends its processes when its handle
    /// closes. It sets no breakaway limit, so descendants cannot leave it.
    fn new() -> io::Result<Self> {
        // SAFETY: both arguments may be null. Null attributes make the handle
        // non-inheritable and a null name makes the job unnamed, so this
        // process holds the only handle to it.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(last_error("could not create a job object"));
        }
        // SAFETY: the call succeeded, and nothing else owns the new handle.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });

        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the job handle is open, and `limits` is the structure this
        // information class expects, passed with its own size.
        let ok = unsafe {
            SetInformationJobObject(
                job.handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        if ok == 0 {
            return Err(last_error("could not configure the job object"));
        }
        Ok(job)
    }

    fn handle(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    /// Put a suspended `child` in this job.
    fn assign(&self, child: &Child) -> io::Result<()> {
        let Some(process) = child.raw_handle() else {
            return Err(io::Error::other("the process exited before it was started"));
        };
        // SAFETY: the job handle is open. `child` owns the process handle, and
        // the borrow of `child` keeps it open for the call.
        if unsafe { AssignProcessToJobObject(self.handle(), process) } == 0 {
            return Err(last_error("could not assign the process to its job"));
        }
        Ok(())
    }

    /// How many processes in the job have not exited yet.
    pub(super) fn active_processes(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the job handle is open, `info` is writable and is the
        // structure this information class fills in, passed with its own size.
        // The returned length is optional.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(last_error("could not query the job object"));
        }
        Ok(info.ActiveProcesses)
    }

    /// Terminate every process in the job.
    pub(super) fn terminate(&self) -> io::Result<()> {
        // SAFETY: the job handle is open and refers to the job created by
        // `new`, never to a job this process is in.
        if unsafe { TerminateJobObject(self.handle(), TERMINATED) } == 0 {
            return Err(last_error("could not terminate the job"));
        }
        Ok(())
    }
}

/// Reject creation flags that the process could not be started or owned with.
pub(super) fn check_creation_flags(flags: u32) -> Result<(), String> {
    for (flag, name, reason) in [
        (
            CREATE_SUSPENDED,
            "CREATE_SUSPENDED",
            "the process is started suspended and resumed once it is in the job",
        ),
        (
            CREATE_BREAKAWAY_FROM_JOB,
            "CREATE_BREAKAWAY_FROM_JOB",
            "the process must stay in the job that owns it",
        ),
        (
            DEBUG_PROCESS,
            "DEBUG_PROCESS",
            "the process would wait for a debugger that does not exist",
        ),
        (
            DEBUG_ONLY_THIS_PROCESS,
            "DEBUG_ONLY_THIS_PROCESS",
            "the process would wait for a debugger that does not exist",
        ),
    ] {
        if flags & flag != 0 {
            return Err(format!(
                "creation flag {name} cannot be used with spawn_command_in_job: {reason}"
            ));
        }
    }
    Ok(())
}

/// Spawn `cmd` inside a new job, with `flags` as its creation flags.
///
/// The process runs no code before it is in the job. On an error it has been
/// terminated, and dropping the future terminates it too.
pub(super) async fn spawn(cmd: &mut Command, flags: u32) -> io::Result<(Child, Job)> {
    spawn_with(cmd, flags, |_| Ok(())).await
}

/// [`spawn`], with a hook that is given the suspended process before anything
/// else happens to it. Tests use it to watch the process or to fail the spawn.
async fn spawn_with(
    cmd: &mut Command,
    flags: u32,
    created: impl FnOnce(&Child) -> io::Result<()>,
) -> io::Result<(Child, Job)> {
    // Created first: a failure here leaves no process to clean up.
    let job = Job::new()?;
    // This future owns the child and the job throughout. Dropping it at an
    // await below ends the process through `kill_on_drop`, and through the job
    // once the process is in it.
    let mut child = cmd
        .kill_on_drop(true)
        .creation_flags(flags | CREATE_SUSPENDED)
        .spawn()?;

    let started = match created(&child).and_then(|()| job.assign(&child)) {
        Ok(()) => resume(&child).await,
        Err(error) => Err(error),
    };
    let Err(error) = started else {
        return Ok((child, job));
    };

    // Nothing else would end a process that is still suspended. The wait has
    // no timeout, because the runtime may have no timer to build one with. It
    // starts only if Windows accepted the termination, and ends when that
    // completes. The caller can bound it by dropping this future.
    if let Err(e) = child.kill().await {
        tracing::error!(error = %e, "Could not terminate a process that failed to start");
    }
    Err(error)
}

/// Resume `child`, which was created suspended.
async fn resume(child: &Child) -> io::Result<()> {
    let pid = child
        .id()
        .filter(|&pid| pid != 0)
        .ok_or_else(|| io::Error::other("could not get the process id"))?;

    // The lookup lists every thread on the machine, so it runs off the async
    // workers. It can outlive this future, and can stay queued for long after
    // it, so it is given only the process id. A handle would keep the process
    // object of a cancelled spawn alive until the lookup had run. Once the
    // spawn is cancelled the id may be reused, but then the result is dropped.
    let thread_id = tokio::task::spawn_blocking(move || only_thread_of(pid))
        .await
        .map_err(|e| io::Error::other(format!("the main thread lookup failed: {e}")))??;

    // `child` has held its process handle open since the process was created,
    // so `pid` still names that process. Opening and resuming the thread is
    // left to this future, so a spawn that was cancelled resumes nothing.
    let thread = open_thread_of(pid, thread_id)?;

    // SAFETY: the thread handle is open and has suspend/resume access.
    match unsafe { ResumeThread(thread.as_raw_handle()) } {
        u32::MAX => Err(last_error("could not resume the main thread")),
        1 => Ok(()),
        // 0: it was already running, perhaps before it was in the job.
        // More: something else suspended it too, and it is still suspended.
        count => Err(io::Error::other(format!(
            "the main thread had suspend count {count}, expected 1"
        ))),
    }
}

/// Open thread `thread_id`, and check that it belongs to process `pid`.
///
/// The caller must keep a handle to the process open, so that `pid` is not
/// reused.
fn open_thread_of(pid: u32, thread_id: u32) -> io::Result<OwnedHandle> {
    // SAFETY: takes plain integers. The handle is checked below.
    let handle = unsafe {
        OpenThread(
            THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
            0,
            thread_id,
        )
    };
    if handle.is_null() {
        return Err(last_error("could not open the main thread"));
    }
    // SAFETY: the call succeeded, and nothing else owns the new handle.
    let thread = unsafe { OwnedHandle::from_raw_handle(handle) };

    // The thread id could have been reused since the snapshot. The open handle
    // pins the thread, so this answer stays true for the resume.
    // SAFETY: the thread handle is open and has query access.
    let owner = unsafe { GetProcessIdOfThread(thread.as_raw_handle()) };
    if owner == 0 {
        return Err(last_error(
            "could not identify the owner of the main thread",
        ));
    }
    if owner != pid {
        return Err(io::Error::other(format!(
            "thread {thread_id} belongs to process {owner}, expected {pid}"
        )));
    }
    Ok(thread)
}

/// The id of the main thread of process `pid`, which has not run yet.
///
/// `std` exposes the main thread handle only from Rust 1.100, so the thread is
/// looked up. A process that has not run yet has exactly one thread. Finding
/// any other number means it is not in the expected state, and is an error.
fn only_thread_of(pid: u32) -> io::Result<u32> {
    // SAFETY: takes plain integers. A thread snapshot covers the whole system
    // and ignores the process id.
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(last_error("could not list threads"));
    }
    // SAFETY: the call succeeded, and nothing else owns the new handle.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(handle) };

    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // A second match ends the walk, but a single one cannot: the order of the
    // entries is not documented, so only the end shows that there is no other.
    let mut found = None;
    // SAFETY: the snapshot handle is open, and `entry` is writable with
    // `dwSize` set to its size.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        if entry.th32OwnerProcessID == pid && found.replace(entry.th32ThreadID).is_some() {
            return Err(io::Error::other(
                "the suspended process has more than one thread",
            ));
        }
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        // SAFETY: as for `Thread32First`.
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    let end = io::Error::last_os_error();
    if end.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(describe("could not list threads", end));
    }
    found.ok_or_else(|| io::Error::other("the suspended process has no thread"))
}

/// The calling thread's last Win32 error, prefixed with what failed.
fn last_error(what: &str) -> io::Error {
    describe(what, io::Error::last_os_error())
}

fn describe(what: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

#[cfg(test)]
mod tests {
    use std::cell::OnceCell;
    use std::future::poll_fn;
    use std::os::windows::io::BorrowedHandle;
    use std::pin::pin;
    use std::process::Stdio;
    use std::task::Poll;

    use tokio::runtime::Builder;
    use windows_sys::Win32::Foundation::{CompareObjectHandles, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

    use super::*;

    /// Exit code of [`command`] if it ever runs, so that any other code shows
    /// it was terminated while suspended.
    const RAN: u32 = 7;

    fn command() -> Command {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", &format!("exit {RAN}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        cmd
    }

    /// A handle to `child` that outlives it.
    fn watch(child: &Child) -> OwnedHandle {
        // SAFETY: `child` owns the handle and outlives this borrow.
        let handle = unsafe { BorrowedHandle::borrow_raw(child.raw_handle().unwrap()) };
        handle.try_clone_to_owned().unwrap()
    }

    fn ended(process: &OwnedHandle, millis: u32) -> bool {
        // SAFETY: the process handle is open and has synchronize access.
        match unsafe { WaitForSingleObject(process.as_raw_handle(), millis) } {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => false,
            _ => panic!("{}", io::Error::last_os_error()),
        }
    }

    fn exit_code(process: &OwnedHandle) -> u32 {
        assert!(ended(process, 10_000), "the process was left behind");
        let mut code = 0;
        // SAFETY: the process handle is open, and `code` is writable.
        let ok = unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
        code
    }

    /// How many handles this test process has to `process`, including the one
    /// passed in. Handles to other objects, and handles that other programs
    /// hold, are not counted, so parallel tests do not change the result.
    fn handles_to(process: &OwnedHandle) -> usize {
        // Handle values are small multiples of four. The range has room for
        // 65,535 of them, far more than the tests have open.
        (4..1 << 18)
            .step_by(4)
            .filter(|&value| {
                let candidate = ptr::without_provenance_mut(value);
                // SAFETY: the call only compares. A value that is not an open
                // handle makes it return false.
                unsafe { CompareObjectHandles(process.as_raw_handle(), candidate) != 0 }
            })
            .count()
    }

    /// A failure between creating the process and resuming it must not leave
    /// the suspended process behind.
    async fn assert_failed_start_is_cleaned_up() {
        let mut process = None;
        let result = spawn_with(&mut command(), 0, |child| {
            process = Some(watch(child));
            Err(io::Error::other("injected failure"))
        })
        .await;

        let error = result.err().expect("the spawn must fail");
        assert_eq!(error.to_string(), "injected failure");
        let process = process.expect("the process was created");
        // The spawn has waited for the process, so this does not have to.
        assert!(ended(&process, 0), "the process is still there");
        assert_eq!(exit_code(&process), TERMINATED, "the process ran");
    }

    #[tokio::test]
    async fn a_process_that_cannot_be_started_is_terminated() {
        assert_failed_start_is_cleaned_up().await;
    }

    /// The cleanup must not need a timer. Building one without the time driver
    /// panics, which would hide the error.
    #[test]
    fn a_failed_start_reports_its_error_without_a_time_driver() {
        let runtime = Builder::new_current_thread().build().unwrap();
        runtime.block_on(assert_failed_start_is_cleaned_up());
    }

    /// Dropping the spawn while the thread lookup is pending ends the process.
    /// The lookup cannot be cancelled, so it then runs without the spawn. Until
    /// it does, it must not keep the process object alive.
    #[test]
    fn cancelling_during_the_thread_lookup_ends_the_process() {
        // The only blocking thread is kept busy, so the lookup stays queued.
        let runtime = Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let (release, busy) = std::sync::mpsc::channel::<()>();
        let blocker = runtime.spawn_blocking(move || busy.recv());

        let process = OnceCell::new();
        runtime.block_on(async {
            let mut cmd = command();
            let mut spawn = pin!(spawn_with(&mut cmd, 0, |child| {
                process.set(watch(child)).unwrap();
                Ok(())
            }));
            let pending = poll_fn(|cx| Poll::Ready(spawn.as_mut().poll(cx).is_pending())).await;
            assert!(pending, "the spawn must be waiting for the lookup");
            let process = process.get().expect("the process was created");
            assert!(!ended(process, 0), "the process must still be suspended");
            // This also shows that the count below would find a handle.
            assert_eq!(
                handles_to(process),
                2,
                "expected the child's and the test's"
            );
            // `spawn` is dropped here.
        });

        let process = process.into_inner().unwrap();
        assert_ne!(exit_code(&process), RAN, "the process ran");
        // The lookup is still queued.
        assert_eq!(handles_to(&process), 1, "the lookup holds a process handle");

        // Let the lookup run, and wait for a task queued behind it.
        drop(release);
        runtime.block_on(async {
            let _ = blocker.await.unwrap();
            tokio::task::spawn_blocking(|| ()).await.unwrap();
        });
    }

    #[test]
    fn conflicting_creation_flags_are_named() {
        assert_eq!(check_creation_flags(0), Ok(()));
        for (flag, name) in [
            (CREATE_SUSPENDED, "CREATE_SUSPENDED"),
            (CREATE_BREAKAWAY_FROM_JOB, "CREATE_BREAKAWAY_FROM_JOB"),
            (DEBUG_PROCESS, "DEBUG_PROCESS"),
            (DEBUG_ONLY_THIS_PROCESS, "DEBUG_ONLY_THIS_PROCESS"),
        ] {
            let error = check_creation_flags(flag | 0x200).unwrap_err();
            assert!(error.contains(name), "{error}");
        }
    }
}
