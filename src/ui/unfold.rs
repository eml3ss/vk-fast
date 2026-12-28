//! The left sidebar on its way between its icons alone and its full layout.
//!
//! The icons and covers have nearly the same places in both, so they glide
//! from the one to the other. The labels are laid out as in the full sidebar
//! from the start: the panel's edge uncovers them, and they fade, instead of
//! being cut short anew for every width.
use eframe::egui::{self, Align, Layout, Rect};

/// Room on either side of the rows: folded, and in the full layout.
pub const MARGINS: (f32, f32) = (12.0, 18.0);
/// Width of a row with only its icon, in the folded sidebar.
const ICON_ROW: f32 = 48.0;
/// The labels are gone while the sidebar is this little open: there is no
/// room for them.
const LABELS_FROM: f32 = 0.3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unfold {
    /// From the icons alone (0) to the full layout (1).
    share: f32,
    /// Width of a row in the full layout.
    row: f32,
    /// The sidebar's left edge.
    left: f32,
}

impl Default for Unfold {
    fn default() -> Self {
        Self::OPEN
    }
}

impl Unfold {
    pub const OPEN: Self = Self {
        share: 1.0,
        row: 0.0,
        left: 0.0,
    };

    /// `share` of the way to a full sidebar `width` wide, from the `left` edge.
    pub fn new(share: f32, width: f32, left: f32) -> Self {
        Self {
            share,
            row: width - 2.0 * MARGINS.1,
            left,
        }
    }

    pub fn margin(self) -> f32 {
        self.at(MARGINS.0, MARGINS.1)
    }

    pub fn is_open(self) -> bool {
        self.share >= 1.0
    }

    pub fn is_icons(self) -> bool {
        self.share <= 0.0
    }

    /// Something between its value beside the icons alone and its own in the
    /// full layout.
    pub fn at(self, icons: f32, open: f32) -> f32 {
        egui::lerp(icons..=open, self.share)
    }

    pub fn labels(self) -> f32 {
        ((self.share - LABELS_FROM) / (1.0 - LABELS_FROM)).clamp(0.0, 1.0)
    }

    /// The middle of a row's icon, `open` points from the row's left edge in
    /// the full layout and in the middle of the row without a label.
    pub fn icon_x(self, row: Rect, open: f32) -> f32 {
        if self.is_icons() {
            row.center().x
        } else if self.is_open() {
            row.left() + open
        } else {
            // Not from the row: in a scrolled list it stands on whole pixels,
            // and the icons would tremble on their way.
            self.left + self.at(MARGINS.0 + ICON_ROW * 0.5, MARGINS.1 + open)
        }
    }

    /// `row` as wide as it is in the full layout.
    pub fn whole(self, row: Rect) -> Rect {
        if self.is_open() {
            row
        } else {
            row.with_max_x(row.left() + self.row)
        }
    }

    /// A part of the sidebar only the full layout has, from the cursor down.
    /// It takes no room in `ui`.
    pub fn part(self, ui: &mut egui::Ui, salt: &'static str) -> egui::Ui {
        let room = ui.available_rect_before_wrap();
        let mut part = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(salt)
                .max_rect(self.whole(room))
                .layout(Layout::top_down(Align::Min)),
        );
        if !self.is_open() {
            part.set_clip_rect(cut(ui.clip_rect(), room));
            part.multiply_opacity(self.labels());
        }
        part
    }
}

/// `clip` without what is right of `row`.
pub fn cut(clip: Rect, row: Rect) -> Rect {
    clip.with_max_x(clip.right().min(row.right()))
}
