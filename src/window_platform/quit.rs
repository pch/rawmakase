//! Desktop quit and termination-signal wiring.
//!
//! On macOS, Quit (Cmd-Q and the app menu's item) closes the window as its close
//! button does, so the app's close guard runs: it saves the edit, and refuses while
//! an export or Sync Settings runs (see `docs/shutdown.md`). winit's menu sends
//! `terminate:`, which closes the window without asking it first. Quit from the Dock
//! and logging out send `terminate:` too; while work is pending, the app answers
//! them by closing the window the same way, so the guard asks first.
//!
//! On Unix, [`TerminationWatcher`] catches `SIGTERM`, `SIGHUP` (unless already
//! ignored, as under `nohup`) and `SIGINT` so an orderly termination wakes the
//! event loop and runs the bounded `on_exit` shutdown sequence instead of leaving
//! `session.lock` dirty as a crash. A second signal ends the process immediately.
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether quitting now would cut off work: an export or Sync Settings running, or
/// an edit that failed to save. The editor sets it every frame; the app delegate
/// reads it when the system asks to quit, outside any frame.
static WORK_PENDING: AtomicBool = AtomicBool::new(false);

/// Records whether quitting now would cut off work (see [`WORK_PENDING`]).
pub(crate) fn set_work_pending(pending: bool) {
    WORK_PENDING.store(pending, Ordering::Relaxed);
}

/// Points the app menu's Quit item at `performClose:` on the window of `app`, the
/// app being created; the event loop has built the menu by then. The window is
/// the item's target, not the responder chain, so Quit still works while the
/// window is minimized and not key. Elsewhere it does nothing.
#[cfg(target_os = "macos")]
pub(crate) fn through_close_guard(app: &impl winit::raw_window_handle::HasWindowHandle) {
    use objc2::{MainThreadMarker, sel};
    use objc2_app_kit::{NSApplication, NSView};
    use winit::raw_window_handle::RawWindowHandle;
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = app.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: eframe supplies a live NSView, and this runs on its main thread.
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    let Some(window) = view.window() else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    guard_termination(&app, &window);
    let Some(menu) = app.mainMenu() else {
        return;
    };
    for top in menu.itemArray() {
        let Some(submenu) = top.submenu() else {
            continue;
        };
        for item in submenu.itemArray() {
            if item.action() == Some(sel!(terminate:)) {
                // SAFETY: the window implements performClose:, outlives the menu
                // item (the app quits with it), and both are used on the main
                // thread.
                unsafe {
                    item.setTarget(Some(&window));
                    item.setAction(Some(sel!(performClose:)));
                }
            }
        }
    }
}

/// The window `terminate:` closes instead while work is pending, by its number.
#[cfg(target_os = "macos")]
static WINDOW_NUMBER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Gives winit's app delegate `applicationShouldTerminate:`, which winit leaves out,
/// so a `terminate:` from the Dock or a logout goes through the close guard while
/// work is pending. With nothing pending the app quits at once, as before.
#[cfg(target_os = "macos")]
fn guard_termination(app: &objc2_app_kit::NSApplication, window: &objc2_app_kit::NSWindow) {
    use objc2::{runtime::Imp, sel};
    WINDOW_NUMBER.store(window.windowNumber(), Ordering::Relaxed);
    let Some(delegate) = app.delegate() else {
        return;
    };
    let delegate: &objc2::runtime::AnyObject = delegate.as_ref();
    let class = delegate.class();
    type Reply = extern "C-unwind" fn(
        &objc2::runtime::AnyObject,
        objc2::runtime::Sel,
        &objc2_app_kit::NSApplication,
    ) -> objc2_app_kit::NSApplicationTerminateReply;
    let reply: Reply = should_terminate;
    // SAFETY: the method's types match its encoding ("Q@:@": an unsigned reply,
    // the receiver, the selector and the application), the class is winit's own
    // delegate class, which has no such method to replace, and this runs on the
    // main thread before the event loop asks for it.
    unsafe {
        objc2::ffi::class_addMethod(
            (class as *const objc2::runtime::AnyClass).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<Reply, Imp>(reply),
            c"Q@:@".as_ptr(),
        );
    }
}

