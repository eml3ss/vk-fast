//! The tags under the library's header, in one row that slides like Home's
//! carousels when it does not fit. Picking a kind hides the others behind a
//! reset button; playlists also offer "Created by you", which joins their tag
//! once picked.
//!
//! Every tag knows where it is, how strongly it shows and how far it is
//! picked. A pick moves all of them at once from what is on screen to the new
//! row, and one made mid-way turns them from where they are.
use eframe::egui::{self, Color32, FontId, Rect, Sense};

use crate::{
    i18n::Language,
    ui::{
        carousel,
        flow::Motion,
        icons::{self, Icon},
        nav_pill::blend,
        playlist_ui::LibraryFilter,
        theme,
    },
};

pub const HEIGHT: f32 = 28.0;
const GAP: f32 = 6.0;
/// Room on either side of a tag's text.
const PADDING: f32 = 12.0;
/// How far a joined tag goes under the one it joins: as far as that one's end
/// is round.
const UNDER: f32 = HEIGHT * 0.5;
/// Between the end of the tag above and a joined one's text.
const JOINED_PADDING: f32 = 8.0;
const ROW: &str = "library-tags";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tag {
    Reset,
    Kind(LibraryFilter),
    Own,
}

const TAGS: [Tag; 5] = [
    Tag::Reset,
    Tag::Kind(LibraryFilter::Playlists),
    Tag::Kind(LibraryFilter::Albums),
    Tag::Kind(LibraryFilter::Artists),
    Tag::Own,
];
const RESET: usize = 0;
const PLAYLISTS: usize = 1;
const OWN: usize = 4;

/// One tag as it is drawn, from the left end of the row.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pill {
    x: f32,
    width: f32,
    /// Where its text starts in it.
    text: f32,
    shown: f32,
    picked: f32,
}

impl Pill {
    fn towards(self, to: Self, share: f32) -> Self {
        let at = |from: f32, to: f32| egui::lerp(from..=to, share);
        Self {
            x: at(self.x, to.x),
            width: at(self.width, to.width),
            text: at(self.text, to.text),
            shown: at(self.shown, to.shown),
            picked: at(self.picked, to.picked),
        }
    }
}

/// What the library has to filter.
#[derive(Clone, Copy)]
pub struct Present {
    pub playlists: bool,
    pub albums: bool,
    pub artists: bool,
    /// Playlists this account created.
    pub own: bool,
}

#[derive(Default)]
pub struct Tags {
    /// From the row before the last pick (0) to the one after it (1).
    motion: Motion<(Option<LibraryFilter>, bool)>,
    from: [Pill; 5],
    now: [Pill; 5],
    /// The kind picked last, above the others.
    top: Option<LibraryFilter>,
}

/// The row with this picked, not slid, and which of its tags are there.
/// Those that are not have no place.
fn row(
    picked: (Option<LibraryFilter>, bool),
    present: [bool; 5],
    texts: [f32; 5],
) -> [Option<Pill>; 5] {
    let mut row = [None; 5];
    let mut x = 0.0;
    for index in 0..TAGS.len() {
        if !present[index] {
            continue;
        }
        let mut pill = Pill {
            x,
            width: texts[index] + 2.0 * PADDING,
            text: PADDING,
            shown: 1.0,
            picked: 0.0,
        };
        match TAGS[index] {
            Tag::Reset => pill.width = HEIGHT,
            Tag::Kind(kind) => pill.picked = f32::from(u8::from(picked.0 == Some(kind))),
            Tag::Own if picked.1 => {
                pill.x = x - GAP - UNDER;
                pill.text = UNDER + JOINED_PADDING;
                pill.width = pill.text + texts[index] + PADDING;
                pill.picked = 1.0;
            }
            Tag::Own => {}
        }
        x = pill.x + pill.width + GAP;
        row[index] = Some(pill);
    }
    row
}

