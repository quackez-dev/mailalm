//! MailALM's icon on its windows (the main one and each compose window), for the taskbar and the
//! title bar. It is the icon `build.rs` puts in `mailalm.exe` (`windows/mailalm.ico`): the
//! executable's own icon only names the program in Explorer; each window still needs its own.
//! The .ico holds PNG pictures; the largest is decoded with the `image` crate's PNG reader, which
//! eframe already uses for this (`eframe::icon_data::from_png_bytes`).

use std::sync::{Arc, OnceLock};

use egui::IconData;

const ICO: &[u8] = include_bytes!("../windows/mailalm.ico");

/// The PNG signature.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The icon, decoded once; empty (no icon set) if it could not be read.
pub fn icon() -> Arc<IconData> {
    static ICON: OnceLock<Arc<IconData>> = OnceLock::new();
    let icon = ICON.get_or_init(|| {
        let data = largest_png(ICO).and_then(|png| eframe::icon_data::from_png_bytes(png).ok()).unwrap_or_default();
        Arc::new(data)
    });
    Arc::clone(icon)
}

/// The picture of the icon for `side` pixels, decoded: the smallest at least that wide (the
/// largest when none is). The title bar's mark: at 100 % the 16-pixel picture, drawn for that size,
/// rather than the 256-pixel one blurred down.
pub fn picture(side: u32) -> Option<IconData> {
    let pngs = pngs(ICO)?;
    let fitting = pngs.iter().filter(|(w, _)| *w >= side).min_by_key(|(w, _)| *w);
    let (_, png) = fitting.or_else(|| pngs.iter().max_by_key(|(w, _)| *w))?;
    eframe::icon_data::from_png_bytes(png).ok()
}

/// The largest PNG picture of an .ico file.
fn largest_png(ico: &[u8]) -> Option<&[u8]> {
    let mut best: Option<(u32, &[u8])> = None;
    for (width, bytes) in pngs(ico)? {
        if best.is_none_or(|(w, _)| width > w) {
            best = Some((width, bytes));
        }
    }
    best.map(|(_, bytes)| bytes)
}

/// The PNG pictures of an .ico file and their widths (its directory: a 6-byte header, then 16
/// bytes per picture: width, height, …, size and offset of its data). None if it is no icon.
fn pngs(ico: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let u16_at = |at: usize| ico.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| ico.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let mut out = Vec::new();
    for n in 0..usize::from(u16_at(4)?) {
        let entry = 6 + 16 * n;
        // A width of 0 means 256.
        let width = match *ico.get(entry)? {
            0 => 256,
            w => u32::from(w),
        };
        let size = usize::try_from(u32_at(entry + 8)?).ok()?;
        let offset = usize::try_from(u32_at(entry + 12)?).ok()?;
        let Some(bytes) = ico.get(offset..offset.checked_add(size)?) else { continue };
        if bytes.starts_with(PNG) {
            out.push((width, bytes));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_picture_of_the_icon_is_read() {
        let png = largest_png(ICO).expect("a PNG picture in mailalm.ico");
        // The IHDR chunk's width and height, after the signature and the chunk's length and type.
        let side = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
        assert_eq!((side(16), side(20)), (256, 256));
        let icon = eframe::icon_data::from_png_bytes(png).expect("decoded");
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (256, 256, 256 * 256 * 4));
    }

    #[test]
    fn the_title_bar_gets_the_picture_made_for_its_size() {
        let side = |n: u32| picture(n).map(|icon| (icon.width, icon.height));
        assert_eq!(side(16), Some((16, 16)));
        // 125 %: the 20-pixel picture; 150 %: the 24-pixel one.
        assert_eq!(side(20), Some((20, 20)));
        assert_eq!(side(24), Some((24, 24)));
        // Between two sizes, the larger; past the largest, the largest.
        assert_eq!(side(33), Some((40, 40)));
        assert_eq!(side(300), Some((256, 256)));
    }

    #[test]
    fn a_file_that_is_no_icon_gives_nothing() {
        assert_eq!(largest_png(b""), None);
        assert_eq!(largest_png(b"\x89PNG\r\n\x1a\n...."), None);
        // A directory pointing past the end of the file.
        let mut ico = vec![0, 0, 1, 0, 1, 0];
        ico.extend_from_slice(&[0, 0, 0, 0, 1, 0, 32, 0, 0xff, 0, 0, 0, 22, 0, 0, 0]);
        assert_eq!(largest_png(&ico), None);
    }
}
