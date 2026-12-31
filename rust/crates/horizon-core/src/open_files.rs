//! How many files the program may have open.

/// What a Mac allows at most, whatever the system says when it is asked.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const ENOUGH: u64 = 10_240;

/// Has the system allow more open files than it does by default. A program started from the Finder gets 256, for sockets, pipes and
/// watched folders as well, and a large scene needs more than that for its models. To be called once, before anything is opened.
///
/// Programs that this one starts inherit it. On Windows there is no such limit.
pub fn allow_many_open_files() {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let limit = getrlimit(Resource::Nofile);
        let wanted = limit.maximum.map_or(ENOUGH, |most| most.min(ENOUGH));
        // Without a limit there is nothing to raise.
        if limit.current.is_none_or(|now| now >= wanted) {
            return;
        }
        if let Err(why) = setrlimit(Resource::Nofile, Rlimit { current: Some(wanted), maximum: limit.maximum }) {
            crate::log_warning!("The limit of open files stays at {}: {why}", limit.current.unwrap_or_default());
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

    /// In a program of its own, since the limit counts for all tests.
    #[test]
    fn a_program_with_a_low_limit_can_open_many_files_afterwards() {
        const CHILD: &str = "HORIZON_TEST_OPEN_FILES";
        if std::env::var_os(CHILD).is_none() {
            let name = "open_files::tests::a_program_with_a_low_limit_can_open_many_files_afterwards";
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            let run = child.args([name, "--exact", "--nocapture"]).env(CHILD, "1").output().unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&run.stderr));
            return;
        }
        let maximum = getrlimit(Resource::Nofile).maximum;
        setrlimit(Resource::Nofile, Rlimit { current: Some(64), maximum }).unwrap();
        let open = || (0..300).map(|_| std::fs::File::open("/dev/null")).collect::<Result<Vec<_>, _>>();
        assert!(open().is_err());
        super::allow_many_open_files();
        assert_eq!(open().unwrap().len(), 300);
        // A higher one stays.
        let now = getrlimit(Resource::Nofile).current;
        super::allow_many_open_files();
        assert_eq!(getrlimit(Resource::Nofile).current, now);
    }
}
