//! Dialogs that fade out when they close, as egui fades them in.
//!
//! A dialog's form is gone with it, so there is nothing to draw it from any
//! more. What fades is a picture of it: the shapes of its last frame. It takes
//! no clicks and no keys, the page under it is free at once.
use eframe::egui::{
    self, Context, Id, LayerId, Order, Rect, Shape, TextureHandle, TextureId, Ui,
    containers::ModalResponse, epaint::ClippedShape,
};
use std::sync::{Arc, Mutex, PoisonError};

/// How long it fades, in seconds.
const SECONDS: f32 = 0.15;

struct Picture {
    dialog: Id,
    pass: u64,
    shapes: Vec<ClippedShape>,
    /// Its covers, which the dialog itself lets go of when it closes.
    _textures: Vec<TextureHandle>,
}

#[derive(Default)]
struct Dialogs {
    open: Vec<Picture>,
    /// And since when they fade.
    closing: Vec<(Picture, f64)>,
}

/// Taken out of egui while it is worked on: a texture that is let go of locks
/// egui's textures.
fn with_dialogs<R>(ctx: &Context, change: impl FnOnce(&mut Dialogs) -> R) -> R {
    let id = Id::new("fading-dialogs");
    let shared = ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Dialogs>>>(id)
            .clone()
    });
    let mut dialogs = shared.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut dialogs)
}

fn private_id() -> Id {
    Id::new("private-in-dialog")
}

/// What stands in `rect` of the dialog being drawn is gone the moment it
/// closes: a sign-in code or password is not kept for the fading picture.
pub fn keep_private(ui: &Ui, rect: Rect) {
    ui.data_mut(|data| {
        data.get_temp_mut_or_default::<Vec<Rect>>(private_id())
            .push(rect);
    });
}

pub trait Fading {
    /// [`egui::Modal::show`] for a dialog that fades out when it is not shown
    /// any more.
    fn show_fading<T>(self, ctx: &Context, content: impl FnOnce(&mut Ui) -> T) -> ModalResponse<T>;
}

impl Fading for egui::Modal {
    fn show_fading<T>(self, ctx: &Context, content: impl FnOnce(&mut Ui) -> T) -> ModalResponse<T> {
        let layer = self.area.layer();
        ctx.data_mut(|data| data.remove::<Vec<Rect>>(private_id()));
        let response = self.show(ctx, content);
        let private = ctx
            .data(|data| data.get_temp::<Vec<Rect>>(private_id()))
            .unwrap_or_default();
        let mut shapes: Vec<ClippedShape> = ctx.graphics(|graphics| {
            graphics
                .get(layer)
                .map(|list| list.all_entries().cloned().collect())
                .unwrap_or_default()
        });
        shapes.retain_mut(|shape| keep(&mut shape.shape, &private));
        let mut used = Vec::new();
        for shape in &shapes {
            textures(&shape.shape, &mut used);
        }
        let manager = ctx.tex_manager();
        let _textures = used
            .into_iter()
            .filter(|id| manager.read().meta(*id).is_some())
            .map(|id| {
                manager.write().retain(id);
                TextureHandle::new(manager.clone(), id)
            })
            .collect();
        let picture = Picture {
            dialog: layer.id,
            pass: ctx.cumulative_pass_nr(),
            shapes,
            _textures,
        };
        with_dialogs(ctx, |dialogs| {
            dialogs.open.retain(|open| open.dialog != picture.dialog);
            dialogs.open.push(picture);
        });
        response
    }
}

/// Whether a shape belongs into the picture: all but what touches a `private`
/// place. Plain rectangles stay, among them the fields themselves.
fn keep(shape: &mut Shape, private: &[Rect]) -> bool {
    match shape {
        Shape::Noop | Shape::Callback(_) => false,
        Shape::Vec(shapes) => {
            shapes.retain_mut(|shape| keep(shape, private));
            !shapes.is_empty()
        }
        Shape::Rect(rect) if rect.brush.is_none() => true,
        _ => {
            let place = shape.visual_bounding_rect();
            !private.iter().any(|private| private.intersects(place))
        }
    }
}

/// The pictures drawn by a shape, each once.
fn textures(shape: &Shape, used: &mut Vec<TextureId>) {
    let id = match shape {
        Shape::Vec(shapes) => {
            for shape in shapes {
                textures(shape, used);
            }
            return;
        }
        Shape::Mesh(mesh) => mesh.texture_id,
        Shape::Rect(rect) => rect.fill_texture_id(),
        _ => return,
    };
    // Not the letters: they are always there.
    if id != TextureId::default() && !used.contains(&id) {
        used.push(id);
    }
}

/// After everything else in a frame: draws the dialogs that are not there any
/// more.
pub fn paint_closing(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr();
    let now = ctx.input(|input| input.time);
    with_dialogs(ctx, |dialogs| {
        for picture in std::mem::take(&mut dialogs.open) {
            if picture.pass == pass {
                // Opened again, it does not fade over itself.
                dialogs
                    .closing
                    .retain(|closing| closing.0.dialog != picture.dialog);
                dialogs.open.push(picture);
            } else if picture.pass + 1 == pass {
                dialogs.closing.push((picture, now));
            }
        }
        dialogs
            .closing
            .retain(|(_, since)| ((now - since) as f32) < SECONDS);
        for (picture, since) in &dialogs.closing {
            let layer = LayerId::new(Order::Foreground, picture.dialog.with("closing"));
            let mut painter = ctx.layer_painter(layer);
            painter.multiply_opacity(1.0 - (now - since).max(0.0) as f32 / SECONDS);
            for shape in &picture.shapes {
                painter
                    .with_clip_rect(shape.clip_rect)
                    .add(shape.shape.clone());
            }
        }
        if !dialogs.closing.is_empty() {
            ctx.request_repaint();
        }
    });
}

#[cfg(test)]
mod tests;
