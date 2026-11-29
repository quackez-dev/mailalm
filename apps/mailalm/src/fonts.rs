//! The mockups' font, Inter (4.1, SIL Open Font License 1.1: `fonts/Inter-LICENSE.txt`), in four
//! weights. Regular is the interface's proportional font; Medium, SemiBold and Bold are families of
//! their own, given by [`medium`], [`semibold`] and [`bold`] (egui draws one weight per family).
//! egui's own fonts stay behind them for the symbols Inter does not have (emoji, ⚑, 📎).

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily, FontId};

const REGULAR: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");
const MEDIUM: &[u8] = include_bytes!("../fonts/Inter-Medium.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../fonts/Inter-SemiBold.ttf");
const BOLD: &[u8] = include_bytes!("../fonts/Inter-Bold.ttf");

const MEDIUM_FAMILY: &str = "Inter-Medium";
const SEMIBOLD_FAMILY: &str = "Inter-SemiBold";
const BOLD_FAMILY: &str = "Inter-Bold";

/// Inter as the interface's font, in its four weights. Called once, as the app starts.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(definitions());
}

fn definitions() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    // egui's proportional fonts, kept behind Inter for the characters Inter lacks.
    let fallbacks = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (name, bytes) in [("Inter-Regular", REGULAR), (MEDIUM_FAMILY, MEDIUM), (SEMIBOLD_FAMILY, SEMIBOLD), (BOLD_FAMILY, BOLD)] {
        defs.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    if let Some(proportional) = defs.families.get_mut(&FontFamily::Proportional) {
        proportional.insert(0, "Inter-Regular".to_owned());
    }
    // The monospace text (message sources, keys) keeps egui's Hack, with Inter for what Hack lacks.
    if let Some(monospace) = defs.families.get_mut(&FontFamily::Monospace) {
        monospace.push("Inter-Regular".to_owned());
    }
    for family in [MEDIUM_FAMILY, SEMIBOLD_FAMILY, BOLD_FAMILY] {
        let mut list = vec![family.to_owned()];
        list.extend(fallbacks.iter().cloned());
        defs.families.insert(FontFamily::Name(family.into()), list);
    }
    defs
}

/// Inter Regular (400) at `size`: the same as `FontId::proportional(size)`.
pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Inter Medium (500) at `size`: buttons, list senders, navigation.
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM_FAMILY.into()))
}

/// Inter SemiBold (600) at `size`: titles, unread subjects, section heads.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD_FAMILY.into()))
}

/// Inter Bold (700) at `size`: the window title, big headings (the mockups' 700 and 800).
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD_FAMILY.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_weights_are_truetype_files() {
        for bytes in [REGULAR, MEDIUM, SEMIBOLD, BOLD] {
            assert_eq!(&bytes[..4], &[0, 1, 0, 0]);
        }
    }

    #[test]
    fn every_family_has_inter_first_and_egui_behind() {
        let defs = definitions();
        let proportional = &defs.families[&FontFamily::Proportional];
        assert_eq!(proportional[0], "Inter-Regular");
        assert!(proportional.len() > 1);
        for family in [MEDIUM_FAMILY, SEMIBOLD_FAMILY, BOLD_FAMILY] {
            let list = &defs.families[&FontFamily::Name(family.into())];
            assert_eq!(list[0], family);
            assert_eq!(&list[1..], &proportional[1..]);
            for name in list {
                assert!(defs.font_data.contains_key(name), "{name}");
            }
        }
    }
}
