//! Every text of the app in every language.
//!
//! A text that lacks a translation does not compile.

use serde::{Deserialize, Serialize};
use ucleaner_core::program::Program;
use ucleaner_core::{Item, Retention};

/// Languages of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Language {
    Korean,
    English,
}

impl Language {
    pub(crate) const ALL: [Self; 2] = [Self::Korean, Self::English];

    /// The language of the desktop.
    pub(crate) fn of_system() -> Self {
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())
            .unwrap_or_default();
        Self::of_locale(&locale)
    }

    fn of_locale(locale: &str) -> Self {
        let code = locale.split(['_', '.', '-', '@']).next();
        if code.is_some_and(|code| code.eq_ignore_ascii_case("ko")) {
            Self::Korean
        } else {
            Self::English
        }
    }

    /// Name of the language in the language itself.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Korean => "한국어",
            Self::English => "English",
        }
    }

    pub(crate) const fn strings(self) -> &'static Strings {
        match self {
            Self::Korean => &KOREAN,
            Self::English => &ENGLISH,
        }
    }
}

macro_rules! strings {
    ($($name:ident: $korean:literal | $english:literal,)*) => {
        /// The texts of one language.
        #[derive(Debug)]
        pub(crate) struct Strings {
            language: Language,
            $(pub(crate) $name: &'static str,)*
        }

        static KOREAN: Strings = Strings {
            language: Language::Korean,
            $($name: $korean,)*
        };
        static ENGLISH: Strings = Strings {
            language: Language::English,
            $($name: $english,)*
        };

        #[cfg(test)]
        impl Strings {
            fn all(&self) -> Vec<&'static str> {
                vec![$(self.$name,)*]
            }
        }
    };
}

strings! {
    scanning: "정리할 파일을 찾는 중입니다" | "Looking for files to clean up",
    scanning_note: "아직 아무것도 지우지 않습니다." | "Nothing is being removed yet.",

    ready: "정리할 수 있습니다" | "ready to clean up",
    ready_recent: "최근 연 파일 목록을 비울 수 있습니다" | "ready to clear from your recent files",
    nothing: "정리할 항목이 없습니다" | "Nothing to clean up",
    safe: "사진, 문서, 비밀번호는 지우지 않습니다." | "Photos, documents and passwords are never touched.",
    trash_warning: "휴지통에 있는 파일은 되돌릴 수 없습니다." | "Files in the trash can’t be restored.",
    snap_warning: "앱의 이전 버전은 되돌릴 수 없습니다." | "Older app versions can’t be restored.",
    both_warning: "휴지통과 앱의 이전 버전은 되돌릴 수 없습니다." | "Trash and older app versions can’t be restored.",
    unsaved: "설정을 저장하지 못했습니다. 다음에는 이전 설정으로 열립니다." | "Your settings couldn’t be saved. Next time the old ones are back.",
    clean: "정리" | "Clean up",
    choose: "항목 고르기" | "Choose items",
    cleaning: "정리하는 중입니다" | "cleaning up",

    back: "뒤로" | "Back",
    always: "항상" | "Always",
    keep: "남겨 둘 기록" | "Keep the last",
    one_day: "1일" | "1 day",
    seven_days: "7일" | "7 days",
    thirty_days: "30일" | "30 days",
    empty: "없음" | "None",

    browser: "인터넷 임시 파일" | "Browser temporary files",
    browser_note: "로그인은 유지됩니다." | "You stay signed in.",
    app: "앱 임시 파일" | "App temporary files",
    app_note: "로그인과 설정은 유지됩니다." | "Your sign-ins and settings stay.",
    journal: "오래된 시스템 기록" | "Old system logs",
    journal_note: "컴퓨터가 작동하면서 남긴 기록입니다." | "Records of how your computer ran.",
    recent: "최근 연 파일 목록" | "Recently opened files",
    recent_note: "목록만 비우고, 파일은 그대로 둡니다." | "Clears the list only. Files stay.",
    trash: "휴지통" | "Trash",
    trash_note: "비우면 되돌릴 수 없습니다." | "This can’t be undone.",
    snap: "앱의 이전 버전" | "Older app versions",
    snap_note: "이전 버전으로 돌아갈 수 없습니다." | "You won’t be able to go back.",
    rest: "그 밖의 임시 파일" | "Other temporary files",
    rest_note: "오류 보고서, 시스템 설치 파일, 사진 미리보기" | "Error reports, system installers, previews",
    crash: "오류 보고서" | "Error reports",
    apt: "시스템이 받아 둔 설치 파일" | "Installers kept by the system",
    thumbnails: "사진 미리보기" | "Photo previews",

    done: "정리했습니다" | "cleaned up",
    done_recent: "최근 연 파일 목록을 비웠습니다" | "cleared from your recent files",
    done_nothing: "정리한 항목이 없습니다" | "Nothing was cleaned up",
    free_space: "여유 공간 {}" | "{} free",
    no_password: "{}는 비밀번호가 필요합니다." | "{} still needs your password.",
    finish: "마저 정리" | "Finish",
    not_installed: "시스템 파일 {}를 정리하려면 앱을 다시 설치해야 합니다." | "Please reinstall the app to clean up {} of system files.",
    apt_busy: "다른 설치가 진행 중이어서 시스템이 받아 둔 설치 파일은 남겨 두었습니다." | "Another app is being installed, so system installers were kept.",
    incomplete: "일부를 지우지 못했습니다: {}" | "Some files couldn’t be removed: {}",
    system_error: "시스템 오류로 정리하지 못했습니다: {}" | "A system error got in the way of cleaning: {}",
    close: "닫기" | "Close",
    scan_again: "다시 검사" | "Check again",

    speech: "언어" | "Language",
    appearance: "화면 테마" | "Appearance",
    automatic: "자동" | "Auto",
    light: "밝게" | "Light",
    dark: "어둡게" | "Dark",
    about: "앱 정보" | "About",
    about_license: "MIT 또는 Apache-2.0 라이선스" | "MIT or Apache-2.0 license",
    about_parts: "글꼴 Pretendard, 아이콘 Lucide" | "Pretendard font, Lucide icons",
    about_canonical: "Canonical과 관련이 없는 앱입니다." | "Not affiliated with Canonical.",
}

