//! VK Mix mood option icons. VK's mobile `audio.getStreamMixSettings` returns
//! gzipped Lottie JSON files for pictured categories (moods), each carrying an
//! embedded RGBA PNG and a selection gradient layer. Downloading, JSON/base64
//! decoding, image decoding and disk caching all run off the UI thread.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{covers::cover_art, model::valid_cover_url, ui::repaint_target::RepaintTarget};

const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_BASE64_BYTES: usize = 512 * 1024;
const MAX_DIMENSION: u32 = 512;
const MAX_DECODE_BYTES: u64 = 4 * 1024 * 1024;
const MIN_TARGET_EDGE: u32 = 32;
const MAX_TARGET_EDGE: u32 = 256;
const MAX_ENTRIES: usize = 32;
const MAX_DISK_FILES: usize = 32;
const MAX_BATCH: usize = 16;
const FAILED_RETRY: Duration = Duration::from_secs(30);

/// One ready-to-paint VK Mix mood icon (GPU texture + optional selection style).
#[derive(Clone)]
pub(crate) struct MixIcon {
    pub texture: TextureHandle,
    /// Top, middle and bottom colors of VK's selection gradient, if present.
    pub gradient: Option<[Color32; 3]>,
    /// Peak rotation in degrees during the selection bounce, if present.
    pub tilt_deg: f32,
}

#[derive(Debug)]
struct DecodedIcon {
    image: ColorImage,
    gradient: Option<[Color32; 3]>,
    tilt_deg: f32,
}

struct Entry {
    icon: Option<MixIcon>,
    ready_edge: u32,
    in_flight_edge: Option<u32>,
    failed: Option<(u32, Instant)>,
    touched: u64,
}

pub(crate) struct MixIconCache {
    entries: HashMap<String, Entry>,
    batches: Vec<Receiver<(String, u32, Option<DecodedIcon>)>>,
    canceled: Arc<AtomicBool>,
    repaint_target: RepaintTarget,
    root: Option<PathBuf>,
    enabled: bool,
    clock: u64,
}

impl Default for MixIconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl MixIconCache {
    pub fn new() -> Self {
        let enabled = !cfg!(test);
        Self {
            entries: HashMap::new(),
            batches: Vec::new(),
            canceled: Arc::new(AtomicBool::new(false)),
            repaint_target: RepaintTarget::default(),
            root: enabled.then(root_path).flatten(),
            enabled,
            clock: 0,
        }
    }

    /// Rebind to a replacement window context after tray/Wayland reopen.
    /// GPU textures from the retired renderer are dropped and reload from disk.
    pub fn rebind_context(&mut self, ctx: &egui::Context) {
        self.repaint_target.set_context(ctx);
        self.canceled.store(true, Ordering::Release);
        self.canceled = Arc::new(AtomicBool::new(false));
        self.batches.clear();
        self.entries.clear();
    }

