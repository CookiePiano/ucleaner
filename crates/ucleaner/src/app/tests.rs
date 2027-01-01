//! Uses the app like a person: looks for texts and clicks them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use iced::advanced::graphics::layer::Layer as _;
use iced::advanced::graphics::{Viewport, damage};
use iced::advanced::renderer::Headless;
use iced::futures::StreamExt as _;
use iced::futures::executor::block_on;
use iced_test::Simulator;
use iced_test::runtime::user_interface::{Cache, UserInterface};
use iced_test::runtime::{Action, task};
use iced_tiny_skia::Layer;
use tempfile::TempDir;
use ucleaner_core::ProgramCache;
use ucleaner_core::program::Program;

use super::*;
use crate::i18n::size;
use crate::view::WINDOW;
use crate::work::Trouble;
use crate::work::tests::fake;

const PATIENCE: Duration = Duration::from_secs(20);
/// Frees 1 MB for everything it is asked to clean.
const ACCEPTED: &str = r#"shift 2
echo '{"status":"ready"}'
for task; do
    echo "{\"status\":\"ok\",\"item\":\"${task%-[0-9]*d}\",\"bytes\":1000000}"
done"#;
const DISMISSED: &str = "exit 126";

struct Person {
    app: App,
    results: Receiver<Message>,
    sender: Sender<Message>,
    folder: TempDir,
}

impl Person {
    /// Opens the app on a computer with a few files to clean.
    fn new(language: Language, pkexec: &str) -> Self {
        let folder = tempfile::tempdir().expect("temporary folder");
        for file in [
            "home/.cache/thumbnails/normal/a.png",
            "home/.cache/google-chrome/Default/Cache/data",
            "home/.local/share/Trash/files/letter.txt",
            "root/var/cache/apt/archives/a_1_amd64.deb",
        ] {
            write(&folder.path().join(file), &vec![1; 90_000]);
        }
        write(
            &folder.path().join("home/.local/share/recently-used.xbel"),
            br#"<xbel version="1.0"><bookmark href="file:///a"/></xbel>"#,
        );
        let settings = Settings {
            language: Some(language),
            ..Settings::default()
        };
        Self::start(folder, settings, pkexec)
    }

    fn start(folder: TempDir, settings: Settings, pkexec: &str) -> Self {
        let (app, task) = App::new(
            settings,
            Some(folder.path().join("settings.toml")),
            Places::below(folder.path()),
            fake(folder.path(), pkexec),
        );
        let (sender, results) = channel();
        let mut person = Self {
            app,
            results,
            sender,
            folder,
        };
        person.run(task);
        person.wait_for("the scan", |app| matches!(app.phase, Phase::Ready(_)));
        person
    }

    fn run(&self, task: Task<Message>) {
        let Some(mut stream) = task::into_stream(task) else {
            return;
        };
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            block_on(async {
                while let Some(action) = stream.next().await {
                    if let Action::Output(message) = action
                        && sender.send(message).is_err()
                    {
                        return;
                    }
                }
            });
        });
    }

    /// Looks at the screen for a moment before doing something.
    fn send(&mut self, message: Message) {
        self.app.settle();
        self.send_at_once(message);
    }

    fn send_at_once(&mut self, message: Message) {
        let task = self.app.update(message);
        self.run(task);
    }

    /// Presses twice at the same place, whatever is there the second time.
    /// `between` happens after the first time.
    fn double_click(&mut self, text: &str, between: impl FnOnce(&mut Self)) {
        let mut screen = self.screen();
        let place = screen
            .click(text)
            .unwrap_or_else(|error| panic!("cannot click {text}: {error}"))
            .bounds()
            .center();
        let messages: Vec<_> = screen.into_messages().collect();
        for message in messages {
            self.send(message);
        }
        between(self);
        let mut screen = self.screen();
        screen.point_at(place);
        let _ = screen.simulate(iced_test::simulator::click());
        let messages: Vec<_> = screen.into_messages().collect();
        for message in messages {
            self.send_at_once(message);
        }
    }

    fn saved(&self) -> Settings {
        Settings::load(&self.folder.path().join("settings.toml"))
    }

    fn wait_for(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + PATIENCE;
        while !done(&self.app) {
            let rest = end.saturating_duration_since(Instant::now());
            let message = self
                .results
                .recv_timeout(rest)
                .unwrap_or_else(|_| panic!("waited too long for {what}"));
            self.send(message);
        }
    }

    fn wait_until_done(&mut self) -> Outcome {
        self.wait_for("the end", |app| matches!(app.phase, Phase::Done { .. }));
        let Phase::Done { outcome, .. } = &self.app.phase else {
            unreachable!("waited for it");
        };
        outcome.clone()
    }

    /// The window in its usual size.
    fn screen(&self) -> Simulator<'_, Message> {
        self.screen_of(WINDOW)
    }

    fn screen_of(&self, size: iced::Size) -> Simulator<'_, Message> {
        let settings = iced::Settings {
            fonts: style::FONTS
                .into_iter()
                .chain([crate::icon::FONT])
                .map(Into::into)
                .collect(),
            default_font: style::REGULAR,
            default_text_size: 15.into(),
            ..iced::Settings::default()
        };
        Simulator::with_size(settings, size, self.app.view())
    }

    fn sees(&self, text: &str) -> bool {
        self.screen().find(text).is_ok()
    }

    fn scan(&self) -> &Scan {
        match &self.app.phase {
            Phase::Ready(scan) => scan,
            phase => panic!("has no scan: {phase:?}"),
        }
    }

    /// The big number, whose digits are drawn one by one.
    fn number(&self) -> String {
        let page = self.app.page().expect("is on the main screen");
        let amount = page.amount.expect("has a number");
        format!("{} {}", amount.number, amount.unit)
    }

    fn click(&mut self, text: &str) {
        let mut screen = self.screen();
        screen
            .click(text)
            .unwrap_or_else(|error| panic!("cannot click {text}: {error}"));
        let messages: Vec<_> = screen.into_messages().collect();
        for message in messages {
            self.send(message);
        }
    }

    fn exists(&self, file: &str) -> bool {
        self.folder.path().join(file).exists()
    }
}

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().expect("has a parent")).expect("writable");
    fs::write(path, content).expect("writable");
}

