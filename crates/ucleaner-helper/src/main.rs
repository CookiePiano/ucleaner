//! Cleans system files for UCleaner with administrator rights.
//!
//! It knows a fixed set of tasks and takes neither paths nor commands. It reads
//! nothing from the environment.

use std::io::Write as _;
use std::process::ExitCode;

use ucleaner_core::Places;
use ucleaner_core::admin::{self, Report, Task};

const WRONG_ARGUMENTS: u8 = 2;
const NOT_ROOT: u8 = 3;

fn main() -> ExitCode {
    let arguments: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.into_string().ok())
        .collect();
    let Some(tasks) = arguments.as_deref().and_then(parse) else {
        eprintln!("usage: ucleaner-helper TASK...");
        for task in Task::ALL {
            eprintln!("  {}", task.name());
        }
        return ExitCode::from(WRONG_ARGUMENTS);
    };
    if !rustix::process::geteuid().is_root() {
        eprintln!("ucleaner-helper must run as root");
        return ExitCode::from(NOT_ROOT);
    }
    let places = Places::administrator();
    tell(Report::Ready);
    if tasks.len() <= 1 {
        for task in tasks {
            tell(admin::run(&places, task));
        }
    } else {
        std::thread::scope(|scope| {
            for task in tasks {
                let places = &places;
                scope.spawn(move || tell(admin::run(places, task)));
            }
        });
    }
    ExitCode::SUCCESS
}

/// Accepts a list only if everything in it is known and nothing is there twice.
fn parse(arguments: &[String]) -> Option<Vec<Task>> {
    let mut tasks: Vec<Task> = Vec::new();
    for argument in arguments {
        let task: Task = argument.parse().ok()?;
        if tasks.iter().any(|other| other.item() == task.item()) {
            return None;
        }
        tasks.push(task);
    }
    (!tasks.is_empty()).then_some(tasks)
}

/// The app may be gone already. The work that was approved still gets done.
fn tell(report: Report) {
    if let Ok(line) = serde_json::to_string(&report) {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use ucleaner_core::Retention;

    use super::*;

    fn parsed(arguments: &[&str]) -> Option<Vec<Task>> {
        let arguments: Vec<String> = arguments.iter().map(|&text| text.to_owned()).collect();
        parse(&arguments)
    }

    #[test]
    fn parse_should_accept_known_tasks() {
        assert_eq!(
            parsed(&["apt-cache", "journal-7d"]),
            Some(vec![Task::AptCache, Task::Journal(Retention::SevenDays)]),
            "in the given order"
        );
    }

    #[test]
    fn parse_should_refuse_everything_if_one_argument_is_wrong() {
        for arguments in [
            &[][..],
            &["apt-cache", "/etc/passwd"],
            &["journal-1d", "journal-30d"],
            &["apt-cache", "apt-cache"],
            &["--help"],
        ] {
            assert_eq!(parsed(arguments), None, "{arguments:?}");
        }
    }
}
