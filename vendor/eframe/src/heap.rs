//! Makes glibc give memory freed after a peak back to the system. The unsafe
//! call stays here, behind a safe function.
#![allow(unsafe_code)]

/// Larger blocks (decoded pictures, a track's sound) are mapped on their own
/// and returned the moment they are freed. A frame's own lists stay below it:
/// mapped anew they would cost page faults on every frame.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const OWN_MAPPING: core::ffi::c_int = 4 * 1024 * 1024;

/// Free memory an arena may keep at its end: more than a frame uses, so the
/// heap does not shrink and grow again with each one.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const KEPT_FREE: core::ffi::c_int = 8 * 1024 * 1024;

/// Fixes glibc's two thresholds for returning freed memory.
///
/// Left alone, glibc raises them (to 32 and 64 MiB) as large blocks are freed,
/// and each thread's arena then keeps its largest peak for good. Setting them
/// turns that growth off.
///
/// Call it first thing in `main`: it changes nothing and returns `false` once
/// the process has other threads, or where the allocator is not glibc's.
pub fn return_freed_memory() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let alone = std::fs::read_dir("/proc/self/task").is_ok_and(|tasks| tasks.count() == 1);
        if !alone {
            return false;
        }
        // SAFETY: `mallopt` takes two integers and no pointers. It must not run
        // while another thread allocates, and this thread is the only one.
        unsafe {
            libc::mallopt(libc::M_MMAP_THRESHOLD, OWN_MAPPING) == 1
                && libc::mallopt(libc::M_TRIM_THRESHOLD, KEPT_FREE) == 1
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    false
}

#[cfg(test)]
mod tests {
    /// Tests run on threads of their own next to the harness's main thread.
    #[test]
    fn thresholds_are_left_alone_once_other_threads_run() {
        assert!(!super::return_freed_memory());
    }
}