/// A computer like the one of the design.
fn example() -> Scan {
    Scan {
        programs: vec![
            ProgramCache {
                program: Program::Chrome,
                bytes: 643_300_000,
                is_running: false,
            },
            ProgramCache {
                program: Program::Discord,
                bytes: 120_000_000,
                is_running: false,
            },
        ],
        journal: [184_000_000, 58_700_000, 0],
        recent: 181,
        trash: 312_000_000,
        snap: Some(418_000_000),
        own_crashes: 87_000_000,
        other_crashes: 0,
        apt: 24_300_000,
        thumbnails: 19_900_000,
    }
}

#[test]
fn one_click_should_clean_everything_selected() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    assert!(
        person.sees("사진, 문서, 비밀번호는 지우지 않습니다."),
        "no reason to worry"
    );

    person.click("정리");
    let outcome = person.wait_until_done();

    assert!(outcome.bytes > 1_180_000, "{} of both parts", outcome.bytes);
    assert_eq!(
        [
            "home/.cache/thumbnails/normal/a.png",
            "home/.cache/google-chrome/Default/Cache/data",
            "home/.local/share/Trash/files/letter.txt",
        ]
        .map(|file| person.exists(file)),
        [false, false, true],
        "the trash was not selected"
    );
    assert!(person.sees("정리했습니다"), "says that it is over");
    assert_eq!(person.number(), size(outcome.bytes), "what was freed");
    let free = size(outcome.free_space.expect("the disk answers"));
    assert!(person.sees(&format!("여유 공간 {free}")), "{free}");
}

#[test]
fn a_dismissed_password_should_offer_to_finish_later() {
    let mut person = Person::new(Language::English, DISMISSED);
    let installers = size(person.scan().apt);
    person.click("Clean up");
    let first = person.wait_until_done();
    assert!(
        !person.exists("home/.cache/thumbnails/normal/a.png"),
        "done"
    );
    assert!(
        person.sees(&format!("{installers} still needs your password.")),
        "the rest"
    );

    fake(person.folder.path(), ACCEPTED);
    person.click("Finish");
    assert!(person.sees("cleaned up"), "the first part stays in view");
    let second = person.wait_until_done();

    assert_eq!(
        second.bytes,
        first.bytes + 1_000_000,
        "the second run is added to the first"
    );
    assert!(!person.sees("Finish"), "nothing is left");
    assert!(person.sees("Close"), "the only thing to do");
}

#[test]
fn a_password_that_was_all_should_leave_everything_as_it_is() {
    let folder = tempfile::tempdir().expect("temporary folder");
    write(
        &folder.path().join("root/var/cache/apt/archives/a.deb"),
        &vec![1; 90_000],
    );
    let settings = Settings {
        language: Some(Language::Korean),
        ..Settings::default()
    };
    let mut person = Person::start(folder, settings, DISMISSED);
    person.click("정리");
    person.wait_until_done();

    assert!(person.sees("정리한 항목이 없습니다"), "no praise");
    fake(person.folder.path(), ACCEPTED);
    person.click("정리");
    assert_eq!(person.wait_until_done().bytes, 1_000_000, "second try");
}

#[test]
fn without_system_files_there_should_be_no_password() {
    let mut person = Person::new(Language::English, "exit 99");
    let package = person.folder.path().join("root/var/cache/apt/archives");
    fs::remove_dir_all(package).expect("own folder");
    person.send(Message::ScanAgain);
    person.wait_for("the scan", |app| matches!(app.phase, Phase::Ready(_)));

    person.click("Clean up");
    assert_eq!(person.wait_until_done().refusal, None, "nobody was asked");
}