impl Tags {
    /// Draws them; a click changes `filter` and `own`.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        language: Language,
        present: Present,
        filter: &mut Option<LibraryFilter>,
        own: &mut bool,
    ) {
        let kinds = [present.playlists, present.albums, present.artists];
        if filter.is_none() && kinds.iter().filter(|present| **present).count() < 2 {
            return;
        }
        let there = TAGS.map(|tag| match (tag, *filter) {
            (Tag::Reset, picked) => picked.is_some(),
            (Tag::Kind(kind), Some(picked)) => kind == picked,
            (Tag::Kind(kind), None) => kinds[kind as usize],
            (Tag::Own, picked) => present.own && picked == Some(LibraryFilter::Playlists),
        });
        let labels = TAGS.map(|tag| match tag {
            Tag::Reset => language.text("Сбросить фильтр", "Clear filter"),
            Tag::Kind(LibraryFilter::Playlists) => language.text("Плейлисты", "Playlists"),
            Tag::Kind(LibraryFilter::Albums) => language.text("Альбомы", "Albums"),
            Tag::Kind(LibraryFilter::Artists) => language.text("Исполнители", "Artists"),
            Tag::Own => language.text("Созданные вами", "By you"),
        });
        // Laid out in the placeholder colour: a fixed colour here would win
        // over the one picked for the fill below.
        let texts = labels.map(|label| {
            ui.painter().layout_no_wrap(
                label.to_owned(),
                FontId::proportional(13.0),
                Color32::PLACEHOLDER,
            )
        });
        let widths = std::array::from_fn(|index| texts[index].size().x);
        let row = row((*filter, *own), there, widths);
        let spans: Vec<(f32, f32)> = row
            .iter()
            .flatten()
            .map(|pill| (pill.x, pill.width))
            .collect();

        let goal = (*filter, *own);
        if self.motion.on_screen(ui.ctx()) && self.motion.goal != goal {
            self.from = self.now;
            self.motion.at = 0.0;
            // The tags go from where they are on screen: a row slid aside
            // starts over at once, not on a way of its own.
            carousel::stand(ui, ROW, &spans);
        }
        self.top = filter.or(self.top);
        let share = self.motion.advance(ui.ctx(), goal, 1.0);
        let mut clicked = None;
        carousel::sliding_row(
            ui,
            ROW,
            &spans,
            HEIGHT,
            HEIGHT * 0.5,
            language,
            |ui, place, slid, clip| {
                self.now = self.pills(row, slid, share);
                // The kind picked goes over the others on its way, and "By
                // you" comes out from under it.
                let under = |tag: &usize| match TAGS[*tag] {
                    Tag::Kind(kind) => 2 * u8::from(self.top == Some(kind)),
                    Tag::Own => 1,
                    Tag::Reset => 3,
                };
                let mut order = [0, 1, 2, 3, 4];
                order.sort_by_key(under);
                for index in order {
                    let pill = self.now[index];
                    if pill.shown <= 0.0 {
                        continue;
                    }
                    let rect = Rect::from_min_size(
                        place.min + egui::vec2(pill.x, 0.0),
                        egui::vec2(pill.width, HEIGHT),
                    );
                    if !rect.intersects(clip) {
                        continue;
                    }
                    // Not while it is hardly there: a second click on a tag
                    // would hit the one taking its place.
                    let live = there[index] && pill.shown > 0.5;
                    let response = ui.interact(
                        if live {
                            rect.intersect(clip)
                        } else {
                            Rect::NOTHING
                        },
                        ui.id().with(("library-tag", index)),
                        if live { Sense::click() } else { Sense::hover() },
                    );
                    let hovered = live && (response.hovered() || response.has_focus());
                    paint(ui, clip, rect, pill, TAGS[index], &texts[index], hovered);
                    if !live {
                        continue;
                    }
                    response.widget_info(|| match TAGS[index] {
                        Tag::Reset => {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, labels[index])
                        }
                        _ => egui::WidgetInfo::selected(
                            egui::WidgetType::Checkbox,
                            true,
                            row[index].is_some_and(|pill| pill.picked > 0.0),
                            labels[index],
                        ),
                    });
                    let mut response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if index == RESET {
                        response = response.on_hover_text(labels[index]);
                    }
                    if response.clicked() {
                        clicked = Some(TAGS[index]);
                    }
                }
            },
        );
        match clicked {
            // The selected tag also clears the filter, like the reset button.
            Some(Tag::Reset | Tag::Kind(_)) if filter.is_some() => {
                *filter = None;
                *own = false;
            }
            Some(Tag::Kind(kind)) => {
                *filter = Some(kind);
                *own = false;
            }
            Some(Tag::Own) => *own = !*own,
            _ => {}
        }
        if clicked.is_some() {
            ui.ctx().request_repaint();
        }
        ui.add_space(8.0);
    }

    /// Every tag on its way to its place in `row`, which is `slid` aside.
    fn pills(&self, row: [Option<Pill>; 5], slid: f32, share: f32) -> [Pill; 5] {
        let placed = row.map(|pill| {
            pill.map(|pill| Pill {
                x: pill.x - slid,
                ..pill
            })
        });
        std::array::from_fn(|index| {
            let from = self.from[index];
            let to = placed[index].unwrap_or(match placed[PLAYLISTS] {
                // Back under the tag it belongs to.
                Some(playlists) if index == OWN => Pill {
                    x: playlists.x,
                    width: playlists.width,
                    text: PADDING,
                    ..Pill::default()
                },
                // A tag that goes fades where it is.
                _ => Pill {
                    shown: 0.0,
                    picked: 0.0,
                    ..from
                },
            });
            from.towards(to, share)
        })
    }
}

/// A tag's fill: the theme's own control colours, and the accent as far as it
/// is picked. The joined one is a shade behind the tag it joins.
fn paint(
    ui: &egui::Ui,
    clip: Rect,
    rect: Rect,
    pill: Pill,
    tag: Tag,
    text: &std::sync::Arc<egui::Galley>,
    hovered: bool,
) {
    let widgets = &ui.visuals().widgets;
    let usual = if hovered {
        widgets.hovered.bg_fill
    } else {
        widgets.inactive.bg_fill
    };
    let (picked, on_picked) = if tag == Tag::Own {
        let behind = |share| blend(theme::accent(), theme::panel(), share);
        (behind(if hovered { 0.25 } else { 0.4 }), behind(0.4))
    } else if hovered {
        let bright = theme::accent_tone(Color32::from_rgb(72, 132, 216));
        // Judged on the accent itself, so hovering never flips the label.
        (bright, theme::accent())
    } else {
        (theme::accent(), theme::accent())
    };
    // White (or the theme's `on_primary`) on the accent, the usual text on a
    // control, each switched where it would not read.
    let color = blend(
        theme::on_fill(usual, crate::ui::palette::current().text),
        theme::on_fill(on_picked, Color32::WHITE),
        pill.picked,
    )
    .gamma_multiply(pill.shown);
    let fill = blend(usual, picked, pill.picked).gamma_multiply(pill.shown);
    let painter = ui.painter().with_clip_rect(clip);
    painter.rect_filled(rect, HEIGHT * 0.5, fill);
    if tag == Tag::Reset {
        icons::paint(&painter, rect.shrink(8.0), Icon::Close, color);
        return;
    }
    painter.with_clip_rect(clip.intersect(rect)).galley(
        egui::pos2(
            rect.left() + pill.text,
            rect.center().y - text.size().y * 0.5,
        ),
        text.clone(),
        color,
    );
}

#[cfg(test)]
mod tests;
