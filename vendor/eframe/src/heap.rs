//! Makes the allocator give memory freed after a peak back to the system. The
//! unsafe calls stay here, behind safe functions.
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

/// Gives the heap's free pages back to the system, also those between blocks
/// still in use. It takes some milliseconds and the pages are asked for anew
/// when needed: for moments such as a closed window, not for every frame.
/// `false` where nothing was returned or the allocator has no such call.
pub fn trim_free_memory() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `malloc_trim` takes an integer and no pointers, may run
        // beside other threads (it locks each arena in turn) and touches only
        // free memory.
        unsafe { libc::malloc_trim(0) == 1 }
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};

        /// `HEAP_OPTIMIZE_RESOURCES_INFORMATION`.
        #[repr(C)]
        struct Request {
            version: u32,
            flags: u32,
        }
        let request = Request {
            version: 1,
            flags: 0,
        };
        // SAFETY: no heap is named, which asks it of every heap of the
        // process; the request is read only during the call and has the
        // documented layout and size. The heaps lock themselves and give back
        // only free memory.
        unsafe {
            HeapSetInformation(
                core::ptr::null_mut(),
                HeapOptimizeResources,
                core::ptr::from_ref(&request).cast(),
                size_of::<Request>(),
            ) != 0
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Part of the system's C library (`malloc/malloc.h`).
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut core::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: no zone is named, which asks it of every zone, and a goal of
        // zero means as much as there is. The zones lock themselves and give
        // back only free memory.
        unsafe { malloc_zone_pressure_relief(core::ptr::null_mut(), 0) > 0 }
    }
    #[cfg(not(any(
        all(target_os = "linux", target_env = "gnu"),
        target_os = "windows",
        target_os = "macos"
    )))]
    false
}

#[cfg(test)]
mod tests {
    /// Blocks in use keep their contents.
    #[test]
    fn trimming_leaves_the_memory_in_use_alone() {
        let mut blocks: Vec<Vec<u8>> = (0..2_000).map(|n| vec![n as u8; 16 * 1024]).collect();
        let mut number = 0;
        blocks.retain(|_| {
            number += 1;
            number % 2 == 0
        });
        super::trim_free_memory();
        for (index, block) in blocks.iter().enumerate() {
            assert!(block.iter().all(|byte| *byte == (index * 2 + 1) as u8));
        }
    }

    /// Tests run on threads of their own next to the harness's main thread.
    #[test]
    fn thresholds_are_left_alone_once_other_threads_run() {
        assert!(!super::return_freed_memory());
    }
}