#[test]
fn options_should_change_the_total_and_be_remembered() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    person.send(Message::Scanned(example()));
    assert_eq!(person.number(), "953 MB", "the first choice");
    person.click("항목 고르기");
    let mut seen = vec![person.sees("953 MB")];
    person.click("1일");
    seen.push(person.sees("1.08 GB"));
    person.click("30일");
    seen.push(person.sees("895 MB"));
    person.click("휴지통");
    seen.push(person.sees("1.21 GB"));
    person.click("인터넷 임시 파일");
    seen.push(person.sees("563 MB"));
    assert_eq!(seen, [true; 5], "every choice counts at once");

    person.send(Message::Dismiss);
    assert_eq!(person.number(), "563 MB", "the same on the main screen");
    assert!(
        person.sees("휴지통에 있는 파일은 되돌릴 수 없습니다."),
        "a last warning"
    );
    let saved = person.saved();
    assert_eq!(
        (saved.retention, saved.chosen),
        (
            Retention::ThirtyDays,
            BTreeSet::from([Item::AppCache, Item::Journal, Item::Trash])
        ),
        "kept for the next start"
    );
}

#[test]
fn everything_that_cannot_be_undone_should_be_named() {
    let mut person = Person::new(Language::English, ACCEPTED);
    person.send(Message::Scanned(example()));
    person.send(Message::Choose(Item::SnapRevisions, true));
    assert!(
        person.sees("Older app versions can’t be restored."),
        "one of them"
    );
    person.send(Message::Choose(Item::Trash, true));
    assert!(
        person.sees("Trash and older app versions can’t be restored."),
        "both"
    );

    let mut scan = example();
    scan.trash = 0;
    scan.snap = Some(0);
    person.send(Message::Scanned(scan));
    assert!(
        person.sees("Photos, documents and passwords are never touched."),
        "nothing to warn about"
    );
}

#[test]
fn nothing_should_change_during_the_cleaning() {
    let mut person = Person::new(Language::Korean, "exec sleep 60");
    person.click("정리");
    let before = person.app.settings.clone();

    person.send(Message::Choose(Item::Trash, true));
    person.send(Message::Keep(Retention::OneDay));
    person.send(Message::ScanAgain);
    person.send(Message::OpenList);
    person.send(Message::Clean);
    person.send(Message::Confirm);
    person.click("항목 고르기");

    assert_eq!(person.app.settings, before, "the choices are locked");
    assert!(
        matches!(&person.app.phase, Phase::Cleaning(run) if !run.has_started),
        "still waits for the password"
    );
    assert!(!person.app.is_list_open, "the list stays closed");
    person.send(Message::Close);
}

#[test]
fn closing_the_window_should_cancel_the_cleaning() {
    let mut person = Person::new(Language::Korean, r#"echo $$ > "$2.pid"; exec sleep 60"#);
    let file = person.folder.path().join("helper.pid");
    person.click("정리");
    let end = Instant::now() + PATIENCE;
    let question = loop {
        match fs::read_to_string(&file) {
            Ok(id) if id.ends_with('\n') => break Path::new("/proc").join(id.trim()),
            _ => assert!(Instant::now() < end, "the question never came"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };

    person.send(Message::Close);

    while question.exists() {
        assert!(Instant::now() < end, "the question is still there");
        std::thread::sleep(Duration::from_millis(5));
    }
    let has_begun = person
        .results
        .try_iter()
        .any(|message| matches!(message, Message::Progress(_)));
    assert!(!has_begun, "the cleaning never began");
    assert!(
        person.exists("home/.cache/thumbnails/normal/a.png"),
        "nothing was removed"
    );
}

#[test]
fn only_the_list_of_recent_files_should_be_enough_to_clean() {
    let folder = tempfile::tempdir().expect("temporary folder");
    write(
        &folder.path().join("home/.local/share/recently-used.xbel"),
        br#"<xbel version="1.0"><bookmark href="file:///a"/></xbel>"#,
    );
    let settings = Settings {
        language: Some(Language::Korean),
        chosen: BTreeSet::from([Item::RecentFiles]),
        ..Settings::default()
    };
    let mut person = Person::start(folder, settings, DISMISSED);
    assert!(
        person.sees("최근 연 파일 목록을 비울 수 있습니다"),
        "no size"
    );
    assert_eq!(person.number(), "1 개", "entries instead");

    person.click("정리");
    person.wait_until_done();

    assert!(person.sees("최근 연 파일 목록을 비웠습니다"), "no 0 MB");
    assert_eq!(person.number(), "1 개", "the cleared entries");
}

#[test]
fn a_clean_computer_should_only_offer_to_look_again() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let settings = Settings {
        language: Some(Language::Korean),
        ..Settings::default()
    };
    let mut person = Person::start(folder, settings, DISMISSED);
    assert!(person.sees("정리할 항목이 없습니다"), "says so");
    assert!(!person.sees("정리"), "a button would do nothing");
    assert!(person.sees("꺼 둔 항목이 2개 있습니다."), "without snapd");

    person.click("다시 검사");
    assert!(person.sees("정리할 파일을 찾는 중입니다"), "looks again");
    person.wait_for("the scan", |app| matches!(app.phase, Phase::Ready(_)));
}

#[test]
fn after_the_cleaning_there_should_be_a_way_back() {
    let mut person = Person::new(Language::English, ACCEPTED);
    let installers = size(person.scan().apt);
    person.click("Clean up");
    person.wait_until_done();

    person.click("Check again");
    person.wait_for("the scan", |app| matches!(app.phase, Phase::Ready(_)));

    assert_eq!(person.number(), installers, "what the fake helper left");
}

#[test]
fn an_open_browser_should_be_named() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    let mut scan = example();
    scan.programs[0].is_running = true;
    person.send(Message::Scanned(scan.clone()));
    assert!(
        person.sees("Chrome을 닫으면 643 MB를 더 정리할 수 있습니다."),
        "tells what to do"
    );
    person.click("항목 고르기");
    assert!(
        person.sees("Chrome을 닫으면 더 정리할 수 있습니다."),
        "also in the list"
    );
    person.click("인터넷 임시 파일");
    person.send(Message::Dismiss);
    assert!(
        !person.sees("Chrome을 닫으면 643 MB를 더 정리할 수 있습니다."),
        "the item is off"
    );

    person.click("항목 고르기");
    person.click("인터넷 임시 파일");
    scan.programs[0].bytes = 87_000;
    person.send(Message::Scanned(scan));
    assert!(person.sees("로그인은 유지됩니다."), "no advice for 87 KB");
}

#[test]
fn open_apps_should_be_named_together_with_browsers() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    let mut scan = example();
    for cache in &mut scan.programs {
        cache.is_running = true;
    }
    person.send(Message::Scanned(scan));
    assert!(
        person.sees("Chrome, Discord를 닫으면 763 MB를 더 정리할 수 있습니다."),
        "one line for both"
    );
    person.click("항목 고르기");
    assert!(
        person.sees("Discord를 닫으면 더 정리할 수 있습니다."),
        "each item names its own"
    );
    person.click("앱 임시 파일");
    person.send(Message::Dismiss);
    assert!(
        person.sees("Chrome을 닫으면 643 MB를 더 정리할 수 있습니다."),
        "only what is selected"
    );
}

