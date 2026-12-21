//! Fit only the outgoing copy of an image. Pasted images, tool screenshots
//! and history restored from old rollouts all pass through this boundary.
use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use odex_config::{ResolvedProvider, ROGUE_API, ROGUE_PROVIDER_ID};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::LlmError;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_EDGE: u32 = 2048;
const MAX_IMAGES: usize = 4;
const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
const INVALID: &str = "This image is empty or unreadable. Attach a valid PNG, JPEG or WebP image and send it again.";
const TOO_LARGE: &str = "This image is too large to process locally. Crop it or attach a smaller copy.";

// Consecutive tool calls resend the same screenshots. Cache at most one
// prompt's worth of conversions per endpoint, without retaining the originals.
type Cache = Mutex<VecDeque<([u8; 32], Option<String>)>>;
static IMAGE_WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub(crate) struct ImagePolicy {
    enabled: AtomicBool,
    cache: Arc<Cache>,
}

impl ImagePolicy {
    pub fn new(provider: &ResolvedProvider) -> Self {
        let rogue =
            provider.id == ROGUE_PROVIDER_ID || provider.base_url.trim_end_matches('/').eq_ignore_ascii_case(ROGUE_API);
        Self { enabled: AtomicBool::new(rogue), cache: Arc::default() }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn recognize(&self, error: &LlmError) -> bool {
        let LlmError::BadRequest(reason) = error else { return false };
        let matched = matches!(
            reason.trim(),
            "Each image must be between 1 byte and 2 MiB."
                | "Each image must be at most 2 MiB."
                | "Attach an inline PNG, JPEG, or WebP image as a base64 data URL."
                | "Attach a valid still image up to 2048 by 2048 pixels."
                | "Attach up to four images per chat request."
        );
        if matched {
            self.enabled.store(true, Ordering::Relaxed);
        }
        matched
    }

    pub async fn prepare(&self, mut body: Value, cancel: &CancellationToken) -> Result<(Value, bool), LlmError> {
        let cache = self.cache.clone();
        let work = async move {
            let permit = IMAGE_WORKERS.acquire().await.expect("image worker pool is never closed");
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let changed = fit_messages(&mut body, &cache)?;
                Ok((body, changed))
            })
            .await
            .map_err(|_| LlmError::Other("Could not prepare the image for upload.".into()))?
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(LlmError::Cancelled),
            result = work => result,
        }
    }
}

fn fit_messages(body: &mut Value, cache: &Cache) -> Result<bool, LlmError> {
    let responses = body.get("messages").is_none();
    let field = if responses { "input" } else { "messages" };
    let Some(messages) = body.get_mut(field).and_then(Value::as_array_mut) else { return Ok(false) };
    let mut changed = false;
    let mut seen = 0;
    let mut older = false;
    for message in messages.iter_mut().rev() {
        let is_user = message["role"] == "user";
        if let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) {
            for part in parts.iter_mut().rev() {
                let path = match part["type"].as_str() {
                    Some("image_url") => "/image_url/url",
                    Some("input_image") => "/image_url",
                    _ => continue,
                };
                let Some(value) = part.pointer_mut(path) else { continue };
                let Some(url) = value.as_str() else { continue };
                if seen >= MAX_IMAGES {
                    if !older {
                        return Err(LlmError::BadRequest("Attach up to four images at a time to this model.".into()));
                    }
                    *part = omitted(responses, "image limit reached");
                    changed = true;
                    continue;
                }
                match cached_fit(url, cache) {
                    Ok(replacement) => {
                        if let Some(data) = replacement {
                            *value = Value::String(data);
                            changed = true;
                        }
                        seen += 1;
                    }
                    // A broken attachment in an old turn must not block all later turns.
                    Err(_) if older => {
                        *part = omitted(responses, "could not read attachment");
                        changed = true;
                    }
                    Err(reason) => return Err(LlmError::BadRequest(reason.into())),
                }
            }
        }
        older |= is_user;
    }
    Ok(changed)
}