/// `applicationShouldTerminate:` (see [`guard_termination`]).
#[cfg(target_os = "macos")]
extern "C-unwind" fn should_terminate(
    _delegate: &objc2::runtime::AnyObject,
    _command: objc2::runtime::Sel,
    app: &objc2_app_kit::NSApplication,
) -> objc2_app_kit::NSApplicationTerminateReply {
    use objc2_app_kit::NSApplicationTerminateReply;
    if !WORK_PENDING.load(Ordering::Relaxed) {
        return NSApplicationTerminateReply::TerminateNow;
    }
    match app.windowWithWindowNumber(WINDOW_NUMBER.load(Ordering::Relaxed)) {
        Some(window) => {
            // The question must be seen: the app may be hidden or behind others,
            // as when quitting from the Dock or logging out.
            app.unhide(None);
            // `activate` needs macOS 14; RAWmakase supports macOS 11.
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
            // The close guard asks, restoring a minimized window to show its question.
            window.performClose(None);
            NSApplicationTerminateReply::TerminateCancel
        }
        None => NSApplicationTerminateReply::TerminateNow,
    }
}

/// Elsewhere quitting already closes the window first.
#[cfg(not(target_os = "macos"))]
pub(crate) fn through_close_guard(_app: &impl winit::raw_window_handle::HasWindowHandle) {}

/// Watches Unix termination signals (`SIGTERM`, `SIGHUP`, `SIGINT`) and wakes
/// the desktop event loop so it runs the normal exit sequence (`on_exit`).
///
/// On non-Unix platforms this is a no-op guard.
pub(crate) struct TerminationWatcher {
    #[cfg(unix)]
    inner: unix_signals::Watcher,
}

impl TerminationWatcher {
    /// Installs signal handlers for the lifetime of this guard and calls `wake`
    /// once when the first termination signal arrives.
    pub(crate) fn install(wake: impl Fn() + Send + 'static) -> Self {
        #[cfg(unix)]
        {
            Self {
                inner: unix_signals::Watcher::install(Box::new(wake)),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = wake;
            Self {}
        }
    }

    /// Restores previous signal handlers and stops the watcher thread, returning
    /// the signal that triggered termination, if any.
    pub(crate) fn stop(&mut self) -> Option<i32> {
        #[cfg(unix)]
        {
            self.inner.stop()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// Whether a termination signal has asked the desktop app to exit.
pub(crate) fn termination_requested() -> bool {
    #[cfg(unix)]
    {
        unix_signals::termination_requested()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(unix)]
mod unix_signals {
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicI32, Ordering},
    };
    use std::thread::{self, JoinHandle};

    /// Signals that request an orderly desktop exit.
    const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];

    /// Non-zero byte written to the self-pipe from the signal handler.
    const WAKE_SIGNAL: u8 = 1;
    /// Byte written to the self-pipe when stopping the watcher cleanly.
    const WAKE_STOP: u8 = 0;

    /// First termination signal received while a watcher is active (`0` when none).
    static TERMINATION_SIGNAL: AtomicI32 = AtomicI32::new(0);
    /// Raw write descriptor of the process-lifetime self-pipe (`-1` until initialized).
    static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
    /// Ensures at most one active watcher owns the signal handlers and pipe reader.
    static ACTIVE_WATCHER: AtomicBool = AtomicBool::new(false);

    /// Process-lifetime self-pipe kept open until exit so the signal handler can
    /// never trigger `SIGPIPE` or write to a reused file descriptor.
    struct SignalPipe {
        read: UnixStream,
        write: UnixStream,
    }

    static SIGNAL_PIPE: OnceLock<Option<SignalPipe>> = OnceLock::new();

    fn signal_pipe() -> Option<&'static SignalPipe> {
        SIGNAL_PIPE
            .get_or_init(|| {
                let (read, write) = UnixStream::pair().ok()?;
                read.set_nonblocking(true).ok()?;
                write.set_nonblocking(true).ok()?;
                Some(SignalPipe { read, write })
            })
            .as_ref()
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe fn errno_ptr() -> *mut libc::c_int {
        // SAFETY: `__errno_location` returns the thread-local `errno` pointer
        // and is async-signal-safe on Linux/Android.
        unsafe { libc::__errno_location() }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "dragonfly"
    ))]
    unsafe fn errno_ptr() -> *mut libc::c_int {
        // SAFETY: `__error` returns the thread-local `errno` pointer and is
        // async-signal-safe on Apple/BSD targets.
        unsafe { libc::__error() }
    }