impl Strings {
    pub(crate) const fn language(&self) -> Language {
        self.language
    }

    pub(crate) const fn item(&self, item: Item) -> &'static str {
        match item {
            Item::BrowserCache => self.browser,
            Item::AppCache => self.app,
            Item::Journal => self.journal,
            Item::RecentFiles => self.recent,
            Item::Trash => self.trash,
            Item::SnapRevisions => self.snap,
            Item::CrashReports => self.crash,
            Item::AptCache => self.apt,
            Item::Thumbnails => self.thumbnails,
        }
    }

    /// What an item is, or what happens without it. The items that cannot be
    /// switched off share one note.
    pub(crate) const fn item_note(&self, item: Item) -> &'static str {
        match item {
            Item::BrowserCache => self.browser_note,
            Item::AppCache => self.app_note,
            Item::Journal => self.journal_note,
            Item::RecentFiles => self.recent_note,
            Item::Trash => self.trash_note,
            Item::SnapRevisions => self.snap_note,
            Item::CrashReports | Item::AptCache | Item::Thumbnails => self.rest_note,
        }
    }

    pub(crate) const fn retention(&self, retention: Retention) -> &'static str {
        match retention {
            Retention::OneDay => self.one_day,
            Retention::SevenDays => self.seven_days,
            Retention::ThirtyDays => self.thirty_days,
        }
    }

    /// Number of entries in a list.
    pub(crate) fn count(&self, count: usize) -> Amount {
        Amount {
            number: count.to_string(),
            unit: match (self.language, count) {
                (Language::Korean, _) => "개",
                (Language::English, 1) => "item",
                (Language::English, _) => "items",
            },
        }
    }

    /// The same as [`Self::count`], the way it is written in a line.
    pub(crate) fn short_count(&self, count: usize) -> String {
        let Amount { number, unit } = self.count(count);
        match self.language {
            _ if count == 0 => self.empty.to_owned(),
            Language::Korean => format!("{number}{unit}"),
            Language::English => format!("{number} {unit}"),
        }
    }

    /// Tells that some items could be switched on.
    pub(crate) fn switched_off(&self, count: usize) -> String {
        match (self.language, count) {
            (Language::Korean, _) => format!("꺼 둔 항목이 {count}개 있습니다."),
            (Language::English, 1) => "1 item is switched off.".to_owned(),
            (Language::English, _) => format!("{count} items are switched off."),
        }
    }

    /// Tells that an item could be bigger without some open programs. It has to
    /// fit into one line, and the main screen names all of them.
    pub(crate) fn close_first(&self, programs: &[Program]) -> String {
        match (self.language, programs) {
            (Language::Korean, [program]) => {
                let particle = particle(programs, "을", "를");
                let name = program.name();
                format!("{name}{particle} 닫으면 더 정리할 수 있습니다.")
            }
            (Language::Korean, _) => {
                format!("앱 {}개를 닫으면 더 정리할 수 있습니다.", programs.len())
            }
            (Language::English, [program]) => {
                format!("Close {} to clean up more.", program.name())
            }
            (Language::English, _) => {
                format!("Close {} apps to clean up more.", programs.len())
            }
        }
    }

    /// What closing the open programs would free.
    pub(crate) fn close_programs(&self, programs: &[Program], bytes: u64) -> String {
        let size = size(bytes);
        let names = self.names(programs);
        match self.language {
            Language::Korean => {
                let particle = particle(programs, "을", "를");
                format!("{names}{particle} 닫으면 {size}를 더 정리할 수 있습니다.")
            }
            Language::English => format!("Close {names} to free up {size} more."),
        }
    }

    /// Why the cache of some programs is still there.
    pub(crate) fn open_programs(&self, programs: &[Program]) -> String {
        let names = self.names(programs);
        match self.language {
            Language::Korean => {
                let particle = particle(programs, "이", "가");
                format!("{names}{particle} 열려 있어 임시 파일을 남겨 두었습니다.")
            }
            Language::English => {
                let verb = if programs.len() == 1 { "is" } else { "are" };
                format!("{names} {verb} open, so the temporary files were left alone.")
            }
        }
    }

    fn names(&self, programs: &[Program]) -> String {
        let names: Vec<&str> = programs.iter().map(|program| program.name()).collect();
        match (self.language, names.split_last()) {
            (Language::English, Some((last, others))) if !others.is_empty() => {
                format!("{} and {last}", others.join(", "))
            }
            _ => names.join(", "),
        }
    }
}