#[test]
fn temporary_files_of_apps_should_only_be_shown_if_there_are_any() {
    let mut person = Person::new(Language::English, ACCEPTED);
    person.click("Choose items");
    assert!(
        !person.sees("App temporary files"),
        "no app has left something"
    );

    write(
        &person.folder.path().join("home/.config/Slack/Cache/data"),
        &vec![1; 90_000],
    );
    person.send(Message::ScanAgain);
    person.wait_for("the scan", |app| matches!(app.phase, Phase::Ready(_)));
    person.click("Choose items");
    assert!(person.sees("App temporary files"), "now there is something");

    person.send(Message::Dismiss);
    person.click("Clean up");
    person.wait_until_done();
    assert!(
        !person.exists("home/.config/Slack/Cache/data"),
        "selected from the start"
    );
}

#[test]
fn the_panel_should_change_language_and_colours() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    person.send(Message::Show(Some(Panel::Settings)));
    person.click("English");
    person.click("Dark");
    assert!(person.sees("Appearance"), "the panel speaks English too");
    assert_eq!(person.app.theme().to_string(), "UCleaner Dark", "at once");

    person.click("About");
    assert!(person.sees("Not affiliated with Canonical."), "about");
    person.click("Back");
    assert!(person.sees("Appearance"), "and back");
    person.send(Message::Dismiss);
    assert!(!person.sees("Appearance"), "escape closes it");
}

#[test]
fn enter_should_press_the_main_button_and_escape_should_go_back() {
    let mut person = Person::new(Language::English, DISMISSED);
    person.send(Message::Show(Some(Panel::Settings)));
    person.send(Message::Confirm);
    assert!(person.app.panel.is_none(), "closes the panel first");

    person.send(Message::OpenList);
    person.send(Message::Confirm);
    assert!(person.app.is_list_open, "nothing is cleaned from the list");
    person.send(Message::Dismiss);
    assert!(!person.app.is_list_open, "back to the main screen");

    person.send(Message::Confirm);
    let first = person.wait_until_done();
    assert!(first.bytes > 0, "cleaned");

    fake(person.folder.path(), ACCEPTED);
    person.send(Message::Confirm);
    let second = person.wait_until_done();
    assert!(second.bytes > first.bytes, "asked again and finished");
}

#[test]
fn computers_without_snapd_should_not_show_its_item() {
    let mut person = Person::new(Language::English, ACCEPTED);
    person.click("Choose items");
    assert!(person.sees("Trash"), "the list is open");
    assert!(!person.sees("Older app versions"), "there are none");
}