    #[cfg(any(target_os = "netbsd", target_os = "openbsd"))]
    unsafe fn errno_ptr() -> *mut libc::c_int {
        // SAFETY: `__errno` returns the thread-local `errno` pointer and is
        // async-signal-safe on NetBSD/OpenBSD.
        unsafe { libc::__errno() }
    }

    extern "C" fn on_termination_signal(sig: libc::c_int) {
        if TERMINATION_SIGNAL
            .compare_exchange(0, sig, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            // SAFETY: `_exit` is async-signal-safe; a second termination signal
            // immediately aborts a stalled exit with the conventional 128 + sig
            // status.
            unsafe { libc::_exit(128 + sig) };
        }
        let fd = SIGNAL_WRITE_FD.load(Ordering::Acquire);
        if fd >= 0 {
            let byte = WAKE_SIGNAL;
            // SAFETY: preserving `errno` and issuing a non-blocking 1-byte
            // `write` to the process-lifetime self-pipe are async-signal-safe.
            unsafe {
                let err = errno_ptr();
                let saved = *err;
                let _ = libc::write(fd, (&raw const byte).cast(), 1);
                *err = saved;
            }
        }
    }

    fn write_wake_byte(fd: libc::c_int, byte: u8) {
        if fd < 0 {
            return;
        }
        loop {
            // SAFETY: `fd` is the open non-blocking write end of `SIGNAL_PIPE`.
            let n = unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
            if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
    }

    fn drain_nonblocking(fd: libc::c_int) {
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: `fd` is the open non-blocking read end of `SIGNAL_PIPE`,
            // and `buf` is valid for `buf.len()` bytes.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                continue;
            }
            if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
    }

    /// Releases `ACTIVE_WATCHER` once both the watcher thread has exited and
    /// `Drop` has detached (only when `stop()` was not called).
    struct DetachRelease {
        handoff: Arc<AtomicBool>,
    }

    impl Drop for DetachRelease {
        fn drop(&mut self) {
            if self.handoff.swap(true, Ordering::AcqRel) {
                ACTIVE_WATCHER.store(false, Ordering::Release);
            }
        }
    }

