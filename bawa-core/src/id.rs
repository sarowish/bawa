//! The source of every kind of in-process id.

use std::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};

/// The next id to issue. Every kind of id takes its values from here, so no
/// value is ever issued twice in a process.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Returns a value no earlier call in this process returned.
///
/// # Panics
///
/// If every value was issued. At a billion ids a second, that takes over
/// 500 years.
pub(crate) fn next() -> NonZeroU64 {
    next_from(&NEXT)
}

fn next_from(counter: &AtomicU64) -> NonZeroU64 {
    // The counter isn't changed when there's no next value, so it keeps
    // failing instead of wrapping around and issuing values again.
    let id = counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("ran out of ids");

    NonZeroU64::new(id).expect("ids start at 1")
}

#[cfg(test)]
mod tests {
    use super::next_from;
    use std::{
        panic,
        sync::atomic::{AtomicU64, Ordering},
    };

    #[test]
    fn running_out_of_ids_keeps_failing() {
        let counter = AtomicU64::new(u64::MAX - 1);

        assert_eq!(next_from(&counter).get(), u64::MAX - 1);

        for _ in 0..2 {
            assert!(panic::catch_unwind(|| next_from(&counter)).is_err());
            assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        }
    }
}