fn omitted(responses: bool, reason: &str) -> Value {
    let kind = if responses { "input_text" } else { "text" };
    json!({"type":kind, "text":format!("[Earlier image omitted: {reason}]")})
}

fn cached_fit(url: &str, cache: &Cache) -> Result<Option<String>, &'static str> {
    let key: [u8; 32] = Sha256::digest(url.as_bytes()).into();
    if let Some((_, data)) = cache.lock().unwrap().iter().find(|(hash, _)| hash == &key) {
        return Ok(data.clone());
    }
    let data = fit(url)?;
    let mut entries = cache.lock().unwrap();
    entries.push_front((key, data.clone()));
    entries.truncate(MAX_IMAGES);
    Ok(data)
}

/// None preserves a compliant image byte for byte. The byte cap applies to
/// the decoded file, not the base64 string and not the uncompressed pixels.
fn fit(url: &str) -> Result<Option<String>, &'static str> {
    let (prefix, encoded) = url.split_once(',').ok_or(INVALID)?;
    if !prefix.starts_with("data:image/") || !prefix.ends_with(";base64") || encoded.is_empty() {
        return Err(INVALID);
    }
    if encoded.len() > MAX_SOURCE_BYTES.div_ceil(3) * 4 {
        return Err(TOO_LARGE);
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(TOO_LARGE);
    }
    let format = image::guess_format(&bytes).map_err(|_| INVALID)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(160 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(INVALID);
    }
    if u64::from(w) * u64::from(h) > 48_000_000 {
        return Err(TOO_LARGE);
    }
    let supported = matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP);
    if supported && bytes.len() <= MAX_BYTES && w.max(h) <= MAX_EDGE {
        let canonical = format!("data:{};base64", format.to_mime_type());
        return Ok((prefix != canonical).then(|| format!("{canonical},{encoded}")));
    }
    limits.reserve(decoder.total_bytes()).map_err(|_| TOO_LARGE)?;
    let orientation = decoder.orientation().map_err(|_| INVALID)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
    image.apply_orientation(orientation);
    if w.max(h) > MAX_EDGE {
        image = image.resize(MAX_EDGE, MAX_EDGE, FilterType::Triangle);
    }
    // Prefer a lossless copy for UI text and transparent screenshots.
    if format != ImageFormat::Jpeg {
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).map_err(|_| INVALID)?;
        if png.get_ref().len() <= MAX_BYTES {
            return Ok(Some(format!("data:image/png;base64,{}", STANDARD.encode(png.into_inner()))));
        }
    }
    // Flatten transparency on white when switching to JPEG. Keep the full
    // resolution when possible, then reduce dimensions until the bytes fit.
    let mut rgb = if image.color().has_alpha() {
        let mut canvas = image::RgbaImage::from_pixel(image.width(), image.height(), image::Rgba([255; 4]));
        image::imageops::overlay(&mut canvas, &image, 0, 0);
        DynamicImage::ImageRgba8(canvas).into_rgb8()
    } else {
        image.into_rgb8()
    };
    let mut jpeg = Vec::new();
    loop {
        jpeg.clear();
        JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&rgb).map_err(|_| INVALID)?;
        if jpeg.len() <= MAX_BYTES {
            return Ok(Some(format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg))));
        }
        let scale = (MAX_BYTES as f64 / jpeg.len() as f64).sqrt() * 0.95;
        let width = (rgb.width() as f64 * scale) as u32;
        let height = (rgb.height() as f64 * scale) as u32;
        rgb = image::imageops::resize(&rgb, width.max(1), height.max(1), FilterType::Triangle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(image: &DynamicImage) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        image.write_to(&mut buf, ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    fn url(bytes: &[u8]) -> String {
        format!("data:image/png;base64,{}", STANDARD.encode(bytes))
    }

    fn checked_image(data: &str) -> DynamicImage {
        let (prefix, encoded) = data.split_once(',').unwrap();
        let bytes = STANDARD.decode(encoded).unwrap();
        assert!((1..=MAX_BYTES).contains(&bytes.len()));
        let format = image::guess_format(&bytes).unwrap();
        assert_eq!(prefix, format!("data:{};base64", format.to_mime_type()));
        let image = image::load_from_memory(&bytes).unwrap();
        assert!(image.width().max(image.height()) <= MAX_EDGE);
        image
    }

    #[test]
    fn measures_decoded_bytes_even_when_the_base64_lengths_match() {
        let mut bytes = png(&DynamicImage::new_rgba8(24, 12));
        bytes.resize(MAX_BYTES, 0);
        let exact = url(&bytes);
        assert_eq!(fit(&exact).unwrap(), None);
        bytes.push(0);
        let over = url(&bytes);
        assert_eq!(exact.len(), over.len());
        let fitted = fit(&over).unwrap().unwrap();
        assert!(checked_image(&fitted).color().has_alpha());
    }

    #[test]
    fn noisy_png_needs_lossy_compression_and_a_second_resize() {
        // Reproducible high-entropy pixels, even after lossless PNG compression.
        let mut pixels = image::RgbImage::new(1600, 1200);
        let mut x = 7u32;
        for b in pixels.as_mut() {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        let bytes = png(&DynamicImage::ImageRgb8(pixels));
        assert!(bytes.len() > MAX_BYTES);
        let fitted = fit(&url(&bytes)).unwrap().unwrap();
        assert!(fitted.starts_with("data:image/jpeg;base64,"));
        let image = checked_image(&fitted);
        assert!(image.width() < 1600);
        assert!((image.width() * 3).abs_diff(image.height() * 4) < 5);
    }

    #[test]
    fn responses_resize_by_long_edge_and_reuse_conversion() {
        let data = url(&png(&DynamicImage::new_rgba8(64, 4096)));
        let mut body = json!({"input":[{"role":"user","content":[
            {"type":"input_text","text":"hi"},
            {"type":"input_image","image_url":data,"detail":"auto"}
        ]}]});
        let mut again = body.clone();
        let cache = Cache::default();
        assert!(fit_messages(&mut body, &cache).unwrap());
        let part = &body["input"][0]["content"][1];
        assert_eq!(part["detail"], "auto");
        let image = checked_image(part["image_url"].as_str().unwrap());
        assert_eq!((image.width(), image.height()), (32, 2048));
        assert!(fit_messages(&mut again, &cache).unwrap());
        assert_eq!(body, again);
        assert_eq!(cache.lock().unwrap().len(), 1);
    }

    #[test]
    fn empty_image_fails_locally_but_does_not_poison_future_turns() {
        let mut body = json!({"messages":[{"role":"user","content":[
            {"type":"image_url","image_url":{"url":"data:image/png;base64,"}}
        ]}]});
        let cache = Cache::default();
        assert!(matches!(fit_messages(&mut body, &cache), Err(LlmError::BadRequest(msg)) if msg == INVALID));
        body["messages"].as_array_mut().unwrap().push(json!({"role":"user","content":"Continue."}));
        assert!(fit_messages(&mut body, &cache).unwrap());
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert_eq!(body["messages"][1]["content"], "Continue.");
    }

    #[test]
    fn drops_only_older_images_when_newest_four_fit() {
        let data = url(&png(&DynamicImage::new_rgb8(16, 16)));
        let part = json!({"type":"image_url","image_url":{"url":data}});
        let mut body = json!({"messages":[
            {"role":"user","content":[part]},
            {"role":"user","content":vec![part.clone(); MAX_IMAGES]}
        ]});
        let cache = Cache::default();
        assert!(fit_messages(&mut body, &cache).unwrap());
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert!(body["messages"][1]["content"].as_array().unwrap().iter().all(|p| p == &part));
        body["messages"][1]["content"].as_array_mut().unwrap().push(part);
        assert!(matches!(fit_messages(&mut body, &cache), Err(LlmError::BadRequest(_))));
    }
}
