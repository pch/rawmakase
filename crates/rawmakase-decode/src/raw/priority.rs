//! Lowering a background thread's scheduling priority, so photo work behind
//! the user's back takes only cores the foreground leaves idle. Linux: ten
//! steps nicer (at most 19), which needs no privilege and applies to the one
//! thread. Windows: below the process's class. macOS keeps the priority,
//! except for a wide pool's threads ([`lower_wide`]).
// The thread-priority calls cross into the platform's C API: each says why it
// is sound.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

/// Lowers the calling thread's priority from now on.
pub(super) fn lower() {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: gettid takes nothing and returns the caller's thread id;
        // getpriority and setpriority read and change only that thread's nice
        // value. errno is reset first so getpriority's -1 result is told from
        // an error.
        unsafe {
            let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
            *libc::__errno_location() = 0;
            let nice = libc::getpriority(libc::PRIO_PROCESS, tid);
            if *libc::__errno_location() == 0 && nice < 19 {
                libc::setpriority(libc::PRIO_PROCESS, tid, (nice + 10).min(19));
            }
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: GetCurrentThread returns a pseudo-handle for the caller,
        // valid for this call, and SetThreadPriority changes only its priority.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
}

/// Lowers the calling thread's priority from now on, for a pool that takes
/// most of the cores: as [`lower`], and on macOS the utility quality of
/// service too. On an M5 Max, a build on 17 such threads cost a Develop drag
/// with Clarity 14-24% of its frames against about 55% at normal priority, and
/// the Library's renders beside it took about as long as with no build. The
/// background quality of service and the lowest pthread priority both gave
/// way less to Develop and built more slowly. On a Mac with efficiency
/// cores, utility threads may be kept on those (#932), which wasn't measured.
pub(super) fn lower_wide() {
    lower();
    #[cfg(target_os = "macos")]
    // SAFETY: changes only the calling thread's quality of service; a refusal
    // leaves it as it was, and is ignored as [`lower`]'s calls are.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}
