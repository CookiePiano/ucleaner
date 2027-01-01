//! What the main screen says and offers in each state.

use ucleaner_core::program::Program;
use ucleaner_core::{Item, ProgramCache, Scan};

use crate::app::{App, Message, Phase, Run};
use crate::i18n::{Amount, amount, size, with};
use crate::progress::Goal;
use crate::style::{Tone, Weight};
use crate::work::{Outcome, Plan, Refusal, Trouble};

/// Less space than this is not worth closing a program.
const WORTH_CLOSING: u64 = 1_000_000;

/// The main screen: one number, one sentence, one button.
#[derive(Debug, Clone)]
pub(crate) struct Page {
    pub(crate) amount: Option<Amount>,
    pub(crate) sentence: &'static str,
    pub(crate) tone: Tone,
    pub(crate) action: Action,
    /// A second, quieter way to go on.
    pub(crate) link: Option<(&'static str, Message)>,
    /// Small lines at the bottom.
    pub(crate) notes: Vec<(Tone, String)>,
    /// Nothing reacts while the question for the password is open.
    pub(crate) is_locked: bool,
}

/// What is in the middle of the screen.
#[derive(Debug, Clone)]
pub(crate) enum Action {
    Press(Weight, &'static str, Message),
    Wait(Goal),
}

/// What a cleaning is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject {
    Space(u64),
    /// Clearing the list of recent files frees no space, so the files count.
    RecentFiles(usize),
    Nothing,
}

impl Subject {
    fn of_plan(app: &App, scan: &Scan, plan: &Plan) -> Self {
        match app.bytes(scan, plan) {
            0 if plan.user.contains(&Item::RecentFiles) => Self::RecentFiles(scan.recent),
            0 => Self::Nothing,
            bytes => Self::Space(bytes),
        }
    }

    const fn of_outcome(outcome: &Outcome) -> Self {
        match (outcome.bytes, outcome.recent) {
            (0, 0) => Self::Nothing,
            (0, files) => Self::RecentFiles(files),
            (bytes, _) => Self::Space(bytes),
        }
    }
}

impl Page {
    /// What the main button does, and the key for it.
    pub(crate) fn press(&self) -> Option<Message> {
        match &self.action {
            Action::Press(_, _, message) if !self.is_locked => Some(message.clone()),
            Action::Press(..) | Action::Wait(_) => None,
        }
    }
}

impl App {
    /// The main screen, or nothing for the moment of a usual scan.
    pub(crate) fn page(&self) -> Option<Page> {
        Some(match &self.phase {
            Phase::Scanning { is_slow: false } => return None,
            Phase::Scanning { is_slow: true } => self.scanning(),
            Phase::Ready(scan) => self.ready(scan),
            Phase::Cleaning(run) if run.has_started => self.cleaning(run),
            Phase::Cleaning(run) => Page {
                is_locked: true,
                ..match &run.earlier {
                    Some(outcome) => self.done(&run.scan, outcome),
                    None => self.ready(&run.scan),
                }
            },
            Phase::Done { scan, outcome } => self.done(scan, outcome),
        })
    }

    fn scanning(&self) -> Page {
        let strings = self.strings();
        Page {
            amount: None,
            sentence: strings.scanning,
            tone: Tone::Quiet,
            action: Action::Wait(Goal::Unknown),
            link: None,
            notes: vec![(Tone::Quiet, strings.scanning_note.to_owned())],
            is_locked: false,
        }
    }

    fn ready(&self, scan: &Scan) -> Page {
        let strings = self.strings();
        let plan = self.plan(scan);
        let subject = Subject::of_plan(self, scan, &plan);
        let mut notes: Vec<_> = self.warning(&plan).into_iter().collect();
        notes.extend(
            self.is_unsaved
                .then(|| (Tone::Loud, strings.unsaved.to_owned())),
        );
        notes.extend(self.open_programs(scan));
        if notes.is_empty() {
            notes.push(match self.switched_off(scan) {
                count @ 1.. if subject == Subject::Nothing => {
                    (Tone::Quiet, strings.switched_off(count))
                }
                _ => (Tone::Quiet, strings.safe.to_owned()),
            });
        }
        let clean = Action::Press(Weight::Main, strings.clean, Message::Clean);
        let (sentence, action) = match subject {
            Subject::Space(_) => (strings.ready, clean),
            Subject::RecentFiles(_) => (strings.ready_recent, clean),
            Subject::Nothing => (
                strings.nothing,
                Action::Press(Weight::Plain, strings.scan_again, Message::ScanAgain),
            ),
        };
        Page {
            amount: Some(self.amount(subject)),
            sentence,
            tone: Tone::Quiet,
            action,
            link: Some((strings.choose, Message::OpenList)),
            notes,
            is_locked: false,
        }
    }

    fn cleaning(&self, run: &Run) -> Page {
        let strings = self.strings();
        let safe = || (Tone::Quiet, strings.safe.to_owned());
        Page {
            amount: Some(self.amount(Subject::of_plan(self, &run.scan, &run.plan))),
            sentence: strings.cleaning,
            tone: Tone::Quiet,
            action: Action::Wait(Goal::Percent(run.percent)),
            link: None,
            notes: vec![self.warning(&run.plan).unwrap_or_else(safe)],
            is_locked: false,
        }
    }

