//! `StdioClientTransport::spawn_command_in_job` with real processes.
//!
//! The test re-executes itself. With `STDIO_JOB_ROLE` unset it is the driver,
//! which is the MCP client side. The driver starts a launcher through the
//! transport, and the launcher starts a worker, the way `npx.cmd` starts a
//! server. Each way of stopping the transport first runs through
//! `spawn_command`, to show that the worker outlives its launcher when nothing
//! owns the process tree, and then through `spawn_command_in_job`.
//!
//! Whether a process is gone is read from a handle the driver holds, so a
//! reused process id cannot be mistaken for it. That a worker survived is shown
//! by it writing more after its launcher is gone.
//!
//! Every role ends itself after a fixed lifetime, and the driver terminates
//! what it has handles to when a check fails.
//!
//! It has its own `main` (`harness = false`) because libtest writes to stdout,
//! which in the launcher role is the protocol stream.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    match std::env::var(windows::ROLE).as_deref() {
        Ok("launcher") => windows::launcher(),
        Ok("worker") => windows::worker(),
        Ok(role) => panic!("unknown role {role}"),
        Err(_) => windows::drive(),
    }
}

#[cfg(windows)]
mod windows {
    use std::io::{Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use tempfile::TempDir;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::process::Command;
    use tokio::time::{sleep, timeout};
    use tower_mcp::client::{ClientTransport, StdioClientTransport};
    use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CREATE_SUSPENDED,
        DEBUG_ONLY_THIS_PROCESS, DEBUG_PROCESS, GetExitCodeProcess, GetPriorityClass,
        IDLE_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };

    pub const ROLE: &str = "STDIO_JOB_ROLE";
    /// What the launcher does when its stdin closes: `exit` or `ignore`.
    const ON_EOF: &str = "STDIO_JOB_ON_EOF";

    /// Created by the driver to let the worker finish.
    const RELEASE_FILE: &str = "release";
    /// Grows for as long as the worker runs.
    const BEAT_FILE: &str = "beat";

    /// How a launcher exits on its own, as opposed to 1 for a terminated one.
    const LAUNCHER_DONE: i32 = 17;
    const WORKER_DONE: i32 = 23;
    const EXPIRED: i32 = 99;

    /// When a launcher, worker or bystander ends itself. Longer than the
    /// driver's lifetime, so that expiring never passes for being stopped.
    const CHILD_LIFETIME: Duration = Duration::from_secs(150);
    const DRIVER_LIFETIME: Duration = Duration::from_secs(120);
    /// Bound on each wait for something that should happen promptly.
    const PATIENCE: Duration = Duration::from_secs(20);
    const POLL: Duration = Duration::from_millis(10);

    /// End this process after `lifetime`, whatever it is doing by then.
    fn expire_after(lifetime: Duration) {
        std::thread::spawn(move || {
            std::thread::sleep(lifetime);
            eprintln!("stdio_job: process {} expired", std::process::id());
            std::process::exit(EXPIRED);
        });
    }

    // ------------------------------------------------------------------------
    // Launcher and worker roles
    // ------------------------------------------------------------------------

    // Windows has no zombies, and a worker that nobody waits for is the point.
    #[allow(clippy::zombie_processes)]
    pub fn launcher() {
        // First, with no delay: a worker started before the launcher is in
        // its job would escape it.
        let worker = worker_command().spawn().expect("start the worker");
        expire_after(CHILD_LIFETIME);

        // `worker` stays open until this process ends, so the id stays valid
        // for as long as the driver can be opening it.
        println!("{}", worker.id());
        eprintln!("launcher started");

        match std::env::var(ON_EOF).as_deref() {
            Ok("exit") => {
                let _ = std::io::stdin().read_to_end(&mut Vec::new());
                std::process::exit(LAUNCHER_DONE);
            }
            _ => loop {
                std::thread::park();
            },
        }
    }