#[test]
fn the_list_should_fit_into_the_window() {
    for language in Language::ALL {
        let mut person = Person::new(language, ACCEPTED);
        person.send(Message::Scanned(example()));
        person.send(Message::OpenList);
        let mut screen = person.screen();
        let last = language.strings().rest_note;
        let bounds = screen.find(last).expect("is in the list").bounds();
        assert!(
            bounds.y + bounds.height <= WINDOW.height - 7.0,
            "{language:?}: {bounds:?}"
        );
    }
}

#[test]
fn a_double_click_should_not_reach_the_next_screen() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    write(
        &person.folder.path().join("home/.config/Slack/Cache/data"),
        &vec![1; 90_000],
    );
    person.send(Message::ScanAgain);
    person.wait_for("the scan", |app| matches!(app.phase, Phase::Ready(_)));
    let before = person.app.settings.clone();

    person.double_click("항목 고르기", |_| {});

    assert!(person.app.is_list_open, "the first click counts");
    assert_eq!(
        person.app.settings, before,
        "the second one changes nothing"
    );
}

#[test]
fn a_double_click_on_the_way_back_should_clean_nothing() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let settings = Settings {
        language: Some(Language::Korean),
        ..Settings::default()
    };
    let mut person = Person::start(folder, settings, DISMISSED);
    person.send(Message::MotionKnown(Motion::Reduced));
    let preview = "home/.cache/thumbnails/normal/a.png";
    write(&person.folder.path().join(preview), &vec![1; 90_000]);

    person.double_click("다시 검사", |person| {
        person.wait_for("the scan", |app| matches!(app.phase, Phase::Ready(_)));
    });

    assert!(person.sees("정리"), "the button is there now");
    assert!(
        matches!(person.app.phase, Phase::Ready(_)) && person.exists(preview),
        "but nobody has pressed it"
    );
}

#[test]
fn a_key_for_the_last_screen_should_not_clean() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    person.app.phase = Phase::Scanning { is_slow: true };
    for message in [
        Message::Scanned(example()),
        Message::OpenList,
        Message::Dismiss,
        Message::Show(Some(Panel::Settings)),
        Message::Show(None),
    ] {
        person.send(message.clone());
        person.send_at_once(Message::Confirm);
        assert!(
            matches!(person.app.phase, Phase::Ready(_)),
            "came too early after {message:?}"
        );
    }
    person.send(Message::Confirm);
    assert!(
        matches!(person.app.phase, Phase::Cleaning(_)),
        "after a look at the screen it counts"
    );
}

#[test]
fn a_refused_password_should_not_promise_system_files() {
    let mut person = Person::new(Language::English, DISMISSED);
    let all = person.number();
    let installers = person.scan().apt;
    let Phase::Ready(scan) = &person.app.phase else {
        unreachable!("the scan is over");
    };
    let own = size(person.app.bytes(scan, &person.app.plan(scan)) - installers);

    person.click("Clean up");
    person.wait_for(
        "the cleaning",
        |app| matches!(&app.phase, Phase::Cleaning(run) if run.has_started),
    );

    assert_ne!(own, all, "the installers are missing");
    assert_eq!(person.number(), own, "only what is being cleaned");
}

#[test]
fn finishing_should_warn_like_the_first_time() {
    let mut person = Person::new(Language::English, DISMISSED);
    person.app.phase = Phase::Done {
        scan: example(),
        outcome: Outcome {
            bytes: 1,
            refusal: Some(Refusal::NoPassword),
            ..Outcome::default()
        },
    };
    let warning = "Older app versions can’t be restored.";
    assert!(!person.sees(warning), "they are not selected");

    person.app.settings.chosen.insert(Item::SnapRevisions);
    person.app.settings.chosen.insert(Item::Trash);
    assert!(person.sees(warning), "the button would remove them");
}

#[test]
fn the_end_should_count_the_entries_that_were_cleared() {
    let mut person = Person::new(Language::English, ACCEPTED);
    let scan = Scan {
        recent: 181,
        ..Scan::default()
    };
    person.app.settings.chosen = BTreeSet::from([Item::RecentFiles]);
    person.send(Message::Scanned(scan));
    assert_eq!(person.number(), "181 items", "at the time of the scan");

    person.click("Clean up");
    person.wait_until_done();

    assert_eq!(person.number(), "1 item", "there was only one left");
}

#[test]
fn settings_that_cannot_be_saved_should_be_mentioned() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    let problem = "설정을 저장하지 못했습니다. 다음에는 이전 설정으로 열립니다.";
    let file = person.folder.path().join("settings.toml");
    fs::create_dir(&file).expect("own folder");
    person.send(Message::Choose(Item::Trash, true));
    assert!(person.sees(problem), "it would be off next time");

    fs::remove_dir(&file).expect("own folder");
    person.send(Message::Look(Appearance::Dark));
    assert!(!person.sees(problem), "it works again");
    assert_eq!(person.saved(), person.app.settings, "both choices are kept");
}

