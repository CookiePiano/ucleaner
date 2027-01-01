//! How the app looks.

use iced::widget::{
    button, column, container, mouse_area, opaque, right, row, scrollable, space, stack, text,
};
use iced::{Center, Element, Fill, FillPortion, Padding, Pixels};
use ucleaner_core::{Item, Retention, Scan};

use crate::app::{App, Message, Panel, Phase};
use crate::i18n::{Amount, Language, size};
use crate::icon::Icon;
use crate::page::{Action, Page, is_known, worth_closing};
use crate::progress;
use crate::settings::Appearance;
use crate::style::{self, Choice, Raised, Tone};

/// Size of a new window. The whole list fits into it.
pub(crate) const WINDOW: iced::Size = iced::Size::new(440.0, 462.0);
/// The list stays readable in a wide window.
const WIDEST: f32 = 520.0;
/// Size of the big button.
const BUTTON: [f32; 2] = [232.0, 56.0];
/// Space between the page and the edge of the window.
const MARGIN: f32 = 24.0;

impl App {
    pub(crate) fn view(&self) -> Element<'_, Message> {
        let content = match &self.phase {
            Phase::Ready(scan) if self.is_list_open => self.list(scan),
            Phase::Cleaning(_) => self.main(),
            Phase::Scanning { .. } | Phase::Ready(_) | Phase::Done { .. } => {
                let panel = self.panel.map(|panel| self.panel(panel));
                stack![self.main(), settings_button()].push(panel).into()
            }
        };
        container(content)
            .width(Fill)
            .height(Fill)
            .style(style::surface)
            .into()
    }

    /// One number, one sentence, one button, and small lines at the bottom.
    fn main(&self) -> Element<'_, Message> {
        let Some(page) = self.page() else {
            return space().into();
        };
        let middle = self.middle(&page);
        let notes = page.notes.into_iter().map(|(tone, note)| {
            let font = match tone {
                Tone::Loud => style::BOLD,
                Tone::Quiet => style::REGULAR,
            };
            text(note)
                .size(13)
                .line_height(Pixels(18.0))
                .font(font)
                .align_x(Center)
                .style(style::tone(tone))
                .into()
        });
        let notes = column(notes).spacing(4).width(Fill).align_x(Center);
        column![
            space().height(34),
            space().height(Fill),
            middle,
            space().height(Fill),
            scrolling(notes.padding(Padding::from([0.0, MARGIN]))),
        ]
        .align_x(Center)
        .padding(Padding::default().bottom(MARGIN))
        .into()
    }

    fn middle(&self, page: &Page) -> Element<'static, Message> {
        let font = match page.tone {
            Tone::Loud => style::BOLD,
            Tone::Quiet => style::MEDIUM,
        };
        let sentence = text(page.sentence)
            .size(17)
            .line_height(Pixels(24.0))
            .font(font)
            .style(style::tone(page.tone));
        let action = match &page.action {
            Action::Press(weight, label, _) => {
                let label = text(*label).size(18).font(style::BOLD);
                let button = button(container(label).center(Fill))
                    .width(Fill)
                    .height(Fill)
                    .padding(0)
                    .style(style::big_button(*weight))
                    .on_press_maybe(page.press());
                match weight {
                    style::Weight::Main => raised(button, Raised::Button),
                    style::Weight::Plain => {
                        container(button).padding(Raised::Button.reach()).into()
                    }
                }
            }
            Action::Wait(goal) => container(progress::line(*goal, self.motion))
                .center_y(Fill)
                .padding(Raised::Button.reach())
                .into(),
        };
        let reach = Raised::Button.reach();
        let [width, height] = BUTTON;
        let link = page.link.clone().map(|(label, message)| {
            button(container(text(label).font(style::BOLD)).center_y(Fill))
                .height(Fill)
                .padding([0, 12])
                .style(style::text_button)
                .on_press_maybe((!page.is_locked).then_some(message))
        });
        column![
            container(page.amount.as_ref().map(number)).height(84),
            space().height(23),
            sentence,
            space().height(40.0 - reach.top),
            container(action)
                .width(width + reach.left + reach.right)
                .height(height + reach.top + reach.bottom),
            space().height(14.0 - reach.bottom),
            container(link).height(36),
        ]
        .align_x(Center)
        .into()
    }

    /// Everything that can be switched on and off.
    fn list<'a>(&'a self, scan: &'a Scan) -> Element<'a, Message> {
        let strings = self.strings();
        let total = self.bytes(scan, &self.plan(scan));
        let header = row![
            icon_button(Icon::Back, Message::Dismiss),
            text(strings.choose).size(18).font(style::BOLD).width(Fill),
            text(size(total)).size(18).font(style::BOLD),
        ]
        .spacing(4)
        .height(54)
        .align_y(Center)
        .padding(Padding::default().left(12).right(MARGIN));
        let mut rows = column![];
        for item in Item::ALL.into_iter().filter(|item| is_known(*item, scan)) {
            rows = rows.push(line()).push(self.item(scan, item));
            if item == Item::Journal && self.settings.includes(item) {
                rows = rows.push(self.retention());
            }
        }
        let rows = rows.push(line()).push(self.rest(scan));
        let list = column![header, scrolling(rows)].max_width(WIDEST);
        container(list).center_x(Fill).into()
    }

    /// A row with a switch. Pressing anything in it is enough.
    fn item(&self, scan: &Scan, item: Item) -> Element<'static, Message> {
        let strings = self.strings();
        let is_on = self.settings.includes(item);
        let tone = if is_on { Tone::Loud } else { Tone::Quiet };
        let amount = match (item, scan.bytes(item, self.settings.retention)) {
            (Item::RecentFiles, _) => strings.short_count(scan.recent),
            (_, 0) => strings.empty.to_owned(),
            (_, bytes) => size(bytes),
        };
        let note = match worth_closing(scan.programs_of(item)) {
            Some((programs, _)) => strings.close_first(&programs),
            None => strings.item_note(item).to_owned(),
        };
        let cannot_be_undone = matches!(item, Item::Trash | Item::SnapRevisions);
        let note_tone = if is_on && cannot_be_undone {
            Tone::Loud
        } else {
            Tone::Quiet
        };
        let row = item_row(
            [(strings.item(item).to_owned(), tone), (note, note_tone)],
            (amount, tone),
            switch(is_on.into()),
        );
        button(row)
            .padding(0)
            .style(style::row_button)
            .on_press(Message::Choose(item, !is_on))
            .into()
    }

    /// The items that are always cleaned, in one row.
    fn rest(&self, scan: &Scan) -> Element<'static, Message> {
        let strings = self.strings();
        let bytes = Item::ALL
            .into_iter()
            .filter(|item| !item.is_optional())
            .map(|item| scan.bytes(item, self.settings.retention))
            .sum();
        let amount = match bytes {
            0 => strings.empty.to_owned(),
            bytes => size(bytes),
        };
        let always = text(strings.always)
            .size(13)
            .style(style::tone(Tone::Quiet));
        item_row(
            [
                (strings.rest.to_owned(), Tone::Loud),
                (strings.rest_note.to_owned(), Tone::Quiet),
            ],
            (amount, Tone::Loud),
            container(always).center_x(SWITCH[0]).into(),
        )
    }

    /// How many days of the logs stay.
    fn retention(&self) -> Element<'static, Message> {
        let strings = self.strings();
        let choices = Retention::ALL.map(|retention| {
            let choice = Choice::from(retention == self.settings.retention);
            let label = text(strings.retention(retention))
                .size(13)
                .font(style::BOLD);
            button(container(label).center_y(Fill))
                .height(28)
                .padding([0, 11])
                .style(style::choice_button(choice))
                .on_press(Message::Keep(retention))
                .into()
        });
        row![
            text(strings.keep).size(13).style(style::tone(Tone::Quiet)),
            space().width(3),
        ]
        .extend(choices)
        .spacing(2)
        .height(36)
        .padding(Padding::from([0.0, MARGIN]).bottom(8))
        .align_y(Center)
        .into()
    }

    /// Something small above everything else.
    fn panel(&self, panel: Panel) -> Element<'static, Message> {
        let content = match panel {
            Panel::Settings => self.choices(),
            Panel::About => self.about(),
        };
        let card = container(content)
            .width(256)
            .padding(Padding::from(16).bottom(8))
            .style(style::card);
        opaque(
            mouse_area(
                right(opaque(raised(card, Raised::Card)))
                    .height(Fill)
                    .padding(Padding::default().top(51.0 - Raised::Card.reach().top)),
            )
            .on_press(Message::Show(None)),
        )
    }

    /// Language and colours.
    fn choices(&self) -> Element<'static, Message> {
        let strings = self.strings();
        let choice = |label: &'static str, is_current: bool, message: Message| {
            button(container(text(label).size(14).font(style::BOLD)).center(Fill))
                .width(FillPortion(1))
                .height(36)
                .padding(0)
                .style(style::choice_button(Choice::from(is_current)))
                .on_press(message)
                .into()
        };
        let group = |label: &'static str, choices: Vec<Element<'static, Message>>| {
            let label = text(label)
                .size(13)
                .font(style::BOLD)
                .style(style::tone(Tone::Quiet));
            column![label, row(choices).spacing(2)].spacing(6)
        };
        let languages = Language::ALL.map(|language| {
            let is_current = language == strings.language();
            choice(language.name(), is_current, Message::Speak(language))
        });
        let looks = [
            (Appearance::System, strings.automatic),
            (Appearance::Light, strings.light),
            (Appearance::Dark, strings.dark),
        ]
        .map(|(look, label)| {
            let is_current = look == self.settings.appearance;
            choice(label, is_current, Message::Look(look))
        });
        column![
            group(strings.speech, languages.into()),
            space().height(14),
            group(strings.appearance, looks.into()),
            space().height(14),
            hairline(),
            space().height(6),
            footer(
                text(concat!("UCleaner ", env!("CARGO_PKG_VERSION"))),
                strings.about,
                Panel::About
            ),
        ]
        .into()
    }

    /// Name, version and licenses.
    fn about(&self) -> Element<'static, Message> {
        let strings = self.strings();
        let note = |note: &'static str| {
            text(note)
                .size(13)
                .line_height(Pixels(20.0))
                .style(style::tone(Tone::Quiet))
        };
        column![
            text(concat!("UCleaner ", env!("CARGO_PKG_VERSION"))).font(style::BOLD),
            space().height(6),
            note(strings.about_license),
            note(strings.about_parts),
            note(strings.about_canonical),
            space().height(14),
            hairline(),
            space().height(6),
            footer(text(""), strings.back, Panel::Settings),
        ]
        .into()
    }
}

