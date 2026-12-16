//! MailALM's rich-text editor, written for MailALM on egui (decision of 2026-11-25: not
//! WordCraft's engine).
//!
//! - The model ([`Document`]): paragraphs (normal, heading 1-3, bulleted or numbered list item
//!   with a nesting level, quoted any number of times, part of the signature or not) of runs of
//!   text with marks (bold, italic, underline, strike), a palette colour and a link
//!   (`https`, `http` or `mailto` only); pictures (PNG, JPEG, GIF, checked by their content and
//!   capped) in paragraphs of their own, each at its own size or at the width the user chose.
//! - The edits ([`Editor`]): typing, deleting, Enter (lists go on, an empty item ends them),
//!   marks, kinds, indenting, links, pictures, copy and paste, word moves, undo and redo. All
//!   pure, so they are tested without a window.
//! - The widget ([`RichEditor`]) and its [`toolbar`]; read-only, it can show a document without
//!   changing it, its links reported to the window ([`LinkHit`]), never opened here.
//! - What the reading pane shows ([`MessageHtml`], drawn by [`HtmlReader`]): a received
//!   message's HTML laid out by MailALM, without a web engine, apart from the editor's model:
//!   blocks, tables (column widths, `colspan`, `rowspan`), background and text colours, font
//!   sizes, widths and centring, borders, links drawn as buttons, pictures, from inline styles
//!   and HTML attributes only; nothing run, nothing fetched (its web pictures are listed, as
//!   [`RemoteImage`]s). In the dark theme its colours' lightness is inverted, text keeping its
//!   contrast. Its links are reported as the editor's are ([`LinkHit`]); its pictures can be
//!   copied, and the one to save is reported to the window.
//! - What is sent: [`to_html`] (a small, safe HTML), [`plain_text`] (its alternative) and
//!   [`html_body`] (both, with the pictures, for `mailalm_mime::Outgoing::html`; a draft's), or
//!   [`html_body_to_send`] (the pictures made smaller resampled to the size chosen).
//! - What is quoted or pasted: [`import_html`], from untrusted HTML to the model, fetching
//!   nothing; [`import_message_html`], which also lists the web pictures a message names
//!   ([`RemoteImage`]) and shows those the window fetched after the user asked.
//! - Where a signature goes ([`signature_slot`]): above a reply's quoted text.
//! - What a corrector needs: [`TextMap`] and [`Editor::replace_text`], over the document's text
//!   in UTF-8 byte offsets (Antidote's `Texteur` is built on them by the compose window).
#![cfg_attr(test, allow(clippy::unwrap_used))]

mod css;
mod editor;
mod html_in;
mod html_layout;
mod html_out;
mod html_reader;
mod html_view;
mod model;
mod picture;
mod text;
mod widget;

pub use editor::{Editor, ListKind, MAX_PARAGRAPHS, MAX_TEXT, MAX_UNDO, signature_slot};
pub use html_in::{Imported, MAX_IMPORT_HTML, RemoteImage, import_html, import_message_html};
pub use html_out::{html_body, html_body_to_send, plain_text, to_html};
pub use html_reader::HtmlReader;
pub use html_view::MessageHtml;
pub use model::{Color, Document, Format, Kind, Link, MAX_LEVEL, MAX_NUMBER, MAX_QUOTE, Mark, OBJECT, Paragraph, Pos, Run, Selection};
pub use picture::{ImageError, InlineImage, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE, MAX_IMAGES, MAX_IMAGES_BYTES, MIN_PICTURE_WIDTH, is_valid_content_id, sniff};
pub use text::TextMap;
pub use widget::{IconPainter, LinkHit, RichEditor, ToolbarIcon, ToolbarLook, ToolbarRequest, ToolbarState, set_toolbar_look, toolbar, toolbar_with};

/// How the toolbar's texts are translated: the app's lookup, set as it starts. English until then.
static TRANSLATE: std::sync::OnceLock<fn(&'static str) -> &'static str> = std::sync::OnceLock::new();

/// Gives the editor the app's translation of its texts (written in English, the lookup's key).
pub fn set_translator(translate: fn(&'static str) -> &'static str) {
    let _ = TRANSLATE.set(translate);
}

/// A text of the toolbar, in the interface's language.
pub(crate) fn tr(english: &'static str) -> &'static str {
    TRANSLATE.get().map_or(english, |translate| translate(english))
}

#[cfg(test)]
mod tests;