/// Picks the particle that follows the last name when it is read aloud.
fn particle(programs: &[Program], closed: &'static str, open: &'static str) -> &'static str {
    match programs.last() {
        Some(Program::Chrome | Program::Chromium | Program::Slack) => closed,
        Some(
            Program::Firefox
            | Program::Edge
            | Program::Brave
            | Program::Discord
            | Program::Thunderbird
            | Program::VsCode,
        )
        | None => open,
    }
}

/// Puts a value into a text.
pub(crate) fn with(text: &str, value: &str) -> String {
    text.replacen("{}", value, 1)
}

/// A number and what it counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Amount {
    pub(crate) number: String,
    pub(crate) unit: &'static str,
}

/// Size in the units that the file manager of Ubuntu uses.
pub(crate) fn amount(bytes: u64) -> Amount {
    const KILO: u64 = 1000;
    const MEGA: u64 = KILO * 1000;
    const GIGA: u64 = MEGA * 1000;
    const TERA: u64 = GIGA * 1000;
    let rounded = |unit: u64| bytes.saturating_add(unit / 2) / unit;
    let decimal = |unit: u64| {
        let hundredths = rounded(unit / 100);
        if hundredths >= 1000 {
            let tenths = rounded(unit / 10);
            format!("{}.{}", tenths / 10, tenths % 10)
        } else {
            format!("{}.{:02}", hundredths / 100, hundredths % 100)
        }
    };
    let (number, unit) = if rounded(GIGA / 10) >= 10_000 {
        (decimal(TERA), "TB")
    } else if rounded(MEGA) >= 1000 {
        (decimal(GIGA), "GB")
    } else if bytes == 0 || bytes.div_ceil(KILO) >= 1000 {
        (rounded(MEGA).to_string(), "MB")
    } else {
        (bytes.div_ceil(KILO).to_string(), "KB")
    };
    Amount { number, unit }
}

