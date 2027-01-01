//! State of the window and everything that changes it.

use std::mem::{Discriminant, discriminant};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use iced::keyboard::key::{Code, Named, Physical};
use iced::keyboard::{self, Key};
use iced::theme::Mode;
use iced::{Subscription, Task, Theme, system, window};
use ucleaner_core::{Item, Places, Retention, Scan, scan};

use crate::i18n::{Language, Strings};
use crate::progress;
use crate::settings::{Appearance, Settings};
use crate::style;
use crate::work::{self, Elevation, Motion, Outcome, Plan, Progress, Prompt, Refusal};

/// A press that follows a new screen sooner was meant for the last one. It may
/// be the second half of a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// A scan that is over sooner gets no message, because it would only flicker.
const SHORT_SCAN: Duration = Duration::from_millis(200);
/// A second scan takes at least this long, so that it does not go unnoticed.
const SECOND_SCAN: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Scanned(Scan),
    ScanTakesLong(u64),
    SystemMode(Mode),
    MotionKnown(Motion),
    ScanAgain,
    OpenList,
    Show(Option<Panel>),
    Choose(Item, bool),
    Keep(Retention),
    Speak(Language),
    Look(Appearance),
    Clean,
    Retry,
    Progress(Progress),
    /// The key for the main button.
    Confirm,
    /// The way back from a panel or the list.
    Dismiss,
    /// The button that closes the window.
    Leave,
    Close,
}

impl Message {
    /// Whether it changes something, so that it must not happen by accident.
    const fn is_press(&self) -> bool {
        match self {
            Self::ScanAgain
            | Self::OpenList
            | Self::Show(_)
            | Self::Choose(..)
            | Self::Keep(_)
            | Self::Speak(_)
            | Self::Look(_)
            | Self::Clean
            | Self::Retry
            | Self::Confirm
            | Self::Leave => true,
            Self::Scanned(_)
            | Self::ScanTakesLong(_)
            | Self::SystemMode(_)
            | Self::MotionKnown(_)
            | Self::Progress(_)
            | Self::Dismiss
            | Self::Close => false,
        }
    }
}

/// What can be open above the main screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Panel {
    Settings,
    About,
}

/// What the window shows.
#[derive(Debug)]
pub(crate) enum Phase {
    Scanning { is_slow: bool },
    Ready(Scan),
    Cleaning(Run),
    Done { scan: Scan, outcome: Outcome },
}

/// One cleaning.
#[derive(Debug)]
pub(crate) struct Run {
    pub(crate) scan: Scan,
    pub(crate) plan: Plan,
    /// Whether the password question is over.
    pub(crate) has_started: bool,
    /// How much of the plan is done.
    pub(crate) percent: u8,
    /// Result of the first run if this one cleans the rest.
    pub(crate) earlier: Option<Outcome>,
}

#[derive(Debug)]
pub(crate) struct App {
    pub(crate) settings: Settings,
    pub(crate) phase: Phase,
    pub(crate) motion: Motion,
    pub(crate) panel: Option<Panel>,
    pub(crate) is_list_open: bool,
    /// Whether the last choice is lost when the window closes.
    pub(crate) is_unsaved: bool,
    /// When something else came into view.
    last_change: Instant,
    scan_id: u64,
    system: Mode,
    file: Option<PathBuf>,
    places: Places,
    elevation: Elevation,
    prompt: Prompt,
}

impl App {
    /// Starts on the real computer.
    pub(crate) fn start() -> (Self, Task<Message>) {
        let file = Settings::file();
        let settings = file.as_deref().map(Settings::load).unwrap_or_default();
        let (app, scan) = Self::new(settings, file, Places::user(), Elevation::default());
        let task = Task::batch([
            scan,
            system::theme().map(Message::SystemMode),
            Task::stream(work::aside(Motion::of_desktop)).map(Message::MotionKnown),
        ]);
        (app, task)
    }

    pub(crate) fn new(
        settings: Settings,
        file: Option<PathBuf>,
        places: Places,
        elevation: Elevation,
    ) -> (Self, Task<Message>) {
        let mut app = Self {
            settings,
            phase: Phase::Scanning { is_slow: false },
            motion: Motion::default(),
            panel: None,
            is_list_open: false,
            is_unsaved: false,
            last_change: Instant::now(),
            scan_id: 0,
            system: Mode::None,
            file,
            places,
            elevation,
            prompt: Prompt::default(),
        };
        let task = app.scan(Duration::ZERO);
        (app, task)
    }

    pub(crate) fn language(&self) -> Language {
        self.settings.language.unwrap_or_else(Language::of_system)
    }

