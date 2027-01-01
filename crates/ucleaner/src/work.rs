//! Runs the slow work outside of the window.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc;
use ucleaner_core::admin::{Cause, Report, Task};
use ucleaner_core::program::Program;
use ucleaner_core::{Item, Places, clean};

/// The user closed the password window.
const DISMISSED: i32 = 126;
/// The password was wrong too often, or nobody could ask for it.
const NOT_AUTHORIZED: i32 = 127;

/// The programs that clean system files after asking for a password.
#[derive(Debug, Clone)]
pub(crate) struct Elevation {
    pub(crate) pkexec: PathBuf,
    pub(crate) helper: PathBuf,
}

impl Default for Elevation {
    fn default() -> Self {
        Self {
            pkexec: PathBuf::from("/usr/bin/pkexec"),
            helper: PathBuf::from("/usr/libexec/ucleaner/ucleaner-helper"),
        }
    }
}

/// The password window of a run, if it is open.
#[derive(Debug, Clone, Default)]
pub(crate) struct Prompt(Arc<Mutex<Question>>);

#[derive(Debug, Default)]
struct Question {
    window: Option<Child>,
    is_cancelled: bool,
}

impl Drop for Question {
    fn drop(&mut self) {
        if let Some(mut window) = self.window.take() {
            let _ = window.kill();
            let _ = window.wait();
        }
    }
}

impl Prompt {
    /// Closes the password window, and nothing is cleaned. Once the password was
    /// accepted the helper belongs to root and finishes its work.
    pub(crate) fn close(&self) {
        let mut question = self.lock();
        question.is_cancelled = true;
        if let Some(window) = &mut question.window {
            let _ = window.kill();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.lock().is_cancelled
    }

    fn lock(&self) -> MutexGuard<'_, Question> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, elevation: &Elevation, tasks: &[Task]) -> Option<ChildStdout> {
        // Whoever closes the app now waits until there is a window to close.
        let mut question = self.lock();
        if question.is_cancelled || !elevation.helper.exists() {
            return None;
        }
        let mut child = Command::new(&elevation.pkexec)
            // Without it a missing password window turns into a question in the terminal.
            .arg("--disable-internal-agent")
            .arg(&elevation.helper)
            .args(tasks.iter().map(|task| task.name()))
            // An unusual shell makes pkexec refuse to work.
            .env_remove("SHELL")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let output = child.stdout.take();
        question.window = Some(child);
        output
    }

    fn accept(&self) -> Option<Child> {
        self.lock().window.take()
    }

    fn exit_code(&self) -> Option<i32> {
        let window = self.lock().window.take();
        window?.wait().ok()?.code()
    }
}

/// What to clean, divided by who may do it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Plan {
    pub(crate) user: Vec<Item>,
    pub(crate) admin: Vec<Task>,
}

/// Why system files were left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// There was no password. The user may try again.
    NoPassword,
    /// A program is missing, so trying again will not help.
    NotInstalled,
}

/// Why an item could not be cleaned completely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// Some files could not be removed.
    Incomplete,
    /// A part of the system did not do what it should.
    System,
}

impl From<Cause> for Trouble {
    fn from(cause: Cause) -> Self {
        match cause {
            Cause::JournalIncomplete | Cause::CrashIncomplete | Cause::SnapIncomplete => {
                Self::Incomplete
            }
            Cause::AptBusy
            | Cause::AptFailed
            | Cause::JournalUnreadable
            | Cause::CrashUnreadable
            | Cause::SnapUnavailable => Self::System,
        }
    }
}

/// What happened in the end.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Outcome {
    /// Disk space that the cleaning has freed.
    pub(crate) bytes: u64,
    /// Everything that is free on the disk now.
    pub(crate) free_space: Option<u64>,
    pub(crate) refusal: Option<Refusal>,
    pub(crate) open_programs: Vec<Program>,
    /// Items that could not be cleaned completely.
    pub(crate) failed: BTreeMap<Item, Trouble>,
    /// Items that finished cleanly in this run.
    pub(crate) succeeded: BTreeSet<Item>,
    pub(crate) is_apt_busy: bool,
    /// Number of files that were taken off the list of recent files.
    pub(crate) recent: usize,
}