/// The same as [`amount`], the way it is written in a line.
pub(crate) fn size(bytes: u64) -> String {
    let Amount { number, unit } = amount(bytes);
    format!("{number} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_should_be_short_and_never_read_1000() {
        for (bytes, expected) in [
            (0, "0 MB"),
            (1, "1 KB"),
            (4096, "5 KB"),
            (998_500, "999 KB"),
            (999_500, "1 MB"),
            (953_200_000, "953 MB"),
            (999_500_000, "1.00 GB"),
            (1_078_000_000, "1.08 GB"),
            (9_994_999_999, "9.99 GB"),
            (9_995_000_000, "10.0 GB"),
            (23_450_000_000, "23.5 GB"),
            (999_949_999_999, "999.9 GB"),
            (999_950_000_000, "1.00 TB"),
            (1_500_000_000_000, "1.50 TB"),
            (12_340_000_000_000, "12.3 TB"),
        ] {
            assert_eq!(size(bytes), expected, "{bytes} bytes");
        }
    }

    #[test]
    fn of_locale_should_know_korean() {
        for (locale, language) in [
            ("ko_KR.UTF-8", Language::Korean),
            ("ko", Language::Korean),
            ("en_US.UTF-8", Language::English),
            ("kok_IN", Language::English),
            ("C.UTF-8", Language::English),
            ("", Language::English),
        ] {
            assert_eq!(Language::of_locale(locale), language, "{locale:?}");
        }
    }

    #[test]
    fn texts_should_use_plain_words() {
        for language in Language::ALL {
            for text in language.strings().all() {
                let lower = text.to_lowercase();
                for word in ["apt", "journal", "cache", "snap", "캐시", "root"] {
                    assert!(!lower.contains(word), "{text:?} contains {word}");
                }
            }
        }
    }

    #[test]
    fn korean_texts_should_keep_one_tone() {
        for text in KOREAN.all() {
            for ending in ["요.", "요?", "세요", "해요", "까요"] {
                assert!(!text.contains(ending), "{text:?} contains {ending}");
            }
            assert!(!text.ends_with('요'), "{text:?}");
        }
    }

    #[test]
    fn values_should_have_a_place_in_both_languages() {
        for (korean, english) in KOREAN.all().into_iter().zip(ENGLISH.all()) {
            assert_eq!(
                korean.matches("{}").count(),
                english.matches("{}").count(),
                "{korean:?} and {english:?}"
            );
        }
    }

    #[test]
    fn programs_should_get_the_right_particle() {
        assert_eq!(
            KOREAN.close_programs(&[Program::Firefox, Program::Chrome], 763_000_000),
            "Firefox, Chrome을 닫으면 763 MB를 더 정리할 수 있습니다.",
            "the last name decides"
        );
        assert_eq!(
            KOREAN.open_programs(&[Program::Edge]),
            "Edge가 열려 있어 임시 파일을 남겨 두었습니다.",
            "no final consonant"
        );
        assert_eq!(
            KOREAN.close_first(&[Program::Slack]),
            "Slack을 닫으면 더 정리할 수 있습니다.",
            "apps too"
        );
        assert_eq!(
            KOREAN.close_first(&[Program::VsCode, Program::Slack]),
            "앱 2개를 닫으면 더 정리할 수 있습니다.",
            "the list has no room for more names"
        );
    }

    #[test]
    fn english_lists_of_programs_should_end_with_and() {
        let programs = [Program::Firefox, Program::Chrome, Program::Slack];
        for (count, expected) in [
            (1, "Close Firefox to free up 5 MB more."),
            (2, "Close Firefox and Chrome to free up 5 MB more."),
            (3, "Close Firefox, Chrome and Slack to free up 5 MB more."),
        ] {
            let sentence = ENGLISH.close_programs(&programs[..count], 5_000_000);
            assert_eq!(sentence, expected, "{count} programs");
        }
    }
}
