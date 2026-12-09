// Adapted from MailCraft (https://github.com/ZIDAN44/mailcraft), commit c3510d13,
// crates/ui-egui/src/reading/attachments.rs (`decode_pixels`). MIT OR Apache-2.0.
// Changed: only on the user's request, from the approval dialog, never as a thumbnail; on a
// thread of its own with the answer sent back (a hostile file can be slow); a picture is
// refused before decoding when its input is over 20 MB or it has more than 40 megapixels, and
// its decoder's allocation is capped to that; text shown as text (new); errors said rather than
// dropped; video frames removed; no PDF pages (MailCraft drew them).

//! Attachment previews the user asked for, drawn by MailALM itself (PLAN.md, section 10.1): a
//! picture decoded in Rust with size limits, and text shown as text. No external program is
//! started. A PDF is never drawn here: its streams decompress without a cap a sender cannot pass
//! (a few KB can fill the memory); it is saved, or opened with Windows after a confirmation.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use mailalm_safety::Preview;

use crate::i18n::{tr, trf};

/// The largest picture decoded.
const MAX_IMAGE_INPUT: usize = 20 << 20;
/// The most pixels a picture may have (40 megapixels).
const MAX_PIXELS: u64 = 40_000_000;
/// The widest or tallest picture accepted, whatever its pixel count.
const MAX_IMAGE_SIDE: u32 = 40_000;
/// The most text shown.
const MAX_TEXT: usize = 256 << 10;
/// The longest side of a texture made here, below the graphics card's own limit.
const MAX_SIDE: u32 = 4096;

/// What the preview thread hands back.
pub enum Rendered {
    Image(egui::ColorImage),
    Text(String),
    Failed(String),
}

/// Starts drawing a preview of `bytes` on a thread of its own. The answer comes on the receiver
/// (and the window is woken); if the thread cannot start or stops, the sender is dropped.
pub fn start(ctx: &egui::Context, kind: Preview, bytes: Arc<Vec<u8>>) -> Receiver<Rendered> {
    let (tx, rx) = mpsc::channel();
    let side = u32::try_from(ctx.input(|i| i.max_texture_side)).unwrap_or(u32::MAX).clamp(2, MAX_SIDE);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("mailalm-preview".to_owned()).spawn(move || {
        let r = render(kind, &bytes, side);
        let _ = tx.send(r);
        ctx.request_repaint();
    });
    rx
}

fn render(kind: Preview, bytes: &[u8], side: u32) -> Rendered {
    match kind {
        Preview::Image => match decode_pixels(bytes, side) {
            Ok(img) => Rendered::Image(img),
            Err(e) => Rendered::Failed(e),
        },
        Preview::Text => Rendered::Text(text(bytes)),
    }
}

/// A picture's pixels, at most `side` pixels on a side. Size and allocation are checked before
/// decoding.
fn decode_pixels(data: &[u8], side: u32) -> Result<egui::ColorImage, String> {
    if data.len() > MAX_IMAGE_INPUT {
        return Err(trf!("The picture is larger than {size} MB: it is not previewed. Save it to look at it.", size = MAX_IMAGE_INPUT >> 20));
    }
    let unreadable = |_| tr("The picture could not be read.").to_owned();
    let (w, h) = image::ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(unreadable)?.into_dimensions().map_err(|_| tr("The picture could not be read.").to_owned())?;
    if u64::from(w).saturating_mul(u64::from(h)) > MAX_PIXELS || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
        return Err(trf!("The picture is {width} x {height} pixels, more than MailALM previews (40 megapixels).", width = w, height = h));
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_PIXELS * 4 + (64 << 20));
    let mut reader = image::ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(unreadable)?;
    reader.limits(limits);
    let decoded = reader.decode().map_err(|e| trf!("The picture could not be decoded: {error}", error = e))?;
    let img = if decoded.width() > side || decoded.height() > side { decoded.thumbnail(side, side) } else { decoded }.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// The text of a file, at most [`MAX_TEXT`] of it: UTF-8, UTF-16 with its mark, or else Latin-1;
/// control and invisible characters removed.
fn text(bytes: &[u8]) -> String {
    let sample = bytes.get(..MAX_TEXT).unwrap_or(bytes);
    let pairs = |rest: &[u8], big: bool| -> String {
        let units = rest.chunks_exact(2).map(|c| {
            let (a, b) = (c.first().copied().unwrap_or(0), c.get(1).copied().unwrap_or(0));
            if big { u16::from_be_bytes([a, b]) } else { u16::from_le_bytes([a, b]) }
        });
        char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect()
    };
    let s = if let Some(rest) = sample.strip_prefix(b"\xFF\xFE") {
        pairs(rest, false)
    } else if let Some(rest) = sample.strip_prefix(b"\xFE\xFF") {
        pairs(rest, true)
    } else {
        let body = sample.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(sample);
        match std::str::from_utf8(body) {
            Ok(s) => s.to_owned(),
            Err(e) if e.error_len().is_none() => String::from_utf8_lossy(body.get(..e.valid_up_to()).unwrap_or(body)).into_owned(),
            Err(_) => body.iter().map(|&c| char::from(c)).collect(),
        }
    };
    let mut t = mailalm_mime::clean_text(&s);
    if bytes.len() > MAX_TEXT {
        t.push_str("\n\n");
        t.push_str(&trf!("[MailALM: only the first {size} KB are shown.]", size = MAX_TEXT >> 10));
    }
    t
}