    /// Receive any icons decoded by background workers and upload them to the GPU.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.batches.is_empty() {
            return;
        }
        let mut finished = Vec::new();
        for (index, receiver) in self.batches.iter().enumerate() {
            loop {
                match receiver.try_recv() {
                    Ok((url, edge, decoded)) => {
                        self.clock = self.clock.wrapping_add(1);
                        let entry = self.entries.entry(url).or_insert(Entry {
                            icon: None,
                            ready_edge: 0,
                            in_flight_edge: None,
                            failed: None,
                            touched: self.clock,
                        });
                        entry.touched = self.clock;
                        if entry.in_flight_edge == Some(edge) {
                            entry.in_flight_edge = None;
                        }
                        if entry.in_flight_edge.is_some() {
                            continue;
                        }
                        match decoded {
                            Some(decoded) => {
                                let texture = ctx.load_texture(
                                    format!("vk-mix-icon-{}", self.clock),
                                    decoded.image,
                                    TextureOptions::LINEAR,
                                );
                                entry.icon = Some(MixIcon {
                                    texture,
                                    gradient: decoded.gradient,
                                    tilt_deg: decoded.tilt_deg,
                                });
                                entry.ready_edge = edge;
                                entry.failed = None;
                            }
                            None => {
                                entry.failed = Some((edge, Instant::now()));
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished.push(index);
                        break;
                    }
                }
            }
        }
        for index in finished.into_iter().rev() {
            self.batches.swap_remove(index);
        }
        self.trim();
    }

    /// Start loading any missing pictured-option icons on a short-lived worker.
    pub fn prefetch(&mut self, ctx: &egui::Context, urls: &[String]) {
        if !self.enabled || urls.is_empty() {
            return;
        }
        let target_edge = target_edge_for(ctx);
        let now = Instant::now();
        let mut wanted = Vec::new();
        let mut seen = HashSet::new();
        for url in urls {
            if wanted.len() >= MAX_BATCH {
                break;
            }
            if !seen.insert(url.as_str()) {
                continue;
            }
            let Some(valid) = valid_cover_url(url) else {
                continue;
            };
            let skip = match self.entries.get(&valid) {
                Some(entry) if entry.in_flight_edge == Some(target_edge) => true,
                Some(entry) if entry.icon.is_some() && entry.ready_edge == target_edge => true,
                Some(Entry {
                    failed: Some((edge, at)),
                    ..
                }) if *edge == target_edge && now.duration_since(*at) < FAILED_RETRY => true,
                _ => false,
            };
            if skip {
                continue;
            }
            self.clock = self.clock.wrapping_add(1);
            let entry = self.entries.entry(valid.clone()).or_insert(Entry {
                icon: None,
                ready_edge: 0,
                in_flight_edge: None,
                failed: None,
                touched: self.clock,
            });
            entry.in_flight_edge = Some(target_edge);
            entry.touched = self.clock;
            wanted.push(valid);
        }
        if wanted.is_empty() {
            return;
        }
        self.trim();
        let (sender, receiver) = mpsc::sync_channel(wanted.len());
        let canceled = self.canceled.clone();
        let repaint = self.repaint_target.with_context(ctx);
        let root = self.root.clone();
        if thread::Builder::new()
            .name("vk-mix-icons".into())
            .spawn(move || {
                let started = Instant::now();
                let mut client: Option<reqwest::blocking::Client> = None;
                let mut loaded = 0usize;
                let mut failed = 0usize;
                for url in wanted {
                    if canceled.load(Ordering::Acquire) {
                        break;
                    }
                    let decoded = load_one(root.as_deref(), &mut client, &url, target_edge);
                    if decoded.is_some() {
                        loaded += 1;
                    } else {
                        failed += 1;
                    }
                    if canceled.load(Ordering::Acquire)
                        || sender.send((url, target_edge, decoded)).is_err()
                    {
                        break;
                    }
                    repaint.request_repaint();
                }
                crate::diagnostics::event(
                    "mix-icons",
                    &format!(
                        "loaded={loaded} failed={failed} ms={}",
                        started.elapsed().as_millis()
                    ),
                );
            })
            .is_ok()
        {
            self.batches.push(receiver);
        } else {
            let now = Instant::now();
            for entry in self.entries.values_mut() {
                if entry.in_flight_edge == Some(target_edge) {
                    entry.in_flight_edge = None;
                    entry.failed = Some((target_edge, now));
                }
            }
        }
    }

    pub fn get(&self, url: &str) -> Option<&MixIcon> {
        self.entries.get(url).and_then(|entry| entry.icon.as_ref())
    }

    fn trim(&mut self) {
        while self.entries.len() > MAX_ENTRIES {
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.in_flight_edge.is_none())
                .min_by_key(|(_, entry)| entry.touched)
                .map(|(url, _)| url.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_for_test(
        &mut self,
        ctx: &egui::Context,
        url: &str,
        image: ColorImage,
        gradient: Option<[Color32; 3]>,
        tilt_deg: f32,
    ) {
        self.clock = self.clock.wrapping_add(1);
        let ready_edge = image.size[0].max(image.size[1]) as u32;
        let texture = ctx.load_texture(
            format!("synthetic-mix-icon-{}", self.clock),
            image,
            TextureOptions::LINEAR,
        );
        self.entries.insert(
            url.to_owned(),
            Entry {
                icon: Some(MixIcon {
                    texture,
                    gradient,
                    tilt_deg,
                }),
                ready_edge,
                in_flight_edge: None,
                failed: None,
                touched: self.clock,
            },
        );
    }
}

impl Drop for MixIconCache {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

fn target_edge_for(ctx: &egui::Context) -> u32 {
    let ppp = ctx.pixels_per_point();
    let pixels = if ppp.is_finite() && ppp > 0.0 {
        crate::ui::mix_settings_ui::MOOD_ICON_SIZE * ppp
    } else {
        crate::ui::mix_settings_ui::MOOD_ICON_SIZE
    };
    (pixels.round() as u32).clamp(MIN_TARGET_EDGE, MAX_TARGET_EDGE)
}

fn load_one(
    root: Option<&Path>,
    client: &mut Option<reqwest::blocking::Client>,
    url: &str,
    target_edge: u32,
) -> Option<DecodedIcon> {
    if let Some(root) = root
        && let Ok(bytes) = load_disk(root, url)
    {
        if let Some(decoded) = parse_icon_bytes(&bytes, target_edge) {
            return Some(decoded);
        }
        remove_disk(root, url);
    }
    let http = match client {
        Some(client) => client,
        None => {
            *client = cover_art::http_client().ok();
            client.as_ref()?
        }
    };
    let bytes = download_icon(http, url)?;
    let decoded = parse_icon_bytes(&bytes, target_edge)?;
    if let Some(root) = root {
        let _ = save_disk(root, url, &bytes);
    }
    Some(decoded)
}

fn download_icon(client: &reqwest::blocking::Client, value: &str) -> Option<Vec<u8>> {
    let valid = valid_cover_url(value)?;
    let url = reqwest::Url::parse(&valid).ok()?;
    let response = client.get(url).send().ok()?;
    if !response.status().is_success() {
        return None;
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_FILE_BYTES)
    {
        return None;
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    Some(bytes)
}

/// Parses either VK's Lottie mood JSON (embedded PNG + optional selection
/// gradient + bounce tilt) or a direct PNG/WebP/JPEG image.
fn parse_icon_bytes(bytes: &[u8], target_edge: u32) -> Option<DecodedIcon> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    let trimmed = bytes.iter().position(|byte| !byte.is_ascii_whitespace())?;
    if bytes[trimmed] == b'{' {
        parse_lottie_icon(&bytes[trimmed..], target_edge)
    } else {
        Some(DecodedIcon {
            image: decode_icon_image(bytes, target_edge)?,
            gradient: None,
            tilt_deg: 0.0,
        })
    }
}

fn parse_lottie_icon(bytes: &[u8], target_edge: u32) -> Option<DecodedIcon> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let layers = root.get("layers").and_then(Value::as_array);
    let image_layer = layers.and_then(|layers| {
        layers
            .iter()
            .take(32)
            .find(|layer| layer.get("ty").and_then(Value::as_u64) == Some(2))
    });
    let ref_id = image_layer
        .and_then(|layer| layer.get("refId"))
        .and_then(Value::as_str);
    let assets = root.get("assets")?.as_array()?;
    let asset = ref_id
        .and_then(|id| {
            assets
                .iter()
                .take(16)
                .find(|asset| asset.get("id").and_then(Value::as_str) == Some(id))
        })
        .or_else(|| {
            assets.iter().take(16).find(|asset| {
                asset
                    .get("p")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.starts_with("data:image/"))
            })
        })?;
    let data_uri = asset.get("p")?.as_str()?;
    let raw_image = decode_image_data_uri(data_uri)?;
    let image = decode_icon_image(&raw_image, target_edge)?;
    let comp_height = root
        .get("h")
        .and_then(Value::as_f64)
        .filter(|h| h.is_finite() && *h > 0.0 && *h <= 2048.0)
        .unwrap_or(72.0);
    let gradient = layers.and_then(|layers| extract_lottie_gradient(layers, comp_height));
    let tilt_deg = image_layer.and_then(extract_lottie_tilt).unwrap_or(0.0);
    Some(DecodedIcon {
        image,
        gradient,
        tilt_deg,
    })
}

fn decode_image_data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("data:image/")?;
    let (header, payload) = rest.split_once(',')?;
    let mime = header.strip_suffix(";base64")?;
    if !matches!(
        mime.to_ascii_lowercase().as_str(),
        "png" | "webp" | "jpeg" | "jpg"
    ) {
        return None;
    }
    let payload = payload.trim();
    if payload.is_empty() || payload.len() > MAX_BASE64_BYTES {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(payload)
        .ok()
}

fn decode_icon_image(bytes: &[u8], target_edge: u32) -> Option<ColorImage> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut rgba = reader.decode().ok()?.into_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    // Premultiply in sRGBA before filtering: `image::imageops::resize` assumes
    // premultiplied alpha, so resizing straight RGBA bleeds transparent black
    // into bright rims. Keeping premultiplied bytes also feeds egui directly.
    for pixel in rgba.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
    }
    let max_side = width.max(height);
    let target_edge = target_edge.clamp(MIN_TARGET_EDGE, MAX_TARGET_EDGE);
    let resized = if max_side > target_edge {
        let scale = f64::from(target_edge) / f64::from(max_side);
        let new_w = (f64::from(width) * scale).round().max(1.0) as u32;
        let new_h = (f64::from(height) * scale).round().max(1.0) as u32;
        let mut out = image::imageops::resize(&rgba, new_w, new_h, FilterType::Lanczos3);
        for pixel in out.pixels_mut() {
            let [r, g, b, a] = pixel.0;
            pixel.0 = [r.min(a), g.min(a), b.min(a), a];
        }
        out
    } else {
        rgba
    };
    Some(ColorImage::from_rgba_premultiplied(
        [resized.width() as usize, resized.height() as usize],
        resized.as_raw(),
    ))
}

