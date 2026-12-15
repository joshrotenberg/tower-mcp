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
use std::time::Duration;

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
    CREATE_BREAKAWAY_FROM_JOB, CREATE_SUSPENDED, GetProcessIdOfThread, OpenThread, ResumeThread,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

/// How long a failed spawn waits for the process it terminated to be gone.
const FAILED_SPAWN_TIMEOUT: Duration = Duration::from_secs(5);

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

    /// Put a suspended `child` in this job, then let it run.
    fn adopt(&self, child: &Child) -> io::Result<()> {
        let (Some(process), Some(pid)) = (child.raw_handle(), child.id()) else {
            return Err(io::Error::other("the process exited before it was started"));
        };
        // SAFETY: the job handle is open. `process` is the handle `child`
        // owns, and the borrow of `child` keeps it open for the call.
        if unsafe { AssignProcessToJobObject(self.handle(), process) } == 0 {
            return Err(last_error("could not assign the process to its job"));
        }
        resume(pid)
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

/// Reject creation flags that contradict running inside a job.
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
/// terminated.
pub(super) async fn spawn(cmd: &mut Command, flags: u32) -> io::Result<(Child, Job)> {
    // Created first: a failure here leaves no process to clean up.
    let job = Job::new()?;
    let child = spawn_suspended(cmd, flags, |child| job.adopt(child)).await?;
    Ok((child, job))
}

/// Spawn `cmd` suspended and hand it to `start`, which must resume it. If
/// `start` fails the process is terminated, because nothing else would ever
/// end a process that is still suspended.
async fn spawn_suspended(
    cmd: &mut Command,
    flags: u32,
    start: impl FnOnce(&Child) -> io::Result<()>,
) -> io::Result<Child> {
    // `kill_on_drop` covers a panic in `start` and a caller that drops this
    // future during the wait below.
    let mut child = cmd
        .kill_on_drop(true)
        .creation_flags(flags | CREATE_SUSPENDED)
        .spawn()?;
    let Err(error) = start(&child) else {
        return Ok(child);
    };

    if let Err(e) = child.start_kill() {
        tracing::error!(error = %e, "Could not terminate a process that failed to start");
    }
    match tokio::time::timeout(FAILED_SPAWN_TIMEOUT, child.wait()).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            tracing::error!(error = %e, "Error waiting for a process that failed to start");
        }
        Err(_) => tracing::error!("A process that failed to start did not exit after a kill"),
    }
    Err(error)
}

/// Resume the main thread of process `pid`, which was created suspended and
/// whose handle the caller holds, so the id cannot be reused meanwhile.
///
/// `std` exposes the main thread handle only from Rust 1.100, so the thread is
/// looked up. A process that has not run yet has exactly one thread. Finding
/// any other number means it is not in the expected state, and is an error.
fn resume(pid: u32) -> io::Result<()> {
    let thread_id = only_thread_of(pid)?;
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

/// The id of the one thread in process `pid`.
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
    use std::os::windows::io::BorrowedHandle;
    use std::process::Stdio;

    use windows_sys::Win32::System::Threading::GetExitCodeProcess;

    use super::*;

    /// A failure between creating the process and resuming it must not leave
    /// the suspended process behind.
    #[tokio::test]
    async fn a_process_that_cannot_be_started_is_terminated() {
        let mut process = None;
        // Exits with 7 if it ever runs, so that an exit code of 1 shows it
        // was terminated instead.
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "exit 7"])
            .stdin(Stdio::null())
            .stdout(Stdio::null());

        let result = spawn_suspended(&mut cmd, 0, |child| {
            let handle = child.raw_handle().unwrap();
            // SAFETY: `child` owns the handle and outlives this borrow.
            let handle = unsafe { BorrowedHandle::borrow_raw(handle) };
            process = Some(handle.try_clone_to_owned().unwrap());
            Err(io::Error::other("injected failure"))
        })
        .await;

        assert_eq!(result.unwrap_err().to_string(), "injected failure");
        let process = process.expect("the process was created");
        let mut code = 0;
        // SAFETY: the process handle is open, and `code` is writable.
        let ok = unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
        assert_ne!(ok, 0, "{}", io::Error::last_os_error());
        assert_eq!(code, TERMINATED, "the process ran or is still suspended");
    }

    #[test]
    fn conflicting_creation_flags_are_named() {
        assert_eq!(check_creation_flags(0), Ok(()));
        for (flag, name) in [
            (CREATE_SUSPENDED, "CREATE_SUSPENDED"),
            (CREATE_BREAKAWAY_FROM_JOB, "CREATE_BREAKAWAY_FROM_JOB"),
        ] {
            let error = check_creation_flags(flag | 0x200).unwrap_err();
            assert!(error.contains(name), "{error}");
        }
    }
}
