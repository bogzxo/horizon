//! Lets the threads that sound depends on come first when the computer is busy.

/// For the thread that an output asks for samples on. It has about 10 ms for each block, and a program that keeps every core at
/// work makes an ordinary thread wait longer than that. Its work takes a small part of a millisecond.
///
/// cpal 0.15 wants to do this on Windows itself, but gives the number of the thread where Windows expects a handle, and doesn't
/// look at the answer. The outputs of macOS already call on a thread like this.
pub(crate) fn first() {
    #[cfg(windows)]
    {
        use thread_priority::{ThreadPriority, WinAPIThreadPriority, set_current_thread_priority};
        _ = set_current_thread_priority(ThreadPriority::Os(WinAPIThreadPriority::TimeCritical.into()));
    }
}

/// For a thread that has the next samples ready long before they are needed. It comes before ordinary ones.
pub(crate) fn early() {
    #[cfg(windows)]
    {
        _ = thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use thread_priority::{ThreadPriority, WinAPIThreadPriority, get_current_thread_priority};

    #[test]
    fn the_thread_of_the_sound_comes_first() {
        let after = std::thread::spawn(|| {
            super::first();
            get_current_thread_priority().unwrap()
        });
        let wanted = ThreadPriority::Os(WinAPIThreadPriority::TimeCritical.into());
        assert_eq!(after.join().unwrap(), wanted);
    }
}