    fn watch_pipe(
        read_fd: libc::c_int,
        stop: Arc<AtomicBool>,
        handoff: Arc<AtomicBool>,
        wake: Box<dyn Fn() + Send>,
    ) {
        let _release = DetachRelease { handoff };
        loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            if TERMINATION_SIGNAL.load(Ordering::Acquire) != 0 {
                wake();
                return;
            }
            let mut descriptor = libc::pollfd {
                fd: read_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `read_fd` belongs to the process-lifetime `SIGNAL_PIPE`
            // and stays open for the lifetime of the process.
            let ready = unsafe { libc::poll(&mut descriptor, 1, -1) };
            if ready < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            if descriptor.revents & libc::POLLIN != 0 {
                drain_nonblocking(read_fd);
            } else if descriptor.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                return;
            }
        }
    }

    pub(super) fn termination_requested() -> bool {
        TERMINATION_SIGNAL.load(Ordering::Acquire) != 0
    }

    pub(super) struct Watcher {
        active: bool,
        previous: Vec<(libc::c_int, libc::sigaction)>,
        stop: Arc<AtomicBool>,
        handoff: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl Watcher {
        fn inactive() -> Self {
            Self {
                active: false,
                previous: Vec::new(),
                stop: Arc::new(AtomicBool::new(true)),
                handoff: Arc::new(AtomicBool::new(false)),
                worker: None,
            }
        }

        pub(super) fn install(wake: Box<dyn Fn() + Send>) -> Self {
            if ACTIVE_WATCHER
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Self::inactive();
            }
            let Some(pipe) = signal_pipe() else {
                ACTIVE_WATCHER.store(false, Ordering::Release);
                return Self::inactive();
            };
            let read_fd = pipe.read.as_raw_fd();
            let write_fd = pipe.write.as_raw_fd();
            drain_nonblocking(read_fd);
            TERMINATION_SIGNAL.store(0, Ordering::Release);
            SIGNAL_WRITE_FD.store(write_fd, Ordering::Release);

            let stop = Arc::new(AtomicBool::new(false));
            let handoff = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop);
            let worker_handoff = Arc::clone(&handoff);
            let Ok(worker) = thread::Builder::new()
                .name("signal-watcher".into())
                .spawn(move || watch_pipe(read_fd, worker_stop, worker_handoff, wake))
            else {
                // Never install handlers without a watcher thread to wake the
                // event loop: default OS signal behavior is safer than a stuck
                // first signal.
                ACTIVE_WATCHER.store(false, Ordering::Release);
                return Self::inactive();
            };

            let mut previous = Vec::with_capacity(SIGNALS.len());
            for sig in SIGNALS {
                // SAFETY: `sigaction` is a C POD struct; querying the existing
                // action with a null new action reads it without side effects.
                let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
                if unsafe { libc::sigaction(sig, std::ptr::null(), &mut current) } != 0 {
                    continue;
                }
                // Respect signals the parent explicitly ignored (e.g. `nohup`
                // setting `SIGHUP` to `SIG_IGN`).
                if (current.sa_flags & libc::SA_SIGINFO) == 0
                    && current.sa_sigaction == libc::SIG_IGN
                {
                    continue;
                }
                let handler: extern "C" fn(libc::c_int) = on_termination_signal;
                // SAFETY: `on_termination_signal` only uses lock-free atomics,
                // `errno` save/restore, non-blocking `write`, and `_exit`.
                // `SA_RESTART` avoids spurious `EINTR` in unrelated threads;
                // because we never block signals via `pthread_sigmask` and
                // `exec` resets caught handlers to `SIG_DFL`, spawned child
                // processes keep unblocked default signal dispositions.
                let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
                action.sa_sigaction = handler as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART;
                unsafe {
                    libc::sigemptyset(&mut action.sa_mask);
                }
                let mut prev: libc::sigaction = unsafe { std::mem::zeroed() };
                if unsafe { libc::sigaction(sig, &action, &mut prev) } == 0 {
                    previous.push((sig, prev));
                }
            }

            Self {
                active: true,
                previous,
                stop,
                handoff,
                worker: Some(worker),
            }
        }

        fn restore_handlers(&mut self) {
            for (sig, prev) in self.previous.drain(..) {
                // SAFETY: `prev` was populated by `libc::sigaction` for `sig`.
                unsafe {
                    libc::sigaction(sig, &prev, std::ptr::null_mut());
                }
            }
        }

        pub(super) fn stop(&mut self) -> Option<i32> {
            if !self.active {
                return None;
            }
            self.active = false;
            self.restore_handlers();
            self.stop.store(true, Ordering::Release);
            write_wake_byte(SIGNAL_WRITE_FD.load(Ordering::Acquire), WAKE_STOP);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
            let sig = TERMINATION_SIGNAL.swap(0, Ordering::AcqRel);
            ACTIVE_WATCHER.store(false, Ordering::Release);
            (sig != 0).then_some(sig)
        }
    }

    impl Drop for Watcher {
        fn drop(&mut self) {
            if !self.active {
                return;
            }
            self.active = false;
            self.restore_handlers();
            TERMINATION_SIGNAL.store(0, Ordering::Release);
            self.stop.store(true, Ordering::Release);
            write_wake_byte(SIGNAL_WRITE_FD.load(Ordering::Acquire), WAKE_STOP);
            // Never join in `Drop` (`docs/shutdown.md` rule 3): release the
            // active slot here only if the watcher thread already exited;
            // otherwise the thread releases it on return.
            if self.handoff.swap(true, Ordering::AcqRel) {
                ACTIVE_WATCHER.store(false, Ordering::Release);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{TerminationWatcher, termination_requested};
    use crate::app::preferences::session::LaunchGuard;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const HELPER_ENV: &str = "RAWMAKASE_QUIT_SIGNAL_HELPER";
    const SESSION_ENV: &str = "RAWMAKASE_QUIT_SIGNAL_SESSION";

    fn spawn_helper(mode: &str, session_file: &std::path::Path) -> std::process::Child {
        let exe = std::env::current_exe().expect("test binary path");
        Command::new(exe)
            .arg("--exact")
            .arg("window_platform::quit::tests::signal_helper")
            .arg("--nocapture")
            .env(HELPER_ENV, mode)
            .env(SESSION_ENV, session_file)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn signal helper")
    }

    fn read_marker(reader: &mut BufReader<std::process::ChildStdout>, expected: &str) {
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).expect("read helper stdout");
            assert!(n > 0, "helper exited before writing {expected:?}");
            if line.trim() == expected {
                return;
            }
        }
    }

    fn wait_exit(child: &mut std::process::Child, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait().expect("try_wait helper") {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("signal helper did not exit within {timeout:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send_signal(pid: u32, sig: libc::c_int) {
        // SAFETY: `pid` is the live child process we just spawned.
        let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
        assert_eq!(rc, 0, "kill({pid}, {sig}) failed");
    }

    /// Child-process entry point for real OS signal tests; inert unless invoked
    /// with `RAWMAKASE_QUIT_SIGNAL_HELPER`.
    #[test]
    fn signal_helper() {
        let Ok(mode) = std::env::var(HELPER_ENV) else {
            return;
        };
        let session_file = PathBuf::from(std::env::var(SESSION_ENV).expect("session path"));
        let mut out = std::io::stdout().lock();

        match mode.as_str() {
            "clean_term" | "clean_hup" | "clean_int" => {
                let expected = match mode.as_str() {
                    "clean_term" => libc::SIGTERM,
                    "clean_hup" => libc::SIGHUP,
                    "clean_int" => libc::SIGINT,
                    _ => unreachable!(),
                };
                // Reset to `SIG_DFL` so the test does not inherit `SIG_IGN`
                // from a backgrounded test runner or daemon environment.
                // SAFETY: `SIG_DFL` is a standard async-signal-safe disposition.
                unsafe {
                    libc::signal(expected, libc::SIG_DFL);
                }
                let (guard, unclean) = LaunchGuard::enter(&session_file);
                assert!(!unclean);
                let guard = guard.expect("launch guard");
                let (tx, rx) = mpsc::channel();
                let mut watcher = TerminationWatcher::install(move || {
                    let _ = tx.send(());
                });
                writeln!(out, "SIGNAL_HELPER:ready").unwrap();
                out.flush().unwrap();

                rx.recv_timeout(Duration::from_secs(5))
                    .expect("watcher should wake on signal");
                assert!(termination_requested());
                guard.mark_clean();
                let sig = watcher.stop();
                assert_eq!(sig, Some(expected));
                assert!(!termination_requested());
            }
            "ignore_hup" => {
                // Simulate `nohup`: parent ignored SIGHUP, while SIGTERM uses
                // its default disposition.
                // SAFETY: `SIG_IGN` and `SIG_DFL` are standard dispositions.
                unsafe {
                    libc::signal(libc::SIGHUP, libc::SIG_IGN);
                    libc::signal(libc::SIGTERM, libc::SIG_DFL);
                }
                let (tx, rx) = mpsc::channel();
                let mut watcher = TerminationWatcher::install(move || {
                    let _ = tx.send(());
                });
                writeln!(out, "SIGNAL_HELPER:ready").unwrap();
                out.flush().unwrap();

                // SIGHUP must not wake the watcher; SIGTERM then does.
                rx.recv_timeout(Duration::from_secs(5))
                    .expect("watcher should wake on SIGTERM");
                let sig = watcher.stop();
                assert_eq!(sig, Some(libc::SIGTERM));
            }
            "double_term" => {
                // SAFETY: `SIG_DFL` is a standard disposition.
                unsafe {
                    libc::signal(libc::SIGTERM, libc::SIG_DFL);
                }
                let (_guard, unclean) = LaunchGuard::enter(&session_file);
                assert!(!unclean);
                let (tx, rx) = mpsc::channel();
                let _watcher = TerminationWatcher::install(move || {
                    let _ = tx.send(());
                });
                writeln!(out, "SIGNAL_HELPER:ready").unwrap();
                out.flush().unwrap();

                rx.recv_timeout(Duration::from_secs(5))
                    .expect("watcher should wake on first SIGTERM");
                writeln!(out, "SIGNAL_HELPER:woke").unwrap();
                out.flush().unwrap();
                // Simulate a stalled shutdown until the second SIGTERM calls `_exit`.
                std::thread::sleep(Duration::from_secs(30));
            }
            "restore_on_stop" => {
                // Ensure `SIGTERM` starts at `SIG_DFL` before installing.
                // SAFETY: `SIG_DFL` is a standard disposition.
                unsafe {
                    libc::signal(libc::SIGTERM, libc::SIG_DFL);
                }
                let mut watcher = TerminationWatcher::install(|| {});
                let sig = watcher.stop();
                assert_eq!(sig, None);
                writeln!(out, "SIGNAL_HELPER:stopped").unwrap();
                out.flush().unwrap();
                std::thread::sleep(Duration::from_secs(30));
            }
            other => panic!("unknown signal helper mode: {other}"),
        }
    }

    #[test]
    fn termination_signals_wake_watcher_and_let_launch_guard_mark_clean() {
        for (mode, sig) in [
            ("clean_term", libc::SIGTERM),
            ("clean_hup", libc::SIGHUP),
            ("clean_int", libc::SIGINT),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let session = dir.path().join("session.json");
            let mut child = spawn_helper(mode, &session);
            let mut reader = BufReader::new(child.stdout.take().unwrap());
            read_marker(&mut reader, "SIGNAL_HELPER:ready");

            send_signal(child.id(), sig);
            let status = wait_exit(&mut child, Duration::from_secs(5));
            assert!(
                status.success(),
                "{mode} should exit cleanly, got {status:?}"
            );

            let (guard, unclean) = LaunchGuard::enter(&session);
            assert!(!unclean, "{mode} must leave session.lock clean");
            guard.unwrap().mark_clean();
        }
    }

    #[test]
    fn ignored_sighup_is_not_overridden_by_termination_watcher() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");
        let mut child = spawn_helper("ignore_hup", &session);
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        read_marker(&mut reader, "SIGNAL_HELPER:ready");

        send_signal(child.id(), libc::SIGHUP);
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            child.try_wait().unwrap().is_none(),
            "ignored SIGHUP must not terminate the process"
        );

        send_signal(child.id(), libc::SIGTERM);
        let status = wait_exit(&mut child, Duration::from_secs(5));
        assert!(status.success(), "SIGTERM should still exit cleanly");
    }

    #[test]
    fn second_termination_signal_exits_immediately_leaving_guard_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");
        let mut child = spawn_helper("double_term", &session);
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        read_marker(&mut reader, "SIGNAL_HELPER:ready");

        send_signal(child.id(), libc::SIGTERM);
        read_marker(&mut reader, "SIGNAL_HELPER:woke");

        send_signal(child.id(), libc::SIGTERM);
        let status = wait_exit(&mut child, Duration::from_secs(5));
        assert_eq!(
            status.code(),
            Some(128 + libc::SIGTERM),
            "second SIGTERM should call _exit(128 + SIGTERM), got {status:?}"
        );

        let (guard, unclean) = LaunchGuard::enter(&session);
        assert!(unclean, "aborted shutdown must keep session.lock dirty");
        guard.unwrap().mark_clean();
    }

    #[test]
    fn stop_restores_previous_signal_handlers() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");
        let mut child = spawn_helper("restore_on_stop", &session);
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        read_marker(&mut reader, "SIGNAL_HELPER:stopped");

        send_signal(child.id(), libc::SIGTERM);
        let status = wait_exit(&mut child, Duration::from_secs(5));
        assert_eq!(
            status.signal(),
            Some(libc::SIGTERM),
            "restored SIG_DFL should terminate by signal, got {status:?}"
        );
    }
}