#[test]
fn two_windows_should_not_undo_each_other() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    person.send(Message::Choose(Item::Trash, true));
    let mut other = person.saved();
    other.chosen.remove(&Item::Trash);
    let file = person.folder.path().join("settings.toml");
    other.save(&file).expect("writable");

    person.send(Message::Look(Appearance::Dark));

    let saved = person.saved();
    assert_eq!(saved.appearance, Appearance::Dark, "the new choice");
    assert!(
        !saved.includes(Item::Trash),
        "the other window had the last word"
    );
}

#[test]
fn shortcuts_should_handle_caps_lock_korean_layout_and_modifiers() {
    use iced::keyboard::key::{Code, Physical};
    use iced::keyboard::{Location, Modifiers};

    let press = |key: Key, physical_key: Physical, modifiers: Modifiers| {
        shortcut(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key,
            location: Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    };

    assert!(
        matches!(
            press(
                Key::Character("Q".into()),
                Physical::Code(Code::KeyQ),
                Modifiers::CTRL
            ),
            Some(Message::Close)
        ),
        "Caps Lock Ctrl+Q closes"
    );
    assert!(
        matches!(
            press(
                Key::Character("ㅂ".into()),
                Physical::Code(Code::KeyQ),
                Modifiers::CTRL
            ),
            Some(Message::Close)
        ),
        "Korean layout Ctrl+ㅂ closes"
    );
    assert!(
        matches!(
            press(
                Key::Character("ㅈ".into()),
                Physical::Code(Code::KeyW),
                Modifiers::CTRL
            ),
            Some(Message::Close)
        ),
        "Korean layout Ctrl+ㅈ closes"
    );
    assert!(
        press(
            Key::Named(Named::Enter),
            Physical::Code(Code::Enter),
            Modifiers::ALT
        )
        .is_none(),
        "Alt+Enter should not trigger cleaning"
    );
    assert!(
        press(
            Key::Character("q".into()),
            Physical::Code(Code::KeyQ),
            Modifiers::CTRL | Modifiers::SHIFT
        )
        .is_none(),
        "Ctrl+Shift+Q should not close"
    );
}

#[test]
fn late_scan_result_should_not_overwrite_active_cleaning() {
    let mut person = Person::new(Language::Korean, "exec sleep 60");
    person.click("정리");
    assert!(
        matches!(person.app.phase, Phase::Cleaning(_)),
        "cleaning started"
    );

    person.send(Message::Scanned(example()));

    assert!(
        matches!(person.app.phase, Phase::Cleaning(_)),
        "a late scan must never replace an active cleaning run"
    );
    person.send(Message::Close);
}

#[test]
fn stale_slow_scan_timer_should_not_flip_a_newer_scan() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    let old_id = person.app.scan_id;
    person.app.scan_id = old_id.wrapping_add(1);
    person.app.phase = Phase::Scanning { is_slow: false };

    person.send(Message::ScanTakesLong(old_id));
    assert!(
        matches!(person.app.phase, Phase::Scanning { is_slow: false }),
        "an older timer must be ignored"
    );

    let current = person.app.scan_id;
    person.send(Message::ScanTakesLong(current));
    assert!(
        matches!(person.app.phase, Phase::Scanning { is_slow: true }),
        "the current timer flips is_slow"
    );
}

/// Shows screens like the real window, which keeps the state of its widgets and
/// only draws what has changed since it last used one of its two buffers.
struct Window {
    renderer: iced::Renderer,
    cache: Cache,
    buffers: [Vec<u8>; 2],
    layers: [Option<Vec<Layer>>; 2],
}

impl Window {
    const WIDTH: u16 = 440;
    const HEIGHT: u16 = 462;

    fn new() -> Self {
        let renderer = block_on(<iced::Renderer as Headless>::new(
            style::REGULAR,
            15.into(),
            None,
        ));
        let empty = vec![0; usize::from(Self::WIDTH) * usize::from(Self::HEIGHT) * 4];
        Self {
            renderer: renderer.expect("draws without a display"),
            cache: Cache::default(),
            buffers: [empty.clone(), empty],
            layers: [None, None],
        }
    }

    fn show(&mut self, app: &App) -> &[u8] {
        self.show_with(app, iced::mouse::Cursor::Unavailable)
    }