impl Outcome {
    /// Adds a second run that did what the first one had to leave.
    pub(crate) fn followed_by(mut self, next: Self) -> Self {
        self.bytes = self.bytes.saturating_add(next.bytes);
        self.free_space = next.free_space;
        self.refusal = next.refusal;
        for item in &next.succeeded {
            self.failed.remove(item);
        }
        self.succeeded.extend(next.succeeded);
        self.failed.extend(next.failed);
        self.is_apt_busy = next.is_apt_busy;
        self
    }

    fn add(&mut self, report: Report) {
        match report {
            Report::Ready => {}
            Report::Ok { item, bytes } => {
                self.bytes = self.bytes.saturating_add(bytes);
                self.succeeded.insert(item);
            }
            Report::Skipped {
                cause: Cause::AptBusy,
                ..
            } => self.is_apt_busy = true,
            Report::Skipped { item, cause } => {
                self.failed.insert(item, cause.into());
            }
            Report::Failed { item, bytes, cause } => {
                eprintln!("cannot clean everything: {cause:?}");
                self.bytes = self.bytes.saturating_add(bytes);
                self.failed.insert(item, cause.into());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Progress {
    /// The question for the password is over and the cleaning of the part that is
    /// allowed begins.
    Started(Plan),
    /// This many percent of the items are done.
    Advanced(u8),
    Finished(Outcome),
}

/// Cleans everything in the plan and asks for the password if it is needed.
/// Closing the prompt before that is answered cancels the whole plan.
///
/// `shortest` is the time that the cleaning takes at least, so that the eye can
/// follow the progress.
pub(crate) fn start(
    places: Places,
    mut plan: Plan,
    elevation: Elevation,
    prompt: Prompt,
    shortest: Duration,
) -> mpsc::UnboundedReceiver<Progress> {
    let (sender, receiver) = mpsc::unbounded();
    std::thread::spawn(move || {
        let mut outcome = Outcome::default();
        let helper = ask(&elevation, &prompt, &plan.admin, &mut outcome);
        if prompt.is_cancelled() {
            return;
        }
        if helper.is_none() {
            plan.admin.clear();
        }
        let all = plan.user.len() + plan.admin.len();
        if all == 0 {
            outcome.free_space = places.free_space();
            let _ = sender.unbounded_send(Progress::Finished(outcome));
            return;
        }
        let start = Instant::now();
        let _ = sender.unbounded_send(Progress::Started(plan.clone()));
        let mut done = 0;
        let mut advance = || {
            done += 1;
            let percent = u8::try_from(done * 100 / all).unwrap_or(100);
            let _ = sender.unbounded_send(Progress::Advanced(percent.min(100)));
        };
        let mut record_user = |item: Item, cleaned: ucleaner_core::Cleaned| {
            outcome.bytes = outcome.bytes.saturating_add(cleaned.bytes);
            outcome.recent = outcome.recent.saturating_add(cleaned.recent);
            outcome.open_programs.extend(cleaned.open_programs);
            if cleaned.failed > 0 {
                outcome.failed.insert(item, Trouble::Incomplete);
            }
            advance();
        };
        if plan.user.len() <= 1 {
            for item in plan.user {
                record_user(item, clean(&places, item));
            }
        } else {
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            std::thread::scope(|scope| {
                for item in plan.user {
                    let places = &places;
                    let done_tx = done_tx.clone();
                    scope.spawn(move || {
                        let _ = done_tx.send((item, clean(places, item)));
                    });
                }
                drop(done_tx);
                for (item, cleaned) in done_rx {
                    record_user(item, cleaned);
                }
            });
            outcome.open_programs.sort_unstable();
            outcome.open_programs.dedup();
        }
        // The helper has worked in the meantime.
        if let Some((reports, mut helper_child)) = helper {
            let mut missing: BTreeSet<Item> = plan.admin.iter().map(|task| task.item()).collect();
            for report in reports {
                let (Report::Ok { item, .. }
                | Report::Skipped { item, .. }
                | Report::Failed { item, .. }) = report
                else {
                    continue;
                };
                if missing.remove(&item) {
                    outcome.add(report);
                    advance();
                }
            }
            let missing = missing.into_iter().map(|item| (item, Trouble::System));
            outcome.failed.extend(missing);
            if let Some(child) = helper_child.as_mut() {
                let _ = child.wait();
            }
        }
        outcome.free_space = places.free_space();
        std::thread::sleep(shortest.saturating_sub(start.elapsed()));
        let _ = sender.unbounded_send(Progress::Finished(outcome));
    });
    receiver
}

/// Waits until the password was accepted or refused. Yields what the helper
/// reports from then on, along with the accepted child process so closing the
/// prompt afterwards cannot kill approved root work.
fn ask(
    elevation: &Elevation,
    prompt: &Prompt,
    tasks: &[Task],
    outcome: &mut Outcome,
) -> Option<(impl Iterator<Item = Report> + use<>, Option<Child>)> {
    if tasks.is_empty() {
        return None;
    }
    let Some(output) = prompt.open(elevation, tasks) else {
        outcome.refusal = Some(Refusal::NotInstalled);
        return None;
    };
    let mut reports = BufReader::new(output)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok());
    if reports.next() == Some(Report::Ready) {
        return Some((reports, prompt.accept()));
    }
    outcome.refusal = Some(match prompt.exit_code() {
        Some(DISMISSED | NOT_AUTHORIZED) | None => Refusal::NoPassword,
        Some(_) => Refusal::NotInstalled,
    });
    None
}

/// Whether the desktop shows animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Motion {
    #[default]
    Full,
    Reduced,
}

impl Motion {
    /// Asks the desktop, which takes a moment.
    pub(crate) fn of_desktop() -> Self {
        Self::answered_by(Path::new("/usr/bin/gsettings"))
    }

    fn answered_by(gsettings: &Path) -> Self {
        let is = |schema: &str, key: &str, value: &[u8]| {
            let answer = Command::new(gsettings)
                .args(["get", schema, key])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output();
            answer.is_ok_and(|output| output.stdout.trim_ascii() == value)
        };
        // The settings of Ubuntu 26.04 only change the second one.
        if is("org.gnome.desktop.interface", "enable-animations", b"false")
            || is(
                "org.gnome.desktop.a11y.interface",
                "reduced-motion",
                b"'reduce'",
            )
        {
            Self::Reduced
        } else {
            Self::Full
        }
    }
}

/// Runs something slow and hands over the result.
pub(crate) fn aside<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> mpsc::UnboundedReceiver<T> {
    let (sender, receiver) = mpsc::unbounded();
    std::thread::spawn(move || sender.unbounded_send(work()));
    receiver
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use iced::futures::StreamExt as _;
    use iced::futures::executor::block_on;
    use tempfile::TempDir;

    use super::*;

    /// Installs a program that behaves like `pkexec`.
    pub(crate) fn fake(folder: &Path, script: &str) -> Elevation {
        let elevation = Elevation {
            pkexec: folder.join("pkexec"),
            helper: folder.join("helper"),
        };
        fs::write(&elevation.pkexec, format!("#!/bin/sh\n{script}\n")).expect("writable");
        fs::set_permissions(&elevation.pkexec, fs::Permissions::from_mode(0o755))
            .expect("own file");
        fs::write(&elevation.helper, "").expect("writable");
        elevation
    }

    fn computer() -> (TempDir, Places) {
        let folder = tempfile::tempdir().expect("temporary folder");
        let preview = folder.path().join("home/.cache/thumbnails/normal/a.png");
        fs::create_dir_all(preview.parent().expect("has a parent")).expect("writable");
        fs::write(preview, vec![1; 9000]).expect("writable");
        let places = Places::below(folder.path());
        (folder, places)
    }

    fn run(places: Places, elevation: Elevation) -> Vec<Progress> {
        let plan = Plan {
            user: vec![Item::Thumbnails],
            admin: vec![Task::AptCache, Task::CrashReports],
        };
        block_on(
            start(places, plan, elevation, Prompt::default(), Duration::ZERO).collect::<Vec<_>>(),
        )
    }

    fn outcome(progress: &[Progress]) -> &Outcome {
        match progress {
            [
                Progress::Started(_),
                steps @ ..,
                Progress::Finished(outcome),
            ] => {
                let percent = steps.iter().map(|step| match step {
                    Progress::Advanced(percent) => *percent,
                    _ => panic!("starts once and finishes once: {progress:?}"),
                });
                assert!(percent.is_sorted(), "never goes back: {progress:?}");
                outcome
            }
            _ => panic!("starts once and finishes once: {progress:?}"),
        }
    }

    #[test]
    fn an_accepted_password_should_clean_both_parts() {
        let (folder, places) = computer();
        let elevation = fake(
            folder.path(),
            r#"[ "$1 $3 $4" = "--disable-internal-agent apt-cache crash-reports" ] || exit 2
            echo '{"status":"ready"}'
            echo '{"status":"ok","item":"apt-cache","bytes":1000000}'
            echo '{"status":"ok","item":"crash-reports","bytes":2000000}'"#,
        );

        let progress = run(places, elevation);

        let outcome = outcome(&progress);
        assert!(outcome.bytes > 3_009_000, "{} has all parts", outcome.bytes);
        assert_eq!(outcome.refusal, None, "nothing was refused");
        assert!(outcome.failed.is_empty(), "nothing failed");
        assert!(outcome.free_space.is_some(), "the disk was asked");
        assert!(
            progress.contains(&Progress::Advanced(100)),
            "every item counts: {progress:?}"
        );
    }

    #[test]
    fn a_dismissed_password_should_still_clean_the_part_of_the_user() {
        for code in [126, 127] {
            let (folder, places) = computer();
            let progress = run(places, fake(folder.path(), &format!("exit {code}")));
            let outcome = outcome(&progress);
            assert_eq!(outcome.refusal, Some(Refusal::NoPassword), "{code}");
            assert!(outcome.bytes >= 9000, "the previews are gone");
            assert!(
                progress.contains(&Progress::Advanced(100)),
                "only counts what it may do: {progress:?}"
            );
        }
    }

    #[test]
    fn without_a_password_only_the_part_of_the_user_should_start() {
        let (folder, places) = computer();
        let progress = run(places.clone(), fake(folder.path(), "exit 126"));
        let own = Plan {
            user: vec![Item::Thumbnails],
            admin: Vec::new(),
        };
        assert_eq!(progress.first(), Some(&Progress::Started(own)), "no more");

        let plan = Plan {
            user: Vec::new(),
            admin: vec![Task::AptCache],
        };
        let long = Duration::from_secs(60);
        let elevation = fake(folder.path(), "exit 126");
        let progress = start(places, plan, elevation, Prompt::default(), long);
        let progress = block_on(progress.collect::<Vec<_>>());
        assert!(
            matches!(&progress[..], [Progress::Finished(_)]),
            "there is nothing to watch: {progress:?}"
        );
    }

    #[test]
    fn reports_that_nobody_asked_for_should_not_count() {
        let (folder, places) = computer();
        let elevation = fake(
            folder.path(),
            r#"echo '{"status":"ready"}'
            echo '{"status":"ok","item":"apt-cache","bytes":1000000}'
            echo '{"status":"ok","item":"apt-cache","bytes":1000000}'
            echo '{"status":"ok","item":"snap-revisions","bytes":1000000}'
            echo '{"status":"ok","item":"crash-reports","bytes":1000000}'"#,
        );

        let progress = run(places, elevation);

        let bytes = outcome(&progress).bytes;
        assert!((2_009_000..2_100_000).contains(&bytes), "{bytes}");
    }

    #[test]
    fn a_missing_helper_should_not_ask_for_a_password() {
        let (folder, places) = computer();
        let elevation = fake(folder.path(), "echo '{\"status\":\"ready\"}'");
        fs::remove_file(&elevation.helper).expect("own file");

        let progress = run(places, elevation);

        let outcome = outcome(&progress);
        assert_eq!(outcome.refusal, Some(Refusal::NotInstalled), "no retry");
        assert!(outcome.bytes >= 9000, "the previews are gone");
    }

    #[test]
    fn a_helper_that_stops_early_should_count_as_failure() {
        let (folder, places) = computer();
        let elevation = fake(
            folder.path(),
            r#"echo '{"status":"ready"}'
            echo '{"status":"skipped","item":"apt-cache","cause":"apt-busy"}'"#,
        );

        let progress = run(places, elevation);

        let outcome = outcome(&progress);
        assert!(outcome.is_apt_busy, "the reason is known");
        assert_eq!(
            outcome.failed,
            BTreeMap::from([(Item::CrashReports, Trouble::System)]),
            "there was no word about the reports"
        );
    }

    #[test]
    fn closing_the_prompt_should_cancel_everything() {
        let (folder, places) = computer();
        let preview = folder.path().join("home/.cache/thumbnails/normal/a.png");
        let elevation = fake(folder.path(), "exec sleep 60");
        let prompt = Prompt::default();
        let plan = Plan {
            user: vec![Item::Thumbnails],
            admin: vec![Task::AptCache],
        };
        let start_time = Instant::now();
        let progress = start(places, plan, elevation, prompt.clone(), Duration::ZERO);
        while prompt.lock().window.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }

        prompt.close();

        let progress = block_on(progress.collect::<Vec<_>>());
        assert_eq!(progress, [], "the cleaning never began");
        assert!(preview.exists(), "the part of the user is untouched too");
        assert!(start_time.elapsed() < Duration::from_secs(30), "no waiting");
    }

    #[test]
    fn either_switch_of_the_desktop_should_stop_the_animations() {
        for (animations, reduced, expected) in [
            ("true", "'no-preference'", Motion::Full),
            ("false", "'no-preference'", Motion::Reduced),
            ("true", "'reduce'", Motion::Reduced),
            // Older versions of GNOME do not know the second one.
            ("true", "", Motion::Full),
            ("false", "", Motion::Reduced),
        ] {
            let folder = tempfile::tempdir().expect("temporary folder");
            let script = format!(
                r#"case "$*" in
                    "get org.gnome.desktop.interface enable-animations") echo "{animations}";;
                    "get org.gnome.desktop.a11y.interface reduced-motion") echo "{reduced}";;
                esac"#
            );
            let gsettings = fake(folder.path(), &script).pkexec;
            assert_eq!(
                Motion::answered_by(&gsettings),
                expected,
                "{animations}, {reduced}"
            );
        }
    }

    #[test]
    fn a_prompt_that_was_closed_early_should_never_open() {
        let (folder, places) = computer();
        let asked = folder.path().join("asked");
        let elevation = fake(folder.path(), &format!("touch '{}'", asked.display()));
        let prompt = Prompt::default();
        prompt.close();
        let plan = Plan {
            user: vec![Item::Thumbnails],
            admin: vec![Task::AptCache],
        };

        let progress = start(places, plan, elevation, prompt, Duration::ZERO);

        assert_eq!(block_on(progress.collect::<Vec<_>>()), [], "no cleaning");
        assert!(!asked.exists(), "no question");
    }

    #[test]
    fn closing_prompt_after_ready_should_not_kill_helper() {
        let (folder, places) = computer();
        let finished = folder.path().join("finished");
        let elevation = fake(
            folder.path(),
            &format!(
                r#"echo '{{"status":"ready"}}'
                sleep 0.15
                touch '{}'
                echo '{{"status":"ok","item":"apt-cache","bytes":1000000}}'"#,
                finished.display()
            ),
        );
        let prompt = Prompt::default();
        let plan = Plan {
            user: Vec::new(),
            admin: vec![Task::AptCache],
        };
        let mut stream = start(places, plan, elevation, prompt.clone(), Duration::ZERO);
        let first = block_on(stream.next());
        assert!(
            matches!(first, Some(Progress::Started(_))),
            "password already accepted: {first:?}"
        );

        prompt.close();

        let rest: Vec<_> = block_on(stream.collect());
        assert!(
            finished.exists(),
            "helper finishes its approved work even after prompt.close()"
        );
        assert!(
            rest.iter()
                .any(|step| matches!(step, Progress::Finished(o) if o.bytes == 1_000_000)),
            "finished cleanly: {rest:?}"
        );
    }

    #[test]
    fn retry_success_should_clear_earlier_failure_of_same_item() {
        let mut earlier = Outcome {
            bytes: 100,
            refusal: Some(Refusal::NoPassword),
            failed: BTreeMap::from([(Item::CrashReports, Trouble::Incomplete)]),
            ..Outcome::default()
        };
        let mut next = Outcome::default();
        next.add(Report::Ok {
            item: Item::CrashReports,
            bytes: 500,
        });
        earlier = earlier.followed_by(next);

        assert_eq!(earlier.bytes, 600, "bytes add up");
        assert!(
            !earlier.failed.contains_key(&Item::CrashReports),
            "a retry that cleaned all crash reports clears the earlier failure"
        );
    }

    #[test]
    fn parallel_user_cleaning_should_clean_all_items_and_sort_open_programs() {
        use std::os::unix::fs::MetadataExt as _;

        let folder = tempfile::tempdir().expect("temporary folder");
        let places = Places::below(folder.path());
        let home = folder.path().join("home");
        for path in [
            ".cache/thumbnails/normal/a.png",
            ".local/share/Trash/files/old.txt",
            ".cache/google-chrome/Default/Cache/data",
            ".config/discord/Cache/data",
        ] {
            let full = home.join(path);
            fs::create_dir_all(full.parent().expect("has a parent")).expect("writable");
            fs::write(full, vec![1; 9000]).expect("writable");
        }
        let me = fs::metadata(folder.path()).expect("exists").uid();
        for (pid, comm) in [(10, "chrome"), (11, "discord")] {
            let proc_dir = folder.path().join("root/proc").join(pid.to_string());
            fs::create_dir_all(&proc_dir).expect("writable");
            fs::write(proc_dir.join("status"), format!("Uid:\t{me}\t{me}\n")).expect("writable");
            fs::write(proc_dir.join("comm"), format!("{comm}\n")).expect("writable");
        }
        let plan = Plan {
            user: vec![
                Item::AppCache,
                Item::BrowserCache,
                Item::Trash,
                Item::Thumbnails,
            ],
            admin: Vec::new(),
        };

        let progress = block_on(
            start(
                places,
                plan,
                Elevation::default(),
                Prompt::default(),
                Duration::ZERO,
            )
            .collect::<Vec<_>>(),
        );
        let outcome = outcome(&progress);
        assert!(outcome.bytes >= 18_000, "trash and thumbnails cleaned");
        assert!(outcome.failed.is_empty(), "nothing failed");
        assert_eq!(
            outcome.open_programs,
            [Program::Chrome, Program::Discord],
            "open programs keep deterministic Program::ALL order"
        );
    }
}