/// The last line of a card, with the way to another one.
fn footer(
    label: text::Text<'static>,
    target: &'static str,
    panel: Panel,
) -> Element<'static, Message> {
    let button = button(container(text(target).size(14).font(style::BOLD)).center_y(Fill))
        .height(36)
        .padding([0, 10])
        .style(style::text_button)
        .on_press(Message::Show(Some(panel)));
    row![
        label.size(13).width(Fill).style(style::tone(Tone::Quiet)),
        button
    ]
    .align_y(Center)
    .into()
}

/// A big number and its unit on the same baseline.
fn number(amount: &Amount) -> Element<'static, Message> {
    // Big digits need less space between them than the font leaves.
    let digits = amount.number.chars().map(|digit| {
        text(digit)
            .size(80)
            .line_height(Pixels(84.0))
            .font(style::BOLD)
            .into()
    });
    let unit = text(amount.unit)
        .size(31)
        .line_height(Pixels(42.0))
        .font(style::BOLD);
    row![
        row(digits).spacing(-2.8),
        container(unit).padding(Padding::default().top(38.4)),
    ]
    .spacing(7)
    .into()
}

/// Two lines of text, an amount and something at the end.
fn item_row(
    texts: [(String, Tone); 2],
    (amount, amount_tone): (String, Tone),
    end: Element<'static, Message>,
) -> Element<'static, Message> {
    let [(name, name_tone), (note, note_tone)] = texts;
    let note_font = match note_tone {
        Tone::Loud => style::BOLD,
        Tone::Quiet => style::REGULAR,
    };
    row![
        column![
            text(name)
                .line_height(Pixels(20.0))
                .font(style::BOLD)
                .style(style::tone(name_tone)),
            text(note)
                .size(13)
                .line_height(Pixels(18.0))
                .font(note_font)
                .style(style::tone(note_tone)),
        ]
        .width(Fill),
        text(amount)
            .size(14.5)
            .font(style::BOLD)
            .style(style::tone(amount_tone)),
        end,
    ]
    .spacing(14)
    .align_y(Center)
    .padding(Padding::from([7.0, MARGIN]))
    .into()
}