    fn show_with(&mut self, app: &App, cursor: iced::mouse::Cursor) -> &[u8] {
        let size = iced::Size::new(f32::from(Self::WIDTH), f32::from(Self::HEIGHT));
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(app.view(), size, cache, &mut self.renderer);
        let redraw = window::Event::RedrawRequested(Instant::now());
        let _ = ui.update(
            &[iced::Event::Window(redraw)],
            cursor,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Vec::new(),
        );
        let style = iced::advanced::renderer::Style {
            text_color: app.theme().palette().text,
        };
        ui.draw(&mut self.renderer, &app.theme(), &style, cursor);
        self.cache = ui.into_cache();

        self.buffers.swap(0, 1);
        self.layers.swap(0, 1);
        let layers = self.renderer.layers().to_vec();
        let everything = iced::Rectangle::with_size(size);
        let changes = match &self.layers[0] {
            None => vec![everything],
            Some(last) => {
                let changes =
                    damage::diff(last, &layers, |layer| vec![layer.bounds()], Layer::damage);
                damage::group(changes, everything)
            }
        };
        let [width, height] = [Self::WIDTH, Self::HEIGHT].map(u32::from);
        self.renderer.draw(
            &mut tiny_skia::PixmapMut::from_bytes(&mut self.buffers[0], width, height)
                .expect("the buffer has the right size"),
            &mut tiny_skia::Mask::new(width, height).expect("is not empty"),
            &Viewport::with_physical_size(iced::Size::new(width, height), 1.0),
            &changes,
            iced::Color::WHITE,
        );
        self.layers[0] = Some(layers);
        &self.buffers[0]
    }
}

#[test]
fn a_screen_should_be_complete_whatever_came_before() {
    let mut person = Person::new(Language::English, "exec sleep 60");
    // The simulator loads the fonts for the whole process.
    drop(person.screen());
    let done = |refusal| Phase::Done {
        scan: example(),
        outcome: Outcome {
            bytes: 502_000_000,
            free_space: Some(169_100_000_000),
            refusal,
            ..Outcome::default()
        },
    };
    let cleaning = |has_started, earlier| {
        Phase::Cleaning(Run {
            scan: example(),
            plan: Plan {
                user: Vec::new(),
                admin: vec![ucleaner_core::admin::Task::AptCache],
            },
            has_started,
            percent: 60,
            earlier,
        })
    };
    let ready = || Phase::Ready(example());
    let phases: [(&str, Phase, bool, Option<Panel>); 12] = [
        ("slow scan", Phase::Scanning { is_slow: true }, false, None),
        ("result", ready(), false, None),
        ("list", ready(), true, None),
        ("result after the list", ready(), false, None),
        ("settings", ready(), false, Some(Panel::Settings)),
        ("about", ready(), false, Some(Panel::About)),
        ("result after the panel", ready(), false, None),
        ("question", cleaning(false, None), false, None),
        ("first run", cleaning(true, None), false, None),
        ("rest", done(Some(Refusal::NoPassword)), false, None),
        (
            "second run",
            cleaning(true, Some(Outcome::default())),
            false,
            None,
        ),
        ("end", done(None), false, None),
    ];
    for look in [Appearance::Light, Appearance::Dark] {
        person.app.settings.appearance = look;
        let mut window = Window::new();
        for (name, phase, is_list_open, panel) in &phases {
            let is_moving = matches!(phase, Phase::Scanning { .. } | Phase::Cleaning(_));
            person.app.phase = copy(phase);
            person.app.is_list_open = *is_list_open;
            person.app.panel = *panel;
            let fresh = Window::new().show(&person.app).to_vec();
            for frame in 0..4 {
                let wrong = difference(window.show(&person.app), &fresh);
                assert!(
                    is_moving || wrong < 20,
                    "{look:?}, {name}, frame {frame}: {wrong} pixels are wrong"
                );
            }
        }
    }
}

/// Counts the pixels that look different.
fn difference(shown: &[u8], fresh: &[u8]) -> usize {
    shown
        .chunks(4)
        .zip(fresh.chunks(4))
        .filter(|(shown, fresh)| {
            let mut colors = shown.iter().zip(*fresh);
            colors.any(|(shown, fresh)| shown.abs_diff(*fresh) > 8)
        })
        .count()
}

fn copy(phase: &Phase) -> Phase {
    match phase {
        Phase::Scanning { is_slow } => Phase::Scanning { is_slow: *is_slow },
        Phase::Ready(scan) => Phase::Ready(scan.clone()),
        Phase::Cleaning(run) => Phase::Cleaning(Run {
            scan: run.scan.clone(),
            plan: run.plan.clone(),
            earlier: run.earlier.clone(),
            ..*run
        }),
        Phase::Done { scan, outcome } => Phase::Done {
            scan: scan.clone(),
            outcome: outcome.clone(),
        },
    }
}

#[test]
fn a_button_should_look_the_same_after_the_mouse_was_there() {
    let mut person = Person::new(Language::Korean, ACCEPTED);
    drop(person.screen());
    person.send(Message::Scanned(example()));
    for panel in [None, Some(Panel::Settings)] {
        person.app.panel = panel;
        let mut window = Window::new();
        let before = window.show(&person.app).to_vec();
        let label = match panel {
            None => "정리",
            Some(_) => "English",
        };
        let bounds = person.screen().find(label).expect("is shown").bounds();
        let place = bounds.center();
        for _ in 0..8 {
            let hovered = window.show_with(&person.app, iced::mouse::Cursor::Available(place));
            assert!(difference(hovered, &before) > 500, "reacts to the mouse");
            window.show(&person.app);
        }
        let after = window.show(&person.app);
        let wrong = difference(after, &before);
        assert!(wrong < 20, "{panel:?}: {wrong} pixels have changed");
    }
}

