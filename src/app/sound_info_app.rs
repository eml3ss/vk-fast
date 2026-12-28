//! The playing track's quality after its title ("320 MP3", "FLAC") and the
//! details of its sound shown when the pointer rests on it.
use super::*;
use crate::audio::{
    audio_output::{self, Route},
    media_decoder::Sound,
};

#[cfg(test)]
mod tests;

/// The widest the details get: a device's name may take a second line.
const MAX_WIDTH: f32 = 320.0;
/// How long the device is taken for the same while it is looked at.
const ROUTE_AGE: Duration = Duration::from_secs(2);

/// The bitrates MP3 comes in, as people know them; AAC is named by the same.
const USUAL_KBPS: [u32; 14] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];

/// About how good the sound is: the usual bitrate nearest to the measured
/// one, and the codec. A lossless one needs no number.
pub(super) fn label(sound: &Sound) -> Option<String> {
    if sound.lossless() {
        return Some(sound.codec.to_owned());
    }
    let kbps = sound.kbps?;
    let usual = USUAL_KBPS
        .into_iter()
        .min_by_key(|usual| usual.abs_diff(kbps))
        // A file of the user's own may have any other.
        .filter(|usual| usual.abs_diff(kbps) * 8 <= *usual)
        .unwrap_or(kbps);
    Some(format!("{usual} {}", sound.codec))
}

/// The device the sound goes to: asked in the background, and only while the
/// details are looked at.
pub(super) struct Output {
    route: Option<Arc<Route>>,
    asked: Option<Instant>,
    pending: Option<Receiver<Option<Route>>>,
    look: fn() -> Option<Route>,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            route: None,
            asked: None,
            pending: None,
            // Tests look at no real device.
            look: if cfg!(test) {
                || None
            } else {
                audio_output::route
            },
        }
    }
}

impl Output {
    pub(super) fn route(&mut self) -> Option<Arc<Route>> {
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(route) => {
                    self.route = route.map(Arc::new);
                    self.pending = None;
                }
                Err(TryRecvError::Empty) => (),
                Err(TryRecvError::Disconnected) => self.pending = None,
            }
        }
        self.route.clone()
    }

    /// Looks again if the last look was a while ago.
    pub(super) fn refresh(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() || self.asked.is_some_and(|asked| asked.elapsed() < ROUTE_AGE) {
            return;
        }
        self.asked = Some(Instant::now());
        let (sender, receiver) = mpsc::sync_channel(1);
        let (look, ctx) = (self.look, ctx.clone());
        let looking = thread::Builder::new()
            .name("vk-output-route".into())
            .spawn(move || {
                let _ = sender.send(look());
                ctx.request_repaint();
            });
        self.pending = looking.is_ok().then_some(receiver);
    }
}

/// A rate as "44,1 кГц" or "44.1 kHz".
fn rate(language: Language, hertz: u32) -> String {
    let kilohertz = (f64::from(hertz) / 100.0).round() / 10.0;
    match language {
        Language::Russian => format!("{kilohertz} кГц").replace('.', ","),
        Language::English => format!("{kilohertz} kHz"),
    }
}

/// The file and, once known, the output: each a line and what is under it.
fn lines(language: Language, sound: &Sound, route: Option<&Route>) -> Vec<[String; 2]> {
    let t = |russian, english| language.text(russian, english);
    let mut file = sound.codec.to_owned();
    if let Some(kbps) = sound.kbps {
        file += &format!(" · {kbps} {}", t("кбит/с", "kbps"));
    }
    let mut details = rate(language, sound.rate);
    if let Some(bits) = sound.bits {
        details += &format!(" · {bits} {}", t("бит", "bit"));
    }
    details += " · ";
    details += &match sound.channels {
        1 => t("моно", "mono").to_owned(),
        2 => t("стерео", "stereo").to_owned(),
        channels => format!("{channels} {}", t("кан.", "ch")),
    };
    let mut lines = vec![[file, details]];
    if let Some(route) = route {
        let mut details = t("Вывод", "Output").to_owned();
        if let Some(hertz) = route.rate {
            details += &format!(" · {}", rate(language, hertz));
        }
        lines.push([route.device.clone(), details]);
    }
    lines
}

/// What the pointer resting on the pill shows.
pub(super) fn details(ui: &mut egui::Ui, language: Language, sound: &Sound, route: Option<&Route>) {
    ui.set_max_width(MAX_WIDTH);
    ui.spacing_mut().item_spacing.y = 2.0;
    let small = egui::TextStyle::Small.resolve(ui.style());
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    let title = egui::FontId::new(body, theme::semibold());
    for (index, [line, under]) in lines(language, sound, route).into_iter().enumerate() {
        if index > 0 {
            ui.add_space(6.0);
        }
        for (text, font, color) in [
            (line, &title, ui.visuals().text_color()),
            (under, &small, theme::muted()),
        ] {
            let mut job = theme::dotted_line(&text, font, color);
            job.wrap.max_width = MAX_WIDTH;
            let galley = ui.painter().layout_job(job);
            let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
            theme::paint_dotted(ui.painter(), rect.min, galley, font.size, color);
        }
    }
}
