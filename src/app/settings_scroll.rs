//! The settings are one page: the sections on the left scroll it to their
//! heading, and scrolling it by hand moves their highlight along.

use super::SettingsSection;
use crate::ui::animations::{self, Kind};
use eframe::egui::{self, emath::easing};

/// How far down the view the reading line is: the section whose heading
/// passed it last is the current one.
const READING_LINE: f32 = 0.25;

/// Where the page was drawn last.
struct Layout {
    frame: u64,
    /// The headings' tops from the top of the page.
    tops: [f32; SettingsSection::ALL.len()],
    content: f32,
    view: f32,
    offset: f32,
}

impl Layout {
    /// The offset that shows `section` from its heading, or the page's end.
    fn goal(&self, section: SettingsSection) -> f32 {
        self.tops[section as usize].clamp(0.0, self.end())
    }

    fn end(&self) -> f32 {
        (self.content - self.view).max(0.0)
    }

    /// The section being read. Towards the page's end the line goes down to
    /// the bottom of the view, so the last short sections get their turn.
    fn section(&self) -> SettingsSection {
        let left = (self.end() - self.offset).max(0.0);
        let line = self.offset + self.view - left.min(self.view * (1.0 - READING_LINE));
        SettingsSection::ALL
            .into_iter()
            .rev()
            .find(|section| self.tops[*section as usize] <= line)
            .unwrap_or_default()
    }
}

/// On the way to a section, or resting on it until the page is scrolled.
struct Jump {
    from: f32,
    started: f64,
    arrived: bool,
}

#[derive(Default)]
pub(super) struct SettingsScroll {
    layout: Option<Layout>,
    /// The section the page last followed: another one chosen elsewhere
    /// (history, a link into the settings) is jumped to.
    followed: Option<SettingsSection>,
    jump: Option<Jump>,
    /// The offset set for this frame.
    set: Option<f32>,
}

impl SettingsScroll {
    /// A section was clicked: go there, even if it is the current one.
    pub fn go(&mut self, ctx: &egui::Context) {
        self.jump = Some(Jump {
            from: self.layout.as_ref().map_or(0.0, |layout| layout.offset),
            started: ctx.input(|input| input.time),
            // A page not on screen (the search was) has nowhere to glide from.
            arrived: self.fresh(ctx).is_none(),
        });
        self.followed = None;
        ctx.request_repaint();
    }

    #[cfg(test)]
    pub fn position(&self) -> f32 {
        self.layout.as_ref().map_or(0.0, |layout| layout.offset)
    }

    /// The page as it was drawn in this frame's first pass or the last frame.
    fn fresh(&self, ctx: &egui::Context) -> Option<&Layout> {
        self.layout
            .as_ref()
            .filter(|layout| layout.frame + 1 >= ctx.cumulative_frame_nr())
    }

    /// Before the page is drawn: the offset to draw it at, if not its own.
    pub fn offset(&mut self, ctx: &egui::Context, section: SettingsSection) -> Option<f32> {
        self.set = None;
        if self.followed != Some(section) && self.jump.is_none() {
            self.jump = Some(Jump {
                from: 0.0,
                started: 0.0,
                arrived: true,
            });
        }
        let goal = self.fresh(ctx)?.goal(section);
        let jump = self.jump.as_mut()?;
        if self.followed == Some(section) && jump.arrived {
            return None;
        }
        self.followed = Some(section);
        if !jump.arrived {
            let elapsed = ctx.input(|input| input.time) - jump.started;
            let part = animations::progress(Kind::Selection, elapsed as f32);
            if part < 1.0 {
                ctx.request_repaint();
                self.set = Some(egui::lerp(jump.from..=goal, easing::cubic_out(part)));
                return self.set;
            }
            jump.arrived = true;
        }
        self.set = Some(goal);
        self.set
    }

    /// After the page is drawn: the section it shows now.
    pub fn drawn(
        &mut self,
        ctx: &egui::Context,
        section: SettingsSection,
        tops: [f32; SettingsSection::ALL.len()],
        output: &egui::scroll_area::ScrollAreaOutput<()>,
    ) -> SettingsSection {
        let layout = Layout {
            frame: ctx.cumulative_frame_nr(),
            tops,
            content: output.content_size.y,
            view: output.inner_rect.height(),
            offset: output.state.offset.y,
        };
        let before = self.layout.as_ref().map(|layout| layout.offset);
        let expected = self.set.or(before).map(|at| at.min(layout.end()));
        let moved = expected.is_none_or(|at| (at - layout.offset).abs() > 0.5);
        let shown = layout.section();
        self.layout = Some(layout);
        if self.followed != Some(section) {
            // Its place was not known before this pass: draw it again there.
            ctx.request_discard("settings section measured");
            ctx.request_repaint();
            return section;
        }
        // The section jumped to stays current until the page is scrolled by
        // hand, even where the page ends before its heading reaches the top.
        if self.jump.is_some() && !moved {
            return section;
        }
        self.jump = None;
        self.followed = Some(shown);
        if shown != section {
            // The sections on the left were drawn before the page.
            ctx.request_repaint();
        }
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(offset: f32) -> Layout {
        // Eight sections of 300 points, the last two of 60, in a 600 view.
        let tops = std::array::from_fn(|index| match index {
            7 => 1860.0,
            index => index as f32 * 300.0,
        });
        Layout {
            frame: 0,
            tops,
            content: 1920.0,
            view: 600.0,
            offset,
        }
    }

    #[test]
    fn every_section_gets_its_turn_from_the_top_to_the_end_of_the_page() {
        let mut seen = vec![layout(0.0).section()];
        for offset in 0..=1320 {
            let section = layout(offset as f32).section();
            if seen.last() != Some(&section) {
                seen.push(section);
            }
        }
        assert!(seen == SettingsSection::ALL);
    }

    #[test]
    fn a_section_too_near_the_end_goes_to_the_end() {
        let layout = layout(0.0);
        assert_eq!(layout.goal(SettingsSection::Interface), 300.0);
        assert_eq!(layout.goal(SettingsSection::About), 1320.0);
    }
}
