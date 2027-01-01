//! The thin line that shows how far the work is.

use std::time::{Duration, Instant};

use iced::widget::canvas::{self, Action, Canvas, Event, Path};
use iced::widget::{space, stack};
use iced::{Element, Fill, Point, Rectangle, Renderer, Size, Theme, mouse, window};

use crate::style;
use crate::work::Motion;

const HEIGHT: f32 = 6.0;
/// Time between two frames. Nothing else limits the frame rate of this renderer.
const FRAME: Duration = Duration::from_millis(16);
/// Time in which the line fills up if the work is faster than that.
const FILLING: Duration = Duration::from_millis(600);
/// Work that takes at least this long shows a full line before it ends.
pub(crate) const SHORTEST: Duration = Duration::from_millis(700);

/// What the line has to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Goal {
    /// Nobody knows how long it takes, so a strip moves through the line.
    Unknown,
    Percent(u8),
}

/// Draws the line as wide as the place it is in.
///
/// The drawing gets a layer of its own. The renderer of iced 0.14 mixes up
/// positions when a text appears where the same layer had a drawing before, and
/// then leaves the text out.
pub(crate) fn line<'a, Message: 'a>(goal: Goal, motion: Motion) -> Element<'a, Message> {
    let drawing = Canvas::new(Line { goal, motion }).width(Fill).height(Fill);
    stack![space().width(Fill).height(HEIGHT), drawing]
        .clip(true)
        .into()
}

#[derive(Debug)]
struct Line {
    goal: Goal,
    motion: Motion,
}

#[derive(Debug, Default)]
struct Pace {
    last: Option<Instant>,
    /// Filled part of the line.
    filled: f32,
    /// Seconds since the strip began to move.
    seconds: f32,
}

impl Line {
    /// Left and right end of the dark part, each between 0 and 1.
    fn ends(&self, pace: &Pace) -> (f32, f32) {
        match (self.goal, self.motion) {
            (Goal::Percent(percent), Motion::Reduced) => (0.0, f32::from(percent) / 100.0),
            (Goal::Percent(_), Motion::Full) => (0.0, pace.filled),
            (Goal::Unknown, Motion::Reduced) => (0.35, 0.65),
            (Goal::Unknown, Motion::Full) => {
                let left = (pace.seconds / 1.4).fract().mul_add(1.3, -0.3);
                (left.max(0.0), (left + 0.3).min(1.0))
            }
        }
    }
}

impl<Message> canvas::Program<Message> for Line {
    type State = Pace;

    fn update(
        &self,
        pace: &mut Pace,
        event: &Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let last = pace.last.replace(*now).unwrap_or(*now);
        // The line may have rested for a while, which must not look like a jump.
        let passed = now.saturating_duration_since(last).min(FRAME * 3);
        pace.seconds += passed.as_secs_f32();
        let is_moving = match self.goal {
            Goal::Unknown => self.motion == Motion::Full,
            Goal::Percent(percent) => {
                let goal = f32::from(percent) / 100.0;
                let step = passed.as_secs_f32() / FILLING.as_secs_f32();
                pace.filled = (pace.filled + step).min(goal);
                pace.filled < goal && self.motion == Motion::Full
            }
        };
        if is_moving {
            Some(Action::request_redraw_at(*now + FRAME))
        } else {
            pace.last = None;
            None
        }
    }

    fn draw(
        &self,
        pace: &Pace,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let [behind, ink] = style::progress(theme);
        let radius = (bounds.height / 2.0).into();
        let track = Path::rounded_rectangle(Point::ORIGIN, bounds.size(), radius);
        frame.fill(&track, behind);
        let (left, right) = self.ends(pace);
        let size = Size::new((right - left) * bounds.width, bounds.height);
        // Anything shorter than its round ends would not look round.
        if size.width >= bounds.height {
            let start = Point::new(left * bounds.width, 0.0);
            frame.fill(&Path::rounded_rectangle(start, size, radius), ink);
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use iced::widget::canvas::Program as _;

    use super::*;

    /// Lets the line move until it rests and yields the filled part over time.
    fn watch(line: &Line, pace: &mut Pace) -> Vec<f32> {
        let mut now = Instant::now();
        let mut filled = Vec::new();
        for _ in 0..1000 {
            let event = Event::Window(window::Event::RedrawRequested(now));
            let nowhere = Rectangle::with_size(Size::ZERO);
            let action: Option<Action<()>> =
                line.update(pace, &event, nowhere, mouse::Cursor::Unavailable);
            filled.push(line.ends(pace).1);
            if action.is_none() {
                return filled;
            }
            now += FRAME;
        }
        panic!("never rests");
    }

    #[test]
    fn the_line_should_move_smoothly_and_then_rest() {
        let mut pace = Pace::default();
        for percent in [50, 100] {
            let line = Line {
                goal: Goal::Percent(percent),
                motion: Motion::Full,
            };
            let filled = watch(&line, &mut pace);
            assert!(filled.is_sorted(), "never goes back: {filled:?}");
            let widest = filled.windows(2).map(|pair| pair[1] - pair[0]);
            assert!(widest.fold(0.0, f32::max) < 0.05, "no jump: {filled:?}");
            let end = filled.last().expect("has frames");
            let goal = f32::from(percent) / 100.0;
            assert!((end - goal).abs() < 0.001, "{end} is the goal");
        }
    }

    #[test]
    fn without_animations_the_line_should_jump_to_the_goal() {
        let line = Line {
            goal: Goal::Percent(40),
            motion: Motion::Reduced,
        };
        assert_eq!(watch(&line, &mut Pace::default()), [0.4], "one frame");
    }

    #[test]
    fn without_animations_the_strip_should_rest() {
        let line = Line {
            goal: Goal::Unknown,
            motion: Motion::Reduced,
        };
        assert_eq!(watch(&line, &mut Pace::default()).len(), 1, "one frame");
    }

    #[test]
    fn the_strip_should_stay_inside() {
        let line = Line {
            goal: Goal::Unknown,
            motion: Motion::Full,
        };
        for step in 0..300_u16 {
            let pace = Pace {
                seconds: f32::from(step) / 100.0,
                ..Pace::default()
            };
            let (left, right) = line.ends(&pace);
            assert!(0.0 <= left && left <= right && right <= 1.0, "{pace:?}");
        }
    }

    #[test]
    fn resuming_after_a_pause_should_not_jump() {
        let mut pace = Pace::default();
        let mut now = Instant::now();
        let nowhere = Rectangle::with_size(Size::ZERO);
        let first = Line {
            goal: Goal::Percent(50),
            motion: Motion::Full,
        };
        loop {
            let event = Event::Window(window::Event::RedrawRequested(now));
            let action: Option<Action<()>> =
                first.update(&mut pace, &event, nowhere, mouse::Cursor::Unavailable);
            if action.is_none() {
                break;
            }
            now += FRAME;
        }
        let resting = first.ends(&pace).1;

        // Simulate waiting 2 seconds for a slow task while the bar rests.
        now += Duration::from_secs(2);
        let second = Line {
            goal: Goal::Percent(100),
            motion: Motion::Full,
        };
        let event = Event::Window(window::Event::RedrawRequested(now));
        let _: Option<Action<()>> =
            second.update(&mut pace, &event, nowhere, mouse::Cursor::Unavailable);
        let after_resume = second.ends(&pace).1;

        assert!(
            after_resume - resting < 0.05,
            "first frame after resting jumped from {resting} to {after_resume}"
        );
    }
}