    fn done(&self, scan: &Scan, outcome: &Outcome) -> Page {
        let strings = self.strings();
        let subject = Subject::of_outcome(outcome);
        let (sentence, tone) = match subject {
            Subject::Space(_) => (strings.done, Tone::Loud),
            Subject::RecentFiles(_) => (strings.done_recent, Tone::Loud),
            Subject::Nothing => (strings.done_nothing, Tone::Quiet),
        };
        let mut notes = self.remarks(scan, outcome);
        let (action, link) = if outcome.refusal == Some(Refusal::NoPassword) {
            notes.extend(self.warning(&self.admin_plan(scan)));
            let label = match subject {
                Subject::Nothing => strings.clean,
                Subject::Space(_) | Subject::RecentFiles(_) => strings.finish,
            };
            (
                Action::Press(Weight::Main, label, Message::Retry),
                (strings.close, Message::Leave),
            )
        } else {
            (
                Action::Press(Weight::Plain, strings.close, Message::Leave),
                (strings.scan_again, Message::ScanAgain),
            )
        };
        Page {
            amount: Some(self.amount(subject)),
            sentence,
            tone,
            action,
            link: Some(link),
            notes,
            is_locked: false,
        }
    }

    fn amount(&self, subject: Subject) -> Amount {
        match subject {
            Subject::Space(bytes) => amount(bytes),
            Subject::RecentFiles(files) => self.strings().count(files),
            Subject::Nothing => amount(0),
        }
    }

    /// Names what cannot be restored afterwards.
    fn warning(&self, plan: &Plan) -> Option<(Tone, String)> {
        let strings = self.strings();
        let has_trash = plan.user.contains(&Item::Trash);
        let has_snap = plan
            .admin
            .iter()
            .any(|task| task.item() == Item::SnapRevisions);
        let warning = match (has_trash, has_snap) {
            (true, true) => strings.both_warning,
            (true, false) => strings.trash_warning,
            (false, true) => strings.snap_warning,
            (false, false) => return None,
        };
        Some((Tone::Loud, warning.to_owned()))
    }

    /// Tells how much more would be possible without open programs.
    fn open_programs(&self, scan: &Scan) -> Option<(Tone, String)> {
        let selected = scan
            .programs
            .iter()
            .filter(|cache| self.settings.includes(cache.program.item()));
        let (programs, bytes) = worth_closing(selected)?;
        Some((Tone::Quiet, self.strings().close_programs(&programs, bytes)))
    }

    /// Number of items that the user could switch on.
    fn switched_off(&self, scan: &Scan) -> usize {
        Item::ALL
            .into_iter()
            .filter(|item| is_known(*item, scan) && !self.settings.includes(*item))
            .count()
    }

    /// Everything that was not cleaned, and why.
    fn remarks(&self, scan: &Scan, outcome: &Outcome) -> Vec<(Tone, String)> {
        let strings = self.strings();
        let left = || size(self.bytes(scan, &self.admin_plan(scan)));
        let mut remarks = Vec::new();
        match outcome.refusal {
            Some(Refusal::NoPassword) => remarks.push(with(strings.no_password, &left())),
            Some(Refusal::NotInstalled) => remarks.push(with(strings.not_installed, &left())),
            None => {}
        }
        if outcome.is_apt_busy {
            remarks.push(strings.apt_busy.to_owned());
        }
        for (trouble, reason) in [
            (Trouble::Incomplete, strings.incomplete),
            (Trouble::System, strings.system_error),
        ] {
            let names: Vec<&str> = outcome
                .failed
                .iter()
                .filter(|(_, why)| **why == trouble)
                .map(|(item, _)| strings.item(*item))
                .collect();
            if !names.is_empty() {
                remarks.push(with(reason, &names.join(", ")));
            }
        }
        let has_trouble = !remarks.is_empty();
        let mut remarks: Vec<_> = remarks
            .into_iter()
            .map(|remark| (Tone::Loud, remark))
            .collect();
        if !outcome.open_programs.is_empty() {
            let remark = strings.open_programs(&outcome.open_programs);
            remarks.push((Tone::Quiet, remark));
        }
        if let Some(bytes) = outcome.free_space.filter(|_| !has_trouble) {
            remarks.push((Tone::Quiet, with(strings.free_space, &size(bytes))));
        }
        remarks
    }
}

/// Open programs and the size of their caches, if that is worth a word.
pub(crate) fn worth_closing<'a>(
    caches: impl Iterator<Item = &'a ProgramCache>,
) -> Option<(Vec<Program>, u64)> {
    let open: Vec<_> = caches.filter(|cache| cache.is_running).collect();
    let bytes: u64 = open.iter().map(|cache| cache.bytes).sum();
    (bytes >= WORTH_CLOSING).then(|| (open.iter().map(|cache| cache.program).collect(), bytes))
}

/// Whether this computer has the optional item at all.
pub(crate) fn is_known(item: Item, scan: &Scan) -> bool {
    match item {
        Item::AppCache => scan.programs_of(item).next().is_some(),
        Item::SnapRevisions => scan.snap.is_some(),
        _ => item.is_optional(),
    }
}
