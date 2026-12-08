//! The icon of an attachment's kind, as eM Client draws it before the name: a small page in the
//! kind's colour with its letters (W for Word, X for Excel, PDF…), a picture's own sign, and a
//! plain grey page for the rest. The kind is read from the file's extension, else its declared
//! type: it only says what the file claims to be; what it really is, is the review's
//! (`mailalm_safety`).

use egui::epaint::PathShape;
use egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, Vec2, pos2};

use crate::fonts;
use crate::icons::{self, Icon};

/// What an attachment's icon shows: its letters (none for a picture: the picture sign), and its
/// colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileKind {
    pub letters: String,
    pub color: Color32,
    pub picture: bool,
}

/// The kinds by extension: the extensions, the letters, the colour.
const KINDS: [(&[&str], &str, Color32); 10] = [
    (&["doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "rtf"], "W", Color32::from_rgb(0x2b, 0x57, 0x9a)),
    (&["xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "ods", "csv"], "X", Color32::from_rgb(0x21, 0x73, 0x46)),
    (&["ppt", "pptx", "pptm", "pps", "ppsx", "pot", "potx", "odp"], "P", Color32::from_rgb(0xc4, 0x3e, 0x1c)),
    (&["pdf"], "PDF", Color32::from_rgb(0xd9, 0x30, 0x25)),
    (&["zip", "7z", "rar", "gz", "tgz", "tar", "bz2", "xz", "cab", "iso"], "ZIP", Color32::from_rgb(0xa8, 0x6e, 0x12)),
    (&["txt", "md", "log", "text"], "TXT", Color32::from_rgb(0x5f, 0x69, 0x74)),
    (&["ics", "vcs"], "ICS", Color32::from_rgb(0x0b, 0x7a, 0x75)),
    (&["eml", "msg"], "MSG", Color32::from_rgb(0x2f, 0x6f, 0xe0)),
    (&["mp3", "wav", "m4a", "ogg", "flac", "aac", "mp4", "mov", "avi", "mkv", "webm"], "", Color32::from_rgb(0x7c, 0x4f, 0xd6)),
    (&["exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "js", "jse", "wsf", "hta", "lnk", "jar"], "EXE", Color32::from_rgb(0xb3, 0x26, 0x1e)),
];

/// The extensions of pictures.
const PICTURES: [&str; 11] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "heic", "heif", "tif", "tiff", "svg"];

/// The grey of a kind MailALM has no icon for.
const OTHER: Color32 = Color32::from_rgb(0x6b, 0x73, 0x7c);

/// The kind of an attachment named `name`, declared as `declared_type` (its MIME type).
pub fn file_kind(name: &str, declared_type: &str) -> FileKind {
    let ext = name.rsplit_once('.').map(|(_, e)| e.trim().to_ascii_lowercase()).unwrap_or_default();
    let declared = declared_type.trim().to_ascii_lowercase();
    if PICTURES.contains(&ext.as_str()) || (ext.is_empty() && declared.starts_with("image/")) {
        return FileKind { letters: String::new(), color: Color32::from_rgb(0x0e, 0x8a, 0x7e), picture: true };
    }
    if let Some((_, letters, color)) = KINDS.iter().find(|(exts, ..)| exts.contains(&ext.as_str())) {
        // Sound and video: a note-less page of their colour, with their extension.
        let letters = if letters.is_empty() { short(&ext) } else { (*letters).to_owned() };
        return FileKind { letters, color: *color, picture: false };
    }
    if ext.is_empty() && declared == "application/pdf" {
        return FileKind { letters: "PDF".to_owned(), color: KINDS[3].2, picture: false };
    }
    FileKind { letters: short(&ext), color: OTHER, picture: false }
}

/// An extension as a page's letters: its first four letters and digits, in capitals.
fn short(ext: &str) -> String {
    ext.chars().filter(char::is_ascii_alphanumeric).take(4).collect::<String>().to_ascii_uppercase()
}

/// The icon of an attachment's kind, `height` points high, centred on `centre`: a page with its
/// top right corner folded, in the kind's colour, its letters (or the picture sign) in white.
pub fn paint(painter: &Painter, centre: Pos2, height: f32, name: &str, declared_type: &str) {
    let kind = file_kind(name, declared_type);
    let rect = Rect::from_center_size(centre, Vec2::new((height * 0.8).round(), height));
    let fold = height * 0.28;
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let page = vec![pos2(l, t), pos2(r - fold, t), pos2(r, t + fold), pos2(r, b), pos2(l, b)];
    painter.add(PathShape::convex_polygon(page, kind.color, Stroke::NONE));
    // The fold: lighter, as paper turned over.
    let corner = vec![pos2(r - fold, t), pos2(r, t + fold), pos2(r - fold, t + fold)];
    painter.add(PathShape::convex_polygon(corner, Color32::from_rgba_unmultiplied(255, 255, 255, 110), Stroke::NONE));
    let inside = pos2(rect.center().x, t + height * 0.6);
    if kind.picture {
        icons::paint_with(painter, Rect::from_center_size(inside, Vec2::splat(height * 0.5)), Icon::Image, Color32::WHITE, 2.0);
        return;
    }
    let size = match kind.letters.chars().count() {
        0 => return,
        1 => height * 0.5,
        2 => height * 0.38,
        3 => height * 0.3,
        _ => height * 0.25,
    };
    painter.text(inside, Align2::CENTER_CENTER, &kind.letters, fonts::bold(size), Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_names_the_kind() {
        assert_eq!(file_kind("SOW Display - redline (2.4).docx", "application/octet-stream").letters, "W");
        assert_eq!(file_kind("budget.XLSM", "").letters, "X");
        assert_eq!(file_kind("deck.pptx", "").letters, "P");
        assert_eq!(file_kind("plan.pdf", "").letters, "PDF");
        assert_eq!(file_kind("setup.exe", "application/pdf").letters, "EXE", "the name wins over the declared type");
        assert!(file_kind("photo.JPG", "").picture);
        assert_eq!(file_kind("clip.mp4", "").letters, "MP4");
    }

    #[test]
    fn without_an_extension_the_declared_type_is_read() {
        assert!(file_kind("scan", "image/png").picture);
        assert_eq!(file_kind("statement", "application/pdf").letters, "PDF");
        let other = file_kind("README", "text/plain");
        assert_eq!((other.letters.as_str(), other.color), ("", OTHER));
    }

    #[test]
    fn an_unknown_extension_shows_its_first_letters() {
        let k = file_kind("model.step", "");
        assert_eq!((k.letters.as_str(), k.color, k.picture), ("STEP", OTHER, false));
        assert_eq!(file_kind("a.tar.gz", "").letters, "ZIP");
        assert_eq!(file_kind("odd.<>x", "").letters, "X");
    }
}