    /// A worker in the current directory, detached from its parent's stdio.
    fn worker_command() -> std::process::Command {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .env(ROLE, "worker")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    pub fn worker() {
        expire_after(CHILD_LIFETIME);
        let mut beat = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(BEAT_FILE)
            .unwrap();
        while !Path::new(RELEASE_FILE).exists() {
            beat.write_all(b".").unwrap();
            std::thread::sleep(POLL);
        }
        std::process::exit(WORKER_DONE);
    }

    // ------------------------------------------------------------------------
    // Driver role
    // ------------------------------------------------------------------------

    /// A handle to a fixture process, terminated when dropped.
    struct Process {
        name: &'static str,
        handle: OwnedHandle,
    }

    impl Process {
        /// `pid` must be kept from being reused by someone else's open handle.
        fn open(name: &'static str, pid: u32) -> Self {
            let access =
                PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
            // SAFETY: takes plain integers. The handle is checked below.
            let handle = unsafe { OpenProcess(access, 0, pid) };
            assert!(
                !handle.is_null(),
                "open {name} {pid}: {}",
                std::io::Error::last_os_error()
            );
            // SAFETY: the call succeeded, and nothing else owns the handle.
            let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
            Self { name, handle }
        }

        /// Whether the process has ended, waiting in the kernel for `millis`.
        fn ended(&self, millis: u32) -> bool {
            // SAFETY: the handle is open and has synchronize access.
            match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), millis) } {
                WAIT_OBJECT_0 => true,
                WAIT_TIMEOUT => false,
                _ => panic!(
                    "wait for {}: {}",
                    self.name,
                    std::io::Error::last_os_error()
                ),
            }
        }

        async fn assert_ends(&self, context: &str) {
            let deadline = Instant::now() + PATIENCE;
            while !self.ended(0) {
                assert!(
                    Instant::now() < deadline,
                    "{context}: the {} is still running",
                    self.name
                );
                sleep(POLL).await;
            }
        }

        fn exit_code(&self) -> i32 {
            assert!(self.ended(0), "the {} is still running", self.name);
            let mut code = 0;
            // SAFETY: the handle is open with query access, and `code` is
            // writable.
            let ok = unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) };
            assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
            code as i32
        }

        fn priority_class(&self) -> u32 {
            // SAFETY: the handle is open with query access.
            unsafe { GetPriorityClass(self.handle.as_raw_handle()) }
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            if !self.ended(0) {
                // SAFETY: the handle is open with terminate access, and only
                // ever refers to a process this test started.
                unsafe { TerminateProcess(self.handle.as_raw_handle(), 1) };
                self.ended(5_000);
            }
        }
    }

    /// Show that the worker running in `dir` is alive after this call began,
    /// by waiting for it to write more.
    async fn assert_progress(dir: &Path, context: &str) {
        let written = || std::fs::read(dir.join(BEAT_FILE)).map_or(0, |beat| beat.len());
        let start = written();
        let deadline = Instant::now() + PATIENCE;
        while written() < start + 5 {
            assert!(
                Instant::now() < deadline,
                "{context}: the worker is not running"
            );
            sleep(POLL).await;
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Spawn {
        /// `spawn_command`: the control, which owns the launcher only.
        Command,
        /// `spawn_command_in_job`.
        InJob,
    }

    /// A transport with its launcher and worker, all running.
    ///
    /// Fields drop in order: the processes go before the directory they run in.
    struct Fixture {
        transport: Option<StdioClientTransport>,
        launcher: Process,
        worker: Process,
        dir: TempDir,
    }

    fn launcher_command(dir: &Path, on_eof: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .env(ROLE, "launcher")
            .env(ON_EOF, on_eof)
            .current_dir(dir);
        command
    }

    impl Fixture {
        async fn start(spawn: Spawn, on_eof: &str, close_timeout: Duration) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut command = launcher_command(dir.path(), on_eof);
            let transport = match spawn {
                Spawn::Command => StdioClientTransport::spawn_command(&mut command).await,
                Spawn::InJob => StdioClientTransport::spawn_command_in_job(command, 0).await,
            };
            let transport = transport.unwrap().close_timeout(close_timeout);
            Self::attach(transport, dir).await
        }

        async fn attach(mut transport: StdioClientTransport, dir: TempDir) -> Self {
            let launcher = Process::open("launcher", transport.child_id().unwrap());
            let line = timeout(PATIENCE, transport.recv())
                .await
                .expect("the launcher did not report its worker")
                .unwrap()
                .expect("the launcher closed its stdout");
            // The launcher still runs, because its stdin is open, and holds a
            // handle to the worker, so this id is the worker's.
            let worker = Process::open("worker", line.trim().parse().unwrap());
            assert!(!launcher.ended(0), "the launcher ended early");
            assert_progress(dir.path(), "before stopping").await;
            Self {
                transport: Some(transport),
                launcher,
                worker,
                dir,
            }
        }

        async fn close(&mut self) {
            let transport = self.transport.as_mut().unwrap();
            timeout(PATIENCE, transport.close())
                .await
                .expect("close must not hang")
                .unwrap();
        }

        fn launcher_status(&self) -> Option<i32> {
            self.transport.as_ref().unwrap().exit_status()?.code()
        }

        /// What became of the worker once the launcher is gone. Called with
        /// the transport still in scope unless the test dropped it, so a job
        /// that is only released with the transport fails here.
        async fn assert_worker_fate(&self, spawn: Spawn, context: &str) {
            let context = format!("{context}, {spawn:?}");
            self.launcher.assert_ends(&context).await;
            match spawn {
                Spawn::Command => {
                    assert_progress(self.dir.path(), &context).await;
                    assert!(!self.worker.ended(0), "{context}: the worker ended");
                }
                Spawn::InJob => self.worker.assert_ends(&context).await,
            }
        }
    }

    pub fn drive() {
        expire_after(DRIVER_LIFETIME);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            // Started by the driver, so it is in no job that a transport owns.
            let bystander_dir = tempfile::tempdir().unwrap();
            let child = worker_command()
                .current_dir(bystander_dir.path())
                .spawn()
                .unwrap();
            let bystander = Process {
                name: "bystander",
                handle: child.into(),
            };

            // The first three each stop a worker that never ends by itself.
            for spawn in [Spawn::Command, Spawn::InJob] {
                launcher_exits_on_eof(spawn).await;
                launcher_ignores_eof(spawn).await;
                dropped_without_close(spawn).await;
                close_is_cancelled(spawn).await;
                println!("ok {spawn:?}");
            }
            // Without a window the launcher gets its own console host, which
            // can be in the job too and must not keep `close` waiting.
            for flags in [0, CREATE_NO_WINDOW] {
                worker_finishes_within_the_grace_period(flags).await;
                println!("ok worker finishes, flags {flags:#x}");
            }
            command_settings_are_kept().await;
            println!("ok command settings");
            conflicting_flags_are_rejected().await;
            println!("ok conflicting flags");

            assert_progress(bystander_dir.path(), "unrelated process").await;
            assert!(!bystander.ended(0), "an unrelated process was stopped");
            println!("ok unrelated process");
        });
    }

    async fn launcher_exits_on_eof(spawn: Spawn) {
        let grace = Duration::from_secs(1);
        let mut fixture = Fixture::start(spawn, "exit", grace).await;

        let started = Instant::now();
        fixture.close().await;
        let elapsed = started.elapsed();

        fixture
            .assert_worker_fate(spawn, "launcher exits on EOF")
            .await;
        assert_eq!(
            fixture.launcher_status(),
            Some(LAUNCHER_DONE),
            "{spawn:?}: the launcher's own status must be kept"
        );
        if spawn == Spawn::InJob {
            assert!(
                elapsed >= grace,
                "the worker must get the rest of the grace period, got {elapsed:?}"
            );
        }
    }

    async fn launcher_ignores_eof(spawn: Spawn) {
        let grace = Duration::from_millis(300);
        let mut fixture = Fixture::start(spawn, "ignore", grace).await;

        let started = Instant::now();
        fixture.close().await;
        let elapsed = started.elapsed();

        fixture
            .assert_worker_fate(spawn, "launcher ignores EOF")
            .await;
        assert!(elapsed >= grace, "{spawn:?}: killed after {elapsed:?}");
        assert_eq!(fixture.launcher_status(), Some(1), "{spawn:?}");
    }

    async fn dropped_without_close(spawn: Spawn) {
        let mut fixture = Fixture::start(spawn, "ignore", PATIENCE).await;
        drop(fixture.transport.take());
        fixture
            .assert_worker_fate(spawn, "dropped without close")
            .await;
    }

    /// The transport outlives the cancelled `close`, so this fails if the job
    /// is left to the transport's own drop.
    async fn close_is_cancelled(spawn: Spawn) {
        let mut fixture = Fixture::start(spawn, "ignore", DRIVER_LIFETIME).await;
        let transport = fixture.transport.as_mut().unwrap();
        timeout(Duration::from_millis(100), transport.close())
            .await
            .expect_err("close waits for a launcher that ignores EOF");
        fixture.assert_worker_fate(spawn, "close cancelled").await;
        assert!(fixture.transport.is_some());
    }

    /// A worker that outlives its launcher, but exits before the grace period
    /// ends, exits by itself, and `close` does not wait any longer.
    async fn worker_finishes_within_the_grace_period(flags: u32) {
        let dir = tempfile::tempdir().unwrap();
        let command = launcher_command(dir.path(), "exit");
        let transport = StdioClientTransport::spawn_command_in_job(command, flags)
            .await
            .unwrap()
            // Longer than `PATIENCE`, which bounds `close`: it has to return
            // because the job is empty, not because the grace period ran out.
            .close_timeout(DRIVER_LIFETIME);
        let mut fixture = Fixture::attach(transport, dir).await;
        let Fixture {
            transport,
            launcher,
            worker,
            dir,
        } = &mut fixture;

        let mut close = transport.as_mut().unwrap().close();
        let finish = async {
            launcher.assert_ends("worker finishes").await;
            assert_progress(dir.path(), "after the launcher exited").await;
            assert!(!worker.ended(0), "the worker ended with its launcher");
            std::fs::write(dir.path().join(RELEASE_FILE), b"").unwrap();
        };
        // `finish` ends by releasing the worker, so `close` must still be
        // pending at that point. One that waits for the launcher only returns
        // before it.
        tokio::select! {
            biased;
            result = &mut close => panic!("close did not wait for the worker: {result:?}"),
            () = finish => {}
        }
        timeout(PATIENCE, close)
            .await
            .expect("close must return once the job is empty")
            .unwrap();

        worker.assert_ends("worker finishes").await;
        assert_eq!(worker.exit_code(), WORKER_DONE, "the worker was killed");
        assert_eq!(fixture.launcher_status(), Some(LAUNCHER_DONE));
    }

    /// Environment, directory and stderr come from the `Command`; creation
    /// flags come from the argument only. Every fixture needs the environment
    /// and the directory, so this checks the other two.
    async fn command_settings_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = launcher_command(dir.path(), "exit");
        command
            .stderr(Stdio::piped())
            .creation_flags(IDLE_PRIORITY_CLASS);
        let transport = StdioClientTransport::spawn_command_in_job(
            command,
            BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW,
        )
        .await
        .unwrap()
        .close_timeout(Duration::from_millis(300));
        let mut fixture = Fixture::attach(transport, dir).await;

        assert_eq!(
            fixture.launcher.priority_class(),
            BELOW_NORMAL_PRIORITY_CLASS,
            "the argument replaces flags set on the command"
        );

        let stderr = fixture.transport.as_mut().unwrap().take_stderr();
        let mut stderr = BufReader::new(stderr.expect("stderr stays piped"));
        let mut line = String::new();
        timeout(PATIENCE, stderr.read_line(&mut line))
            .await
            .expect("no diagnostics from the launcher")
            .unwrap();
        assert_eq!(line.trim(), "launcher started");

        fixture.close().await;
        fixture
            .assert_worker_fate(Spawn::InJob, "command settings")
            .await;
    }

    /// Callers spawn transports from tasks on a multi-threaded runtime.
    fn assert_send<T: Send>(value: T) -> T {
        value
    }

    async fn conflicting_flags_are_rejected() {
        for (flag, name) in [
            (CREATE_SUSPENDED, "CREATE_SUSPENDED"),
            (CREATE_BREAKAWAY_FROM_JOB, "CREATE_BREAKAWAY_FROM_JOB"),
            (DEBUG_PROCESS, "DEBUG_PROCESS"),
            (DEBUG_ONLY_THIS_PROCESS, "DEBUG_ONLY_THIS_PROCESS"),
        ] {
            // The program does not exist, so an error that names the flag also
            // shows that nothing was spawned before the flags were checked.
            let command = Command::new("tower-mcp-no-such-program");
            let spawn =
                StdioClientTransport::spawn_command_in_job(command, flag | CREATE_NO_WINDOW);
            let result = assert_send(spawn).await;
            let error = result.err().expect("conflicting flags").to_string();
            assert!(error.contains(name), "{error}");
        }
    }
}