const SWITCH: [f32; 2] = [42.0, 26.0];

fn switch(choice: Choice) -> Element<'static, Message> {
    let [width, height] = SWITCH;
    let knob = match choice {
        Choice::Current => 20.0,
        Choice::Other => 16.0,
    };
    let gap = (height - knob) / 2.0;
    let left = match choice {
        Choice::Current => width - knob - gap,
        Choice::Other => gap,
    };
    container(
        container(space())
            .width(knob)
            .height(knob)
            .style(style::knob(choice)),
    )
    .width(width)
    .height(height)
    .padding(Padding::from(gap).left(left))
    .style(style::track(choice))
    .into()
}

fn settings_button<'a>() -> Element<'a, Message> {
    right(icon_button(
        Icon::Settings,
        Message::Show(Some(Panel::Settings)),
    ))
    .padding(Padding::default().top(8).right(10))
    .into()
}

fn icon_button<'a>(icon: Icon, message: Message) -> Element<'a, Message> {
    button(container(icon.view(20.0)).center(Fill))
        .width(40)
        .height(40)
        .padding(0)
        .style(style::text_button)
        .on_press(message)
        .into()
}

/// Puts a soft shadow around something.
///
/// The shadows of iced 0.14 cannot be used. Its software renderer neither clips
/// them nor knows that they belong to the area that has to be drawn again, so
/// they would grow darker whenever something above them changes.
fn raised<'a>(content: impl Into<Element<'a, Message>>, kind: Raised) -> Element<'a, Message> {
    let reach = kind.reach();
    let part = |side: f32| side / f32::from(Raised::LAYERS);
    let step = Padding {
        top: part(reach.top),
        right: part(reach.right),
        bottom: part(reach.bottom),
        left: part(reach.left),
    };
    (0..Raised::LAYERS).fold(content.into(), |inner, layer| {
        container(inner)
            .padding(step)
            .style(kind.layer(layer))
            .into()
    })
}

fn hairline<'a>() -> Element<'a, Message> {
    container(space())
        .width(Fill)
        .height(1)
        .style(style::line)
        .into()
}

/// A line between two rows of the list.
fn line<'a>() -> Element<'a, Message> {
    container(hairline())
        .padding(Padding::from([0.0, MARGIN]))
        .into()
}

/// Scrolls the content if there is too little space for it.
fn scrolling<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6)
                .scroller_width(6)
                .margin(3),
        ))
        .width(Fill)
        .style(style::scroll)
        .into()
}
