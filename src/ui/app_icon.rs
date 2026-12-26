//! One embedded brand image for the native window, taskbar and About page.
use std::sync::{Arc, OnceLock};

use eframe::egui::{self, IconData, TextureHandle};

pub const APP_ID: &str = "vk-fast";

/// The window's application ID: the desktop matches it to the launcher, so
/// the Flatpak build uses its own reverse-DNS ID.
pub fn window_id() -> &'static str {
    if crate::platform::flatpak::active() {
        crate::platform::flatpak::ID
    } else {
        APP_ID
    }
}
const PNG: &[u8] = include_bytes!("../../assets/vk-fast-icon.png");
const TEXTURE_KEY: &str = "vk-fast-brand-icon";

pub fn native_icon() -> Arc<IconData> {
    static ICON: OnceLock<Arc<IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        let pixels = image::load_from_memory(PNG)
            .expect("Embedded VK Fast icon must be a valid PNG")
            .into_rgba8();
        Arc::new(IconData {
            width: pixels.width(),
            height: pixels.height(),
            rgba: pixels.into_raw(),
        })
    })
    .clone()
}

/// The tray's image at `size` pixels: the notification area's own small-icon
/// size, so the shell shows it as large as other tray icons instead of
/// shrinking a bigger image. Only the white emblem, without the navy circle,
/// framed tightly as other tray icons are.
#[cfg(any(windows, target_os = "linux", test))]
pub fn tray_icon(size: u32) -> Arc<IconData> {
    static ICONS: std::sync::Mutex<Vec<(u32, Arc<IconData>)>> = std::sync::Mutex::new(Vec::new());
    let size = size.clamp(8, 256);
    let mut icons = ICONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, icon)) = icons.iter().find(|(known, _)| *known == size) {
        return icon.clone();
    }
    let icon = {
        let source = native_icon();
        let pixels = image::RgbaImage::from_raw(source.width, source.height, source.rgba.clone())
            .expect("Embedded VK Fast icon must contain RGBA pixels");
        // The circle's own colour, read inside its left edge.
        let circle_left = pixels
            .enumerate_pixels()
            .filter(|(_, _, pixel)| pixel[3] > 16)
            .map(|(x, _, _)| x)
            .min()
            .unwrap_or(0);
        let base = f32::from(pixels.get_pixel(circle_left + 12, source.height / 2)[0]);
        // How much of the white emblem covers each point of the original.
        let cover = |pixel: &image::Rgba<u8>| {
            let white = ((f32::from(pixel[0]) - base) / (255.0 - base)).clamp(0.0, 1.0);
            white * f32::from(pixel[3]) / 255.0
        };
        let (mut left, mut top, mut right, mut bottom) = (source.width, source.height, 0, 0);
        for (x, y, pixel) in pixels.enumerate_pixels() {
            if cover(pixel) > 0.06 {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
        // A square around the emblem with a hair of room for its edges.
        let side = ((right - left).max(bottom - top) as f32 * 1.06).ceil() as i64;
        let origin = (
            i64::from(left + right) / 2 - side / 2,
            i64::from(top + bottom) / 2 - side / 2,
        );
        let side = side as u32;
        let emblem = image::RgbaImage::from_fn(side, side, |x, y| {
            let (x, y) = (origin.0 + i64::from(x), origin.1 + i64::from(y));
            let inside = (0..i64::from(source.width)).contains(&x)
                && (0..i64::from(source.height)).contains(&y);
            let alpha = if inside {
                cover(pixels.get_pixel(x as u32, y as u32))
            } else {
                0.0
            };
            image::Rgba([255, 255, 255, (alpha * 255.0).round() as u8])
        });
        let pixels =
            image::imageops::resize(&emblem, size, size, image::imageops::FilterType::Lanczos3);
        Arc::new(IconData {
            width: pixels.width(),
            height: pixels.height(),
            rgba: pixels.into_raw(),
        })
    };
    icons.push((size, icon.clone()));
    icon
}

/// Context memory is copied during window recreation; its old GPU handle is
/// explicitly discarded before a new renderer uses this texture.
pub fn rebind(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<TextureHandle>(egui::Id::new(TEXTURE_KEY)));
}

