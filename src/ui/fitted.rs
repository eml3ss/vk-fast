//! Embedded pictures shrunk to the very pixels they take on the screen. The
//! graphics card alone skips most of a much larger picture and leaves its
//! edges ragged.
use eframe::egui::{self, ColorImage, Context, Id, TextureHandle};
use std::sync::{Arc, Mutex, PoisonError};

type Incoming = Arc<Mutex<Option<ColorImage>>>;

#[derive(Clone, Default)]
struct Fitted {
    /// The size asked for last, and where the worker leaves it.
    asked: u32,
    incoming: Incoming,
    shown: u32,
    texture: Option<TextureHandle>,
}

/// The picture `side` pixels wide and high. It is made on a worker; until
/// then the previous size stands in, or nothing.
pub fn texture(
    ctx: &Context,
    key: &'static str,
    side: u32,
    source: fn() -> Option<image::RgbaImage>,
) -> Option<TextureHandle> {
    let id = Id::new(key);
    let side = side.clamp(1, 2048);
    let mut fitted = ctx
        .data(|data| data.get_temp::<Fitted>(id))
        .unwrap_or_default();
    if fitted.shown == side {
        return fitted.texture;
    }
    if fitted.asked != side {
        let incoming = Incoming::default();
        let (worker, wake) = (incoming.clone(), ctx.clone());
        let started = std::thread::Builder::new()
            .name("vk-picture".into())
            .spawn(move || {
                let picture = source().map(|picture| shrink(&picture, side));
                *worker.lock().unwrap_or_else(PoisonError::into_inner) = picture;
                wake.request_repaint();
            });
        if started.is_err() {
            return fitted.texture;
        }
        fitted.asked = side;
        fitted.incoming = incoming;
    }
    let ready = fitted
        .incoming
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(picture) = ready {
        fitted.shown = side;
        fitted.texture = Some(ctx.load_texture(key, picture, egui::TextureOptions::LINEAR));
    }
    let texture = fitted.texture.clone();
    ctx.data_mut(|data| data.insert_temp(id, fitted));
    texture
}

/// Lets go of the picture.
pub fn forget(ctx: &Context, key: &'static str) {
    ctx.data_mut(|data| data.remove::<Fitted>(Id::new(key)));
}

/// Transparent points weigh nothing, so no fringe grows around the edges.
fn shrink(picture: &image::RgbaImage, side: u32) -> ColorImage {
    let size = [picture.width() as usize, picture.height() as usize];
    let premultiplied = ColorImage::from_rgba_unmultiplied(size, picture.as_raw());
    let bytes = premultiplied
        .pixels
        .iter()
        .flat_map(|pixel| pixel.to_array())
        .collect();
    let premultiplied = image::RgbaImage::from_raw(picture.width(), picture.height(), bytes)
        .expect("the same number of pixels");
    let filter = image::imageops::FilterType::CatmullRom;
    let small = image::imageops::resize(&premultiplied, side, side, filter);
    ColorImage::from_rgba_premultiplied([side as usize; 2], small.as_raw())
}