#[test]
#[ignore = "draws pictures of every screen into target/screens"]
#[expect(clippy::too_many_lines, reason = "it is one list of screens")]
fn draw_every_screen() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/screens");
    let _ = fs::remove_dir_all(&target);
    for (language, name) in [(Language::Korean, "ko"), (Language::English, "en")] {
        for look in [Appearance::Light, Appearance::Dark] {
            let mut person = Person::new(language, "exec sleep 60");
            person.app.settings.appearance = look;
            let draw_in = |person: &Person, screen: &str, size: iced::Size| {
                let mut simulator = person.screen_of(size);
                let start = Instant::now();
                // Long enough for the progress to reach its goal.
                for frame in 0..60 {
                    let now = start + Duration::from_millis(16) * frame;
                    let redraw = window::Event::RedrawRequested(now);
                    simulator.simulate([iced::Event::Window(redraw)]);
                }
                let file = target.join(format!("{screen}-{name}-{look:?}.png"));
                simulator
                    .snapshot(&person.app.theme())
                    .and_then(|picture| picture.matches_image(file))
                    .expect("draws");
            };
            let small = iced::Size::new(380.0, 380.0);
            let big = iced::Size::new(1000.0, 700.0);
            let draw = |person: &Person, screen: &str| draw_in(person, screen, WINDOW);
            person.app.phase = Phase::Scanning { is_slow: true };
            draw(&person, "scanning");
            let mut scan = example();
            person.send(Message::Scanned(scan.clone()));
            draw(&person, "ready");
            draw_in(&person, "ready-small", small);
            draw_in(&person, "ready-big", big);
            person.send(Message::Show(Some(Panel::Settings)));
            draw(&person, "settings");
            person.send(Message::Show(Some(Panel::About)));
            draw(&person, "about");
            person.send(Message::Show(None));
            person.send(Message::OpenList);
            draw(&person, "list");
            draw_in(&person, "list-small", small);
            draw_in(&person, "list-big", big);
            person.send(Message::Choose(Item::Trash, true));
            person.send(Message::Choose(Item::SnapRevisions, true));
            draw(&person, "list-warning");
            person.send(Message::Dismiss);
            draw(&person, "ready-warning");
            scan.programs[0].is_running = true;
            person.send(Message::Scanned(scan.clone()));
            draw(&person, "ready-warning-browser");
            person.send(Message::Choose(Item::Trash, false));
            person.send(Message::Choose(Item::SnapRevisions, false));
            draw(&person, "ready-browser");
            person.send(Message::OpenList);
            draw(&person, "list-browser");
            for cache in &mut scan.programs {
                cache.program = Program::Thunderbird;
                cache.is_running = true;
            }
            person.send(Message::Scanned(scan.clone()));
            draw(&person, "list-programs");
            scan = example();
            person.send(Message::Scanned(Scan {
                snap: Some(0),
                ..Scan::default()
            }));
            draw(&person, "list-empty");
            person.send(Message::Dismiss);
            draw(&person, "empty");
            person.send(Message::Scanned(scan.clone()));
            person.send(Message::Clean);
            draw(&person, "question");
            let plan = person.app.plan(&scan);
            person.send(Message::Progress(Progress::Started(plan)));
            person.send(Message::Progress(Progress::Advanced(58)));
            draw(&person, "cleaning");
            person.app.prompt.close();
            let mut outcome = Outcome {
                bytes: 953_200_000,
                free_space: Some(169_100_000_000),
                ..Outcome::default()
            };
            let finish = |person: &mut Person, outcome: &Outcome| {
                person.app.phase = Phase::Done {
                    scan: scan.clone(),
                    outcome: outcome.clone(),
                };
            };
            finish(&mut person, &outcome);
            draw(&person, "done");
            outcome.open_programs = vec![Program::Chrome];
            finish(&mut person, &outcome);
            draw(&person, "done-browser");
            outcome.open_programs.clear();
            outcome.bytes = 870_200_000;
            outcome.refusal = Some(Refusal::NoPassword);
            finish(&mut person, &outcome);
            draw(&person, "rest");
            person.app.settings.chosen.insert(Item::SnapRevisions);
            draw(&person, "rest-warning");
            person.app.settings.chosen.remove(&Item::SnapRevisions);
            person.app.is_unsaved = true;
            person.app.phase = Phase::Ready(scan.clone());
            draw(&person, "unsaved");
            person.app.is_unsaved = false;
            outcome.refusal = Some(Refusal::NotInstalled);
            outcome.open_programs = vec![Program::Firefox, Program::Chrome];
            outcome.is_apt_busy = true;
            outcome.failed = BTreeMap::from([
                (Item::CrashReports, Trouble::System),
                (Item::Trash, Trouble::Incomplete),
            ]);
            finish(&mut person, &outcome);
            draw(&person, "trouble");
            draw_in(&person, "trouble-small", small);
        }
    }
}