pub fn show(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let id = egui::Id::new(TEXTURE_KEY);
    let existing = ui.ctx().data_mut(|data| data.get_temp::<TextureHandle>(id));
    let texture = existing.unwrap_or_else(|| {
        let icon = native_icon();
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        let texture = ui
            .ctx()
            .load_texture(TEXTURE_KEY, image, egui::TextureOptions::LINEAR);
        ui.ctx()
            .data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    ui.image((texture.id(), egui::vec2(size, size)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_shows_only_the_white_emblem_across_its_canvas() {
        let window = native_icon();
        assert_eq!((window.width, window.height), (256, 256));
        assert!(Arc::ptr_eq(&window, &native_icon()));
        assert!(Arc::ptr_eq(&tray_icon(32), &tray_icon(32)));
        // Every notification-area size is drawn exactly.
        for size in [16, 20, 22, 24, 32, 40, 64] {
            let icon = tray_icon(size);
            assert_eq!((icon.width, icon.height), (size, size));
            let side = size as usize;
            let pixels = icon.rgba.as_chunks::<4>().0;
            let alpha = |x: usize, y: usize| pixels[y * side + x][3];
            // No navy circle: whatever shows is white.
            for pixel in pixels.iter().filter(|pixel| pixel[3] > 64) {
                assert!(pixel[..3].iter().all(|channel| *channel > 240), "{pixel:?}");
            }
            for (x, y) in [(0, 0), (side - 1, 0), (0, side - 1), (side - 1, side - 1)] {
                assert_eq!(alpha(x, y), 0, "{size}");
            }
            // The wide emblem reaches near both sides.
            let column = |x: usize| (0..side).map(|y| alpha(x, y)).max().unwrap_or(0);
            let edge = side / 10 + 1;
            assert!((0..edge).any(|x| column(x) > 100), "{size}");
            assert!((side - edge..side).any(|x| column(x) > 100), "{size}");
        }
    }

    #[test]
    fn native_icon_is_square_rgba_with_transparent_exterior_and_a_visible_round_badge() {
        let icon = native_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        let pixel = |x: usize, y: usize| &icon.rgba[(y * 256 + x) * 4..(y * 256 + x + 1) * 4];
        for (x, y) in [
            (0, 0),
            (255, 0),
            (0, 255),
            (255, 255),
            (12, 12),
            (243, 12),
            (12, 243),
            (243, 243),
        ] {
            assert_eq!(pixel(x, y)[3], 0, "Opaque square corner at {x},{y}");
        }
        for (x, y) in [(128, 24), (24, 128), (232, 128), (128, 232)] {
            assert!(pixel(x, y)[3] > 240, "Missing circle at {x},{y}");
        }
        assert!(
            icon.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] > 230 && p[1] > 230 && p[2] > 230 && p[3] > 240)
                .count()
                > 4000
        );
        let white: Vec<_> = icon
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, pixel)| {
                pixel[0] > 230 && pixel[1] > 230 && pixel[2] > 230 && pixel[3] > 240
            })
            .map(|(index, _)| ((index % 256) as f64, (index / 256) as f64))
            .collect();
        let center = white
            .iter()
            .fold((0.0, 0.0), |sum, point| (sum.0 + point.0, sum.1 + point.1));
        let center = (center.0 / white.len() as f64, center.1 / white.len() as f64);
        assert!(
            (center.0 - 127.5).abs() < 256.0 * 0.02 && (center.1 - 127.5).abs() < 256.0 * 0.02,
            "The emblem is visibly off-center: {center:?}"
        );
        assert!(Arc::ptr_eq(&icon, &native_icon()));
    }

    #[test]
    fn about_texture_is_recreated_after_window_context_memory_is_copied() {
        fn frame(ctx: &egui::Context) -> egui::FullOutput {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                show(ui, 56.0);
            })
        }
        let original = egui::Context::default();
        let mut output = frame(&original);
        assert!(
            output
                .textures_delta
                .set
                .iter()
                .any(|(_, deltas)| deltas.iter().any(|delta| delta.image.size() == [256, 256]))
        );
        output.textures_delta.clear();
        let replacement = egui::Context::default();
        let memory = original.memory(Clone::clone);
        replacement.memory_mut(|target| *target = memory);
        rebind(&replacement);
        let mut output = frame(&replacement);
        assert!(
            output
                .textures_delta
                .set
                .iter()
                .any(|(_, deltas)| deltas.iter().any(|delta| delta.image.size() == [256, 256]))
        );
        output.textures_delta.clear();
        rebind(&original);
        rebind(&replacement);
        original.tex_manager().write().take_delta().clear();
        replacement.tex_manager().write().take_delta().clear();
    }

    #[test]
    fn windows_resource_has_every_required_size_from_the_same_round_png() {
        let ico = include_bytes!("../../assets/vk-fast-icon.ico");
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        let count = usize::from(u16::from_le_bytes(ico[4..6].try_into().unwrap()));
        assert_eq!(count, 10);
        let mut sizes = Vec::new();
        for entry in ico[6..6 + count * 16].as_chunks::<16>().0 {
            let width = if entry[0] == 0 {
                256
            } else {
                usize::from(entry[0])
            };
            let height = if entry[1] == 0 {
                256
            } else {
                usize::from(entry[1])
            };
            assert_eq!(width, height);
            let length = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            assert!(offset >= 6 + count * 16 && length > 0 && offset + length <= ico.len());
            sizes.push(width);
        }
        sizes.sort_unstable();
        assert_eq!(sizes, [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]);
        let build = include_str!("../../build.rs");
        assert!(build.contains("assets/vk-fast-icon.ico"));
    }
}
