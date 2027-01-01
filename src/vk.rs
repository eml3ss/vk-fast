//! The VK client of the core, and what the desktop shows of its data.

pub(crate) use vk_fast_core::vk::*;

pub(crate) mod release_info;

#[cfg(test)]
mod tests {
    /// The core's `cfg(test)` is off here: without its `testing` feature these
    /// tests would reach VK, the system keyring and the user's folders.
    #[test]
    fn the_core_knows_it_is_under_test() {
        const { assert!(vk_fast_core::TESTING) };
    }
}