fn extract_lottie_tilt(layer: &Value) -> Option<f32> {
    let rotation = layer.pointer("/ks/r")?;
    let keyframes = rotation.get("k")?.as_array()?;
    let mut peak = 0.0_f64;
    for keyframe in keyframes.iter().take(16) {
        let angle = keyframe
            .get("s")
            .and_then(|start| {
                start
                    .as_f64()
                    .or_else(|| start.as_array()?.first()?.as_f64())
            })
            .filter(|angle| angle.is_finite());
        if let Some(angle) = angle
            && angle.abs() > peak.abs()
        {
            peak = angle;
        }
    }
    Some((peak as f32).clamp(-15.0, 15.0))
}

fn extract_lottie_gradient(layers: &[Value], comp_height: f64) -> Option<[Color32; 3]> {
    for layer in layers.iter().take(32) {
        if layer.get("ty").and_then(Value::as_u64) != Some(4) {
            continue;
        }
        let Some(shapes) = layer.get("shapes").and_then(Value::as_array) else {
            continue;
        };
        if let Some(gf) = find_linear_gradient(shapes, 0)
            && let Some(stops) = sample_vertical_gradient(gf, comp_height)
        {
            return Some(stops);
        }
    }
    None
}

fn find_linear_gradient(items: &[Value], depth: usize) -> Option<&Value> {
    if depth > 4 {
        return None;
    }
    for item in items.iter().take(32) {
        match item.get("ty").and_then(Value::as_str) {
            Some("gf") if item.get("t").and_then(Value::as_u64) == Some(1) => return Some(item),
            Some("gr") => {
                if let Some(children) = item.get("it").and_then(Value::as_array)
                    && let Some(found) = find_linear_gradient(children, depth + 1)
                {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn sample_vertical_gradient(gf: &Value, comp_height: f64) -> Option<[Color32; 3]> {
    let point = |path: &str| -> Option<(f64, f64)> {
        let coords = gf.pointer(path)?.as_array()?;
        let x = coords.first()?.as_f64()?;
        let y = coords.get(1)?.as_f64()?;
        (x.is_finite() && y.is_finite()).then_some((x, y))
    };
    let (sx, sy) = point("/s/k")?;
    let (ex, ey) = point("/e/k")?;
    let dx = ex - sx;
    let dy = ey - sy;
    let len_sq = dx * dx + dy * dy;
    if !len_sq.is_finite() || len_sq <= 1e-6 {
        return None;
    }
    let count = gf.pointer("/g/p")?.as_u64()? as usize;
    if !(2..=16).contains(&count) {
        return None;
    }
    let values = gf.pointer("/g/k/k")?.as_array()?;
    if values.len() < count * 4 {
        return None;
    }
    let mut stops = Vec::with_capacity(count);
    for index in 0..count {
        let base = index * 4;
        let offset = values[base].as_f64()?;
        let r = values[base + 1].as_f64()?;
        let g = values[base + 2].as_f64()?;
        let b = values[base + 3].as_f64()?;
        if !offset.is_finite() || !r.is_finite() || !g.is_finite() || !b.is_finite() {
            return None;
        }
        stops.push((
            offset.clamp(0.0, 1.0),
            r.clamp(0.0, 1.0),
            g.clamp(0.0, 1.0),
            b.clamp(0.0, 1.0),
        ));
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));

    let half_h = comp_height * 0.5;
    let sample = |y: f64| -> Color32 {
        let t = (((0.0 - sx) * dx + (y - sy) * dy) / len_sq).clamp(0.0, 1.0);
        let (r, g, b) = interpolate_stops(&stops, t);
        Color32::from_rgb(
            (r * 255.0).round() as u8,
            (g * 255.0).round() as u8,
            (b * 255.0).round() as u8,
        )
    };
    Some([sample(-half_h), sample(0.0), sample(half_h)])
}

fn interpolate_stops(stops: &[(f64, f64, f64, f64)], t: f64) -> (f64, f64, f64) {
    if t <= stops[0].0 {
        return (stops[0].1, stops[0].2, stops[0].3);
    }
    for pair in stops.windows(2) {
        let (t0, r0, g0, b0) = pair[0];
        let (t1, r1, g1, b1) = pair[1];
        if t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let frac = ((t - t0) / span).clamp(0.0, 1.0);
            let inv = 1.0 - frac;
            return (
                r0 * inv + r1 * frac,
                g0 * inv + g1 * frac,
                b0 * inv + b1 * frac,
            );
        }
    }
    let last = stops[stops.len() - 1];
    (last.1, last.2, last.3)
}

fn cache_filename(url: &str) -> String {
    let digest = Sha256::digest(url.as_bytes());
    format!("{digest:x}.bin")
}

fn valid_cache_filename(name: &str) -> bool {
    let Some(hex) = name.strip_suffix(".bin") else {
        return false;
    };
    hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn load_disk(root: &Path, url: &str) -> io::Result<Vec<u8>> {
    let path = root.join(cache_filename(url));
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_FILE_BYTES {
        return Err(io::Error::other("Mix icon cache file invalid"));
    }
    let file = File::open(&path)?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    (&file).take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(io::Error::other("Mix icon cache file too large"));
    }
    let _ = file.set_times(fs::FileTimes::new().set_modified(SystemTime::now()));
    Ok(bytes)
}

fn remove_disk(root: &Path, url: &str) {
    let _ = fs::remove_file(root.join(cache_filename(url)));
}

fn save_disk(root: &Path, url: &str, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(io::Error::other("Mix icon bytes out of range"));
    }
    if let Some(parent) = root.parent() {
        private_dir(parent)?;
    }
    private_dir(root)?;
    let name = cache_filename(url);
    prune_disk(root, &name)?;
    let mut random = [0_u8; 12];
    getrandom::fill(&mut random).map_err(|_| io::Error::other("Random failed"))?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let temporary = root.join(format!(".{suffix}.tmp"));
    let result: io::Result<()> = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        drop(file);
        fs::rename(&temporary, root.join(&name))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn prune_disk(root: &Path, incoming: &str) -> io::Result<()> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(root)? {
        let Ok(entry) = entry else { continue };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            continue;
        }
        if name.starts_with('.') && name.ends_with(".tmp") {
            let _ = fs::remove_file(entry.path());
            continue;
        }
        if !valid_cache_filename(&name) || name == incoming {
            continue;
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        entries.push((modified, name));
    }
    if entries.len() < MAX_DISK_FILES {
        return Ok(());
    }
    entries.sort_by_key(|(modified, _)| *modified);
    let remove = entries.len() + 1 - MAX_DISK_FILES;
    for (_, name) in entries.into_iter().take(remove) {
        let _ = fs::remove_file(root.join(name));
    }
    Ok(())
}

fn root_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        Some(
            crate::storage::app_paths::cache_dir()
                .ok()?
                .join("mix-icons"),
        )
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
        Some(base.join("vk-fast").join("mix-icons"))
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::other("Mix icon cache dir invalid"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, codecs::png::PngEncoder};
    use serde_json::json;

    fn synthetic_rgba_png(width: u32, height: u32) -> Vec<u8> {
        let mut raw = vec![0u8; (width * height * 4) as usize];
        // Transparent top-left pixel, opaque colored pixel at (1, 1).
        let center = ((width + 1) * 4) as usize;
        raw[center] = 240;
        raw[center + 1] = 160;
        raw[center + 2] = 40;
        raw[center + 3] = 255;
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&raw, width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    #[test]
    fn lottie_icon_extracts_rgba_png_gradient_and_tilt() {
        let png = synthetic_rgba_png(4, 4);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        // Bottom-to-top gradient like VK's Happy mood (s=[0, 50], e=[0, -36]).
        let lottie = json!({
            "w": 72,
            "h": 72,
            "assets": [{
                "id": "image_0",
                "w": 4,
                "h": 4,
                "p": format!("data:image/png;base64,{b64}")
            }],
            "layers": [
                {
                    "ty": 2,
                    "refId": "image_0",
                    "ks": {
                        "r": {
                            "a": 1,
                            "k": [
                                {"t": 0, "s": [0]},
                                {"t": 10, "s": [5]},
                                {"t": 20, "s": [0]}
                            ]
                        }
                    }
                },
                {
                    "ty": 4,
                    "shapes": [{
                        "ty": "gr",
                        "it": [{
                            "ty": "gf",
                            "t": 1,
                            "s": {"a": 0, "k": [0, 36]},
                            "e": {"a": 0, "k": [0, -36]},
                            "g": {
                                "p": 3,
                                "k": {
                                    "a": 0,
                                    "k": [0, 1.0, 0.9, 0.7, 0.5, 1.0, 0.7, 0.4, 1, 0.95, 0.5, 0.1]
                                }
                            }
                        }]
                    }]
                }
            ]
        });
        let decoded = parse_icon_bytes(lottie.to_string().as_bytes(), 54).expect("decoded lottie");
        assert_eq!(decoded.image.size, [4, 4]);
        // Transparency is preserved (not flattened to JPEG).
        assert_eq!(decoded.image.pixels[0], Color32::TRANSPARENT);
        assert_eq!(
            decoded.image.pixels[5],
            Color32::from_rgba_unmultiplied(240, 160, 40, 255)
        );
        // Bottom-to-top vector puts stop 1.0 at the top (y=-36) and stop 0.0 at the bottom (y=+36).
        let gradient = decoded.gradient.expect("gradient");
        assert_eq!(gradient[0], Color32::from_rgb(242, 128, 26));
        assert_eq!(gradient[1], Color32::from_rgb(255, 179, 102));
        assert_eq!(gradient[2], Color32::from_rgb(255, 230, 179));
        assert!((decoded.tilt_deg - 5.0).abs() < 1e-4);
    }

    #[test]
    fn direct_png_and_invalid_payloads_are_handled_safely() {
        let png = synthetic_rgba_png(8, 8);
        let decoded = parse_icon_bytes(&png, 54).expect("direct png");
        assert_eq!(decoded.image.size, [8, 8]);
        assert!(decoded.gradient.is_none());
        assert_eq!(decoded.tilt_deg, 0.0);

        assert!(parse_icon_bytes(b"", 54).is_none());
        assert!(parse_icon_bytes(b"{not json", 54).is_none());
        assert!(
            parse_icon_bytes(
                br#"{"assets":[{"p":"data:image/svg+xml;base64,AA=="}]}"#,
                54
            )
            .is_none()
        );
    }

    #[test]
    fn premultiplied_downscale_keeps_bright_edges_free_of_dark_fringe() {
        let size = 168_u32;
        let mut raw = vec![0u8; (size * size * 4) as usize];
        // Bright white square centered inside transparent black pixels.
        for y in 24..144 {
            for x in 24..144 {
                let idx = ((y * size + x) * 4) as usize;
                raw[idx] = 255;
                raw[idx + 1] = 255;
                raw[idx + 2] = 255;
                raw[idx + 3] = 255;
            }
        }
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&raw, size, size, image::ExtendedColorType::Rgba8)
            .unwrap();
        let decoded = parse_icon_bytes(&png, 54).expect("downscaled png");
        assert_eq!(decoded.image.size, [54, 54]);
        let mut edge_pixels = 0usize;
        for pixel in &decoded.image.pixels {
            let [r, g, b, a] = pixel.to_array();
            // Valid premultiplied alpha: channels never exceed alpha.
            assert!(r <= a && g <= a && b <= a);
            if (20..=235).contains(&a) {
                edge_pixels += 1;
                // Unpremultiplied white edge must stay white, not darkened toward gray.
                let [ur, ug, ub, _] = pixel.to_srgba_unmultiplied();
                assert!(
                    ur >= 245 && ug >= 245 && ub >= 245,
                    "dark halo: {ur},{ug},{ub} a={a}"
                );
            }
        }
        assert!(edge_pixels > 0);
    }

    #[test]
    fn disk_cache_roundtrips_and_prunes_oldest_entries() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mix-icons");
        let png = synthetic_rgba_png(4, 4);
        for index in 0..(MAX_DISK_FILES + 4) {
            let url = format!("https://images.example.test/mood-{index}.json");
            save_disk(&root, &url, &png).unwrap();
        }
        let count = fs::read_dir(&root).unwrap().count();
        assert_eq!(count, MAX_DISK_FILES);
        let latest = format!(
            "https://images.example.test/mood-{}.json",
            MAX_DISK_FILES + 3
        );
        assert_eq!(load_disk(&root, &latest).unwrap(), png);
    }
}
