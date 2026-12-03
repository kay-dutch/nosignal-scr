//! Make the simulation yield to everything else on the machine.

/// Drop the calling thread to a low scheduling priority.
///
/// On macOS this is the Utility QoS class (Background throttles timers too
/// hard for smooth animation); on Windows `THREAD_PRIORITY_LOWEST`; on
/// other Unix a nice value of 10 for the thread.
pub fn lower_thread_priority() {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: plain libc call on the current thread with a valid QoS
        // class constant and a zero relative priority.
        unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
        };
        // SAFETY: GetCurrentThread returns a pseudo-handle that is always
        // valid for the calling thread.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // SAFETY: setpriority on the calling thread's id; on Linux the nice
        // value applies per thread.
        unsafe {
            let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
            libc::setpriority(libc::PRIO_PROCESS, tid, 10);
        }
    }
}

/// Lower the whole process's scheduling class where the platform has one.
pub fn lower_process_priority() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass,
        };
        // SAFETY: GetCurrentProcess returns a pseudo-handle valid for the
        // calling process.
        unsafe {
            SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
        }
    }
}