    pub(crate) fn strings(&self) -> &'static Strings {
        self.language().strings()
    }

    pub(crate) fn theme(&self) -> Theme {
        style::theme(match self.settings.appearance {
            Appearance::System => self.system,
            Appearance::Light => Mode::Light,
            Appearance::Dark => Mode::Dark,
        })
    }

    #[expect(
        clippy::unused_self,
        reason = "iced calls it with the state of the app"
    )]
    pub(crate) fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            window::close_requests().map(|_| Message::Close),
            system::theme_changes().map(Message::SystemMode),
            keyboard::listen().filter_map(shortcut),
        ])
    }

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        if message.is_press() && self.last_change.elapsed() < DOUBLE_CLICK {
            return Task::none();
        }
        let before = self.view_id();
        let task = self.react(message);
        if self.view_id() != before {
            self.last_change = Instant::now();
        }
        task
    }

    /// Tells screens apart that have different things to press.
    fn view_id(&self) -> (Discriminant<Phase>, Option<Panel>, bool) {
        (discriminant(&self.phase), self.panel, self.is_list_open)
    }

    fn react(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Scanned(scan) if !matches!(self.phase, Phase::Cleaning(_)) => {
                self.phase = Phase::Ready(scan);
            }
            Message::ScanTakesLong(id) if id == self.scan_id => {
                if let Phase::Scanning { is_slow } = &mut self.phase {
                    *is_slow = true;
                }
            }
            Message::SystemMode(mode) => self.system = mode,
            Message::MotionKnown(motion) => self.motion = motion,
            Message::ScanAgain if matches!(self.phase, Phase::Ready(_) | Phase::Done { .. }) => {
                return self.scan(match self.motion {
                    Motion::Full => SECOND_SCAN,
                    Motion::Reduced => Duration::ZERO,
                });
            }
            Message::OpenList => self.is_list_open = matches!(self.phase, Phase::Ready(_)),
            Message::Show(panel) => self.panel = panel,
            Message::Choose(item, is_on) if matches!(self.phase, Phase::Ready(_)) => {
                self.change(|settings| {
                    if is_on {
                        settings.chosen.insert(item);
                    } else {
                        settings.chosen.remove(&item);
                    }
                });
            }
            Message::Keep(retention) if matches!(self.phase, Phase::Ready(_)) => {
                self.change(|settings| settings.retention = retention);
            }
            Message::Speak(language) => {
                self.change(|settings| settings.language = Some(language));
            }
            Message::Look(appearance) => {
                self.change(|settings| settings.appearance = appearance);
            }
            Message::Clean => return self.clean(),
            Message::Retry => return self.retry(),
            Message::Progress(progress) => self.follow(progress),
            Message::Confirm | Message::Dismiss if self.panel.is_some() => self.panel = None,
            // The list has no main button.
            Message::Confirm if self.is_list_open => {}
            Message::Confirm => {
                if let Some(message) = self.page().and_then(|page| page.press()) {
                    return self.react(message);
                }
            }
            Message::Dismiss => self.is_list_open = false,
            Message::Leave | Message::Close => {
                self.prompt.close();
                return iced::exit();
            }
            // Nothing may change any more once the cleaning has begun.
            Message::Scanned(_)
            | Message::ScanTakesLong(_)
            | Message::ScanAgain
            | Message::Choose(..)
            | Message::Keep(_) => {}
        }
        Task::none()
    }

    /// Looks at the computer for at least the given time.
    fn scan(&mut self, shortest: Duration) -> Task<Message> {
        self.is_list_open = false;
        self.scan_id = self.scan_id.wrapping_add(1);
        let id = self.scan_id;
        let is_slow = !shortest.is_zero();
        self.phase = Phase::Scanning { is_slow };
        let places = self.places.clone();
        if is_slow {
            let task = move || {
                let start = Instant::now();
                let scan = scan(&places);
                std::thread::sleep(shortest.saturating_sub(start.elapsed()));
                scan
            };
            return Task::stream(work::aside(task)).map(Message::Scanned);
        }
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = Arc::clone(&done);
        let run_scan = move || {
            let scan = scan(&places);
            let (lock, cvar) = &*signal;
            if let Ok(mut finished) = lock.lock() {
                *finished = true;
                cvar.notify_one();
            }
            scan
        };
        let wait_slow = move || {
            let (lock, cvar) = &*done;
            let Ok(guard) = lock.lock() else {
                return false;
            };
            let (guard, _) = cvar
                .wait_timeout_while(guard, SHORT_SCAN, |finished| !*finished)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            !*guard
        };
        Task::batch([
            Task::stream(work::aside(run_scan)).map(Message::Scanned),
            Task::stream(work::aside(wait_slow)).then(move |timed_out| {
                if timed_out {
                    Task::done(Message::ScanTakesLong(id))
                } else {
                    Task::none()
                }
            }),
        ])
    }

    /// The selected items of a scan.
    pub(crate) fn plan(&self, scan: &Scan) -> Plan {
        let selected = || {
            Item::ALL
                .into_iter()
                .filter(|item| self.settings.includes(*item))
        };
        Plan {
            user: selected()
                .filter(|item| match item {
                    // An open program may be closed by now.
                    Item::BrowserCache | Item::AppCache => scan.programs_of(*item).next().is_some(),
                    Item::RecentFiles => scan.recent > 0,
                    _ => scan.user_bytes(*item) > 0,
                })
                .collect(),
            admin: selected()
                .filter_map(|item| scan.admin_task(item, self.settings.retention))
                .collect(),
        }
    }

    fn clean(&mut self) -> Task<Message> {
        let Phase::Ready(scan) = &self.phase else {
            return Task::none();
        };
        let plan = self.plan(scan);
        let has_work = self.bytes(scan, &plan) > 0 || plan.user.contains(&Item::RecentFiles);
        if !has_work {
            return Task::none();
        }
        let scan = scan.clone();
        self.run(scan, plan, None)
    }

    /// Cleans what was left because the password was missing.
    fn retry(&mut self) -> Task<Message> {
        let Phase::Done { scan, outcome } = &self.phase else {
            return Task::none();
        };
        if outcome.refusal != Some(Refusal::NoPassword) {
            return Task::none();
        }
        let plan = self.admin_plan(scan);
        let (scan, earlier) = (scan.clone(), outcome.clone());
        self.run(scan, plan, Some(earlier))
    }

    fn run(&mut self, scan: Scan, plan: Plan, earlier: Option<Outcome>) -> Task<Message> {
        self.panel = None;
        self.is_list_open = false;
        self.prompt = Prompt::default();
        let shortest = match self.motion {
            Motion::Full => progress::SHORTEST,
            Motion::Reduced => Duration::ZERO,
        };
        let progress = work::start(
            self.places.clone(),
            plan.clone(),
            self.elevation.clone(),
            self.prompt.clone(),
            shortest,
        );
        self.phase = Phase::Cleaning(Run {
            scan,
            has_started: plan.admin.is_empty(),
            plan,
            percent: 0,
            earlier,
        });
        Task::stream(progress).map(Message::Progress)
    }

    fn follow(&mut self, progress: Progress) {
        let Phase::Cleaning(run) = &mut self.phase else {
            return;
        };
        match progress {
            Progress::Started(plan) => {
                run.plan = plan;
                run.has_started = true;
            }
            Progress::Advanced(percent) => run.percent = percent,
            Progress::Finished(outcome) => {
                let outcome = match run.earlier.take() {
                    Some(earlier) => earlier.followed_by(outcome),
                    None => outcome,
                };
                self.phase = Phase::Done {
                    scan: std::mem::take(&mut run.scan),
                    outcome,
                };
            }
        }
    }

    /// Space that a plan frees.
    pub(crate) fn bytes(&self, scan: &Scan, plan: &Plan) -> u64 {
        Item::ALL.into_iter().fold(0_u64, |total, item| {
            let mut bytes = 0_u64;
            if plan.user.contains(&item) {
                bytes = bytes.saturating_add(scan.user_bytes(item));
            }
            if plan.admin.iter().any(|task| task.item() == item) {
                bytes = bytes.saturating_add(scan.admin_bytes(item, self.settings.retention));
            }
            total.saturating_add(bytes)
        })
    }

    /// The part of the plan that only an administrator can do.
    pub(crate) fn admin_plan(&self, scan: &Scan) -> Plan {
        Plan {
            user: Vec::new(),
            admin: self.plan(scan).admin,
        }
    }

    /// Changes one setting here and in the file. The file may have got other
    /// changes from a second window, which stay.
    fn change(&mut self, change: impl Fn(&mut Settings)) {
        change(&mut self.settings);
        let result = self.file.as_deref().map(|file| {
            let mut saved = if self.is_unsaved {
                self.settings.clone()
            } else {
                Settings::load(file)
            };
            change(&mut saved);
            saved.save(file)
        });
        if let Some(Err(error)) = &result {
            eprintln!("cannot save the settings: {error}");
        }
        self.is_unsaved = !matches!(result, Some(Ok(())));
    }

    /// Lets enough time pass to look at the screen.
    #[cfg(test)]
    fn settle(&mut self) {
        if let Some(earlier) = self.last_change.checked_sub(DOUBLE_CLICK) {
            self.last_change = earlier;
        }
    }
}

fn shortcut(event: keyboard::Event) -> Option<Message> {
    let keyboard::Event::KeyPressed {
        key,
        physical_key,
        modifiers,
        repeat: false,
        ..
    } = event
    else {
        return None;
    };
    if modifiers.is_empty() {
        return match key.as_ref() {
            Key::Named(Named::Enter) => Some(Message::Confirm),
            Key::Named(Named::Escape) => Some(Message::Dismiss),
            _ => None,
        };
    }
    if modifiers.command() && !modifiers.alt() && !modifiers.shift() {
        let is_close = match key.as_ref() {
            Key::Character(character) if character.is_ascii() => {
                character.eq_ignore_ascii_case("q") || character.eq_ignore_ascii_case("w")
            }
            // Fall back to physical key on non-Latin layouts (e.g. Korean Hangul).
            Key::Character(_) | Key::Unidentified => {
                matches!(physical_key, Physical::Code(Code::KeyQ | Code::KeyW))
            }
            Key::Named(_) => false,
        };
        if is_close {
            return Some(Message::Close);
        }
    }
    None
}

#[cfg(test)]
mod tests;
