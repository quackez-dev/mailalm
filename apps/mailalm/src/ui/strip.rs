//! The attachments of the message read, as a strip under its header (as eM Client shows them):
//! one small chip each, all of them shown, wrapping on as many lines as needed.
//!
//! - The pictures its HTML shows (`cid:`) are left out: they are in the text. A link shows them.
//! - A click selects one; Ctrl+click and Shift+click several (`selection.rs`, as in the message
//!   list). A double-click reviews one. A right-click offers Review…, Save as…, Save to folder…,
//!   Select all and Save all to folder….
//! - Saving decodes the files chosen (the account's worker, as for a review), checks them
//!   (`mailalm_safety`), and writes them with the Mark-of-the-Web. When one of them can harm the
//!   PC, a confirmation lists what was found first; nothing is written before the user's answer.
//!   Save to folder… never replaces a file: "(2)" is added to the new name.
//! - The selection can be dragged to a folder of Explorer (`drag.rs`). A file that can harm the PC
//!   cannot be dragged: its name says so before anything is decoded, its content after; Save to
//!   folder… is the way, with its confirmation.

use std::path::PathBuf;

use egui::epaint::Shadow;
use egui::{Align, Align2, Button, Color32, CursorIcon, Frame, Id, Layout, Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use mailalm_engine::{Command, Reviewed};
use mailalm_mime::AttachmentInfo;
use mailalm_safety::files::{Mark, folder_name, save_marked, save_marked_into};
use mailalm_safety::{Input, Report, Severity, assess};

use super::selection::{Click, Selection};
use super::{MailApp, menu_item, size_text};
use crate::agenda::look;
use crate::attachments;
use crate::drag::{self, Dragged};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::mailbox::MessageKey;
use crate::theme as t;

/// The widest a chip's name is drawn; a longer one is cut with "…" (its tooltip has it whole).
const CHIP_NAME: f32 = 220.0;

/// The strip of one message: its selection, whether the pictures of the text are listed, and
/// what went wrong last (a drag that could not start).
#[derive(Default)]
pub(super) struct StripState {
    selection: Selection<usize>,
    show_inline: bool,
    notice: Option<String>,
}

/// What the strip asks the app to do.
pub(super) enum StripAction {
    /// The approval dialog of one attachment.
    Review(usize),
    /// Save as… one attachment.
    SaveAs(usize),
    /// Save to folder… these attachments.
    SaveToFolder(Vec<usize>),
    /// These attachments are being dragged out.
    Drag(Vec<usize>),
}

/// The worst danger a report holds, in a sentence.
fn worst(report: &Report) -> Option<String> {
    report.warnings.iter().find(|w| w.severity() == Severity::Danger).map(|w| w.text())
}

/// The danger an attachment's name alone shows (a program, a script, macros, a double
/// extension…), before anything is decoded. The name judged is the one a file saved to a folder
/// gets (`assess` cuts and cleans it as `folder_name` does).
pub(super) fn name_danger(a: &AttachmentInfo) -> Option<String> {
    named_danger(&a.name, &a.declared_type)
}

/// The danger a name alone shows, for a file of the type declared.
fn named_danger(name: &str, declared_type: &str) -> Option<String> {
    worst(&assess(&Input { raw_name: name, name, declared_type, bytes: &[] }))
}

/// A small link of the strip's header.
fn link(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Link::new(RichText::new(text).size(12.0).color(t::accent_text())))
}

/// Draws the strip of `list` (every attachment of the message, in its order: the indexes are
/// the worker's). `reviewed` tells which ones were reviewed in this session.
pub(super) fn show(ui: &mut Ui, list: &[AttachmentInfo], state: &mut StripState, reviewed: &dyn Fn(usize) -> bool) -> Option<StripAction> {
    let hidden = list.iter().filter(|a| a.inline).count();
    let listed = list.len() - hidden;
    let order: Vec<usize> = list.iter().enumerate().filter(|(_, a)| state.show_inline || !a.inline).map(|(i, _)| i).collect();
    // What left the strip (the pictures hidden again) leaves the selection.
    if state.selection.in_order(&order).iter().any(|i| !order.contains(i)) {
        state.selection.clear();
    }
    let mut action: Option<StripAction> = None;
    Frame::new().inner_margin(Margin { left: 24, right: 24, top: 10, bottom: 10 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 7.0;
        ui.set_width(ui.available_width());
        // The header: the count, the pictures left out, Select all and Save all to folder….
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
            icons::paint(ui.painter(), r, Icon::Clip, t::muted());
            let count = match listed {
                0 => None,
                1 => Some(tr("1 attachment · locked until you review each one").to_owned()),
                n => Some(trf!("{count} attachments · locked until you review each one", count = n)),
            };
            if let Some(text) = count {
                ui.label(RichText::new(text).size(12.0).color(t::muted()));
            }
            if hidden > 0 {
                if listed > 0 {
                    ui.label(RichText::new("·").size(12.0).color(t::faint()));
                }
                let note = if hidden == 1 { tr("1 picture shown in the message is not listed").to_owned() } else { trf!("{count} pictures shown in the message are not listed", count = hidden) };
                ui.label(RichText::new(note).size(12.0).color(t::faint()));
                if link(ui, if state.show_inline { tr("Hide them") } else { tr("Show them") }).clicked() {
                    state.show_inline = !state.show_inline;
                }
            }
            if !order.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if link(ui, tr("Save all to folder…")).clicked() {
                        action = Some(StripAction::SaveToFolder(order.clone()));
                    }
                    if link(ui, tr("Select all")).clicked() {
                        state.selection.all(&order);
                    }
                });
            }
        });
        if order.is_empty() {
            return;
        }
        // The chips.
        let modifiers = ui.input(|i| i.modifiers);
        let how = Click::of(modifiers.command || modifiers.ctrl, modifiers.shift);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for &index in &order {
                let Some(a) = list.get(index) else { continue };
                let danger = name_danger(a);
                let response = chip(ui, a, state.selection.contains(&index), reviewed(index), danger.as_deref());
                if response.clicked() {
                    state.selection.click(index, how, &order);
                    state.notice = None;
                }
                if response.double_clicked() {
                    action = Some(StripAction::Review(index));
                }
                if response.secondary_clicked() {
                    state.selection.context(&index);
                }
                if response.drag_started() {
                    // An attachment not selected is dragged alone.
                    state.selection.context(&index);
                    state.notice = None;
                    action = Some(StripAction::Drag(state.selection.in_order(&order)));
                }
                response.context_menu(|ui| {
                    let n = state.selection.len().max(1);
                    let heading = if n == 1 { tr("1 attachment selected").to_owned() } else { trf!("{count} attachments selected", count = n) };
                    ui.label(look::caps(&heading));
                    if menu_item(ui, Icon::Shield, tr("Review…"), true) {
                        action = Some(StripAction::Review(index));
                    }
                    if menu_item(ui, Icon::Download, tr("Save as…"), n == 1) {
                        action = Some(StripAction::SaveAs(index));
                    }
                    if menu_item(ui, Icon::Folder, tr("Save to folder…"), true) {
                        action = Some(StripAction::SaveToFolder(state.selection.in_order(&order)));
                    }
                    ui.separator();
                    if menu_item(ui, Icon::Check, tr("Select all"), true) {
                        state.selection.all(&order);
                    }
                    if menu_item(ui, Icon::Archive, tr("Save all to folder…"), true) {
                        action = Some(StripAction::SaveToFolder(order.clone()));
                    }
                });
            }
        });
        ui.label(
            RichText::new(tr("Click to select · Ctrl+click or Shift+click for several · right-click for actions · drag to a folder in Explorer"))
                .size(11.0)
                .color(t::faint()),
        );
        // What the selection cannot do, and what went wrong last.
        let blocked: Vec<&str> = state.selection.in_order(&order).iter().filter_map(|i| list.get(*i)).filter(|a| name_danger(a).is_some()).map(|a| a.name.as_str()).collect();
        if !blocked.is_empty() {
            band(ui, &trf!("Cannot be dragged: {names}. A file that can harm your PC is saved with Save to folder…, which asks you to confirm.", names = blocked.join(", ")));
        }
        if let Some(notice) = &state.notice {
            band(ui, notice);
        }
    });
    action
}

/// A red line of the strip: its alert icon and its text.
fn band(ui: &mut Ui, text: &str) {
    Frame::new().fill(t::danger_bg()).corner_radius(6).inner_margin(Margin::symmetric(9, 5)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
            icons::paint_with(ui.painter(), r, Icon::Alert, t::danger(), 2.2);
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(t::danger())).wrap());
        });
    });
}

/// One chip: its kind's icon (`file_kind.rs`) with the lock (or the check once reviewed), its name (cut at
/// [`CHIP_NAME`]), its size, and a red triangle when its name says it can harm the PC.
fn chip(ui: &mut Ui, a: &AttachmentInfo, selected: bool, reviewed: bool, danger: Option<&str>) -> Response {
    let font = fonts::regular(12.0);
    let name_width = ui.painter().layout_no_wrap(a.name.clone(), font.clone(), t::text()).size().x.min(CHIP_NAME);
    let size = size_text(a.size);
    let size_width = ui.painter().layout_no_wrap(size.clone(), font.clone(), t::faint()).size().x;
    let alert = if danger.is_some() { 7.0 + 13.0 } else { 0.0 };
    let width = 6.0 + 20.0 + 7.0 + name_width + 7.0 + size_width + alert + 9.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width.ceil(), 28.0), Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        // Selected: outlined in the accent on the selected folder's grey; the name, size and
        // badges keep their colours.
        let (fill, border) = if selected {
            (t::folder_sel(), t::accent())
        } else if response.hovered() {
            (t::raised(), t::line())
        } else {
            (t::panel2(), t::line())
        };
        p.rect(rect, 6.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        let tile = Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), Vec2::splat(20.0));
        crate::file_kind::paint(p, tile.center(), 18.0, &a.name, &a.declared_type);
        // The lock (or the check) in a small round badge on the icon's corner.
        let corner = pos2(tile.right() - 2.5, tile.bottom() - 2.5);
        let (badge, ink) = if reviewed { (t::ok_bg(), t::ok()) } else { (t::warn_bg(), attachments::lock_color(false)) };
        p.circle_filled(corner, 5.5, badge);
        icons::paint_with(p, Rect::from_center_size(corner, Vec2::splat(8.0)), if reviewed { Icon::Check } else { Icon::Lock }, ink, 3.0);
        let mut x = tile.right() + 7.0;
        look::text_cut(p, pos2(x, rect.center().y), Align2::LEFT_CENTER, &a.name, font.clone(), t::text(), name_width + 1.0);
        x += name_width + 7.0;
        p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, &size, font, t::faint());
        if danger.is_some() {
            x += size_width + 7.0;
            icons::paint_with(p, Rect::from_center_size(pos2(x + 6.5, rect.center().y), Vec2::splat(13.0)), Icon::Alert, t::danger(), 2.2);
        }
    }
    let status = match danger {
        Some(d) => d.to_owned(),
        None if reviewed => tr("Reviewed: its lock is open for this session.").to_owned(),
        None => tr("Locked: right-click, then Review…, to check what it really is.").to_owned(),
    };
    response.on_hover_text(format!("{}\n{} · {}\n{status}", a.name, size, a.declared_type))
}

/// What the attachments of a [`Batch`] are decoded for.
pub(super) enum Purpose {
    /// Save as…, to the path chosen.
    SaveAs(PathBuf),
    /// Save to folder…, in the folder chosen.
    Folder(PathBuf),
    /// A drag to Explorer, while the mouse button is held.
    Drag,
}

/// Attachments being decoded to be saved or dragged.
pub(super) struct Batch {
    key: MessageKey,
    purpose: Purpose,
    /// The sender, as the confirmation names them.
    sender: String,
    items: Vec<Item>,
    /// The confirmation is open: one of the files can harm the PC.
    confirm: bool,
    /// The main window was brought forward for the confirmation.
    raised: bool,
}

struct Item {
    index: usize,
    info: AttachmentInfo,
    result: Option<Result<Box<Reviewed>, String>>,
}

impl Item {
    /// What can harm the PC in it, once decoded: its content, or the name it is written under
    /// when the user typed one (Save as…), the name that will be on the disk.
    fn danger(&self, purpose: &Purpose) -> Option<String> {
        let Some(Ok(r)) = &self.result else { return None };
        worst(&r.report).or_else(|| match purpose {
            Purpose::SaveAs(path) => path.file_name().and_then(|n| named_danger(&n.to_string_lossy(), &self.info.declared_type)),
            Purpose::Folder(_) | Purpose::Drag => None,
        })
    }
}

impl Batch {
    /// Whether the worker's answer for attachment `index` of `key` is one it waits for.
    pub(super) fn wants(&self, key: &MessageKey, index: usize) -> bool {
        self.key == *key && self.items.iter().any(|i| i.index == index && i.result.is_none())
    }

    fn ready(&self) -> bool {
        self.items.iter().all(|i| i.result.is_some())
    }

    pub(super) fn account(&self) -> mailalm_model::AccountId {
        self.key.account
    }

    /// Whether this batch asks the user to confirm now.
    pub(super) fn asks(&self) -> bool {
        self.confirm
    }
}

/// A copy of the worker's answer, for when the review and a batch both wait for it.
pub(super) fn copy_result(r: &Result<Box<Reviewed>, String>) -> Result<Box<Reviewed>, String> {
    match r {
        Ok(r) => Ok(Box::new(Reviewed { data: r.data.clone(), report: r.report.clone() })),
        Err(e) => Err(e.clone()),
    }
}

/// The confirmation's answer.
enum Answer {
    Cancel,
    SafeOnly,
    All,
}

impl MailApp {
    /// What the strip asked, once the reading pane is drawn.
    pub(super) fn strip_action(&mut self, action: StripAction) {
        let Some(r) = &self.reading else { return };
        let Some(parsed) = &r.parsed else { return };
        let key = r.key.clone();
        let sender = parsed.from.display().to_owned();
        let pick = |list: &[usize]| -> Vec<(usize, AttachmentInfo)> { list.iter().filter_map(|i| parsed.attachments.get(*i).map(|a| (*i, a.clone()))).collect() };
        match action {
            // The reading pane opens the review itself (it has the sender's checks).
            StripAction::Review(_) => {}
            StripAction::SaveAs(index) => {
                let chosen = pick(&[index]);
                let Some((_, info)) = chosen.first() else { return };
                let Some(path) = rfd::FileDialog::new().set_title(tr("Save attachment")).set_file_name(folder_name(&info.name)).save_file() else { return };
                self.start_batch(key, chosen, sender, Purpose::SaveAs(path));
            }
            StripAction::SaveToFolder(list) => {
                let chosen = pick(&list);
                if chosen.is_empty() {
                    return;
                }
                let title = if chosen.len() == 1 { tr("Save the attachment in a folder") } else { tr("Save the attachments in a folder") };
                let Some(dir) = rfd::FileDialog::new().set_title(title).pick_folder() else { return };
                self.start_batch(key, chosen, sender, Purpose::Folder(dir));
            }
            StripAction::Drag(list) => {
                let chosen = pick(&list);
                // A name that says it can harm the PC: the strip says so already; not decoded.
                if chosen.is_empty() || chosen.iter().any(|(_, a)| name_danger(a).is_some()) {
                    return;
                }
                self.start_batch(key, chosen, sender, Purpose::Drag);
            }
        }
    }

    /// Asks the account's worker for the attachments chosen, for `purpose`.
    fn start_batch(&mut self, key: MessageKey, chosen: Vec<(usize, AttachmentInfo)>, sender: String, purpose: Purpose) {
        for (index, _) in &chosen {
            if !self.send(key.account, Command::Attachment { folder: key.folder.clone(), uid: key.uid, index: *index }) {
                self.warn(tr("The account is not running: the attachment cannot be read."));
                return;
            }
        }
        let items = chosen.into_iter().map(|(index, info)| Item { index, info, result: None }).collect();
        self.batch = Some(Batch { key, purpose, sender, items, confirm: false, raised: false });
    }

    /// The worker's answer for one attachment of the batch.
    pub(super) fn batch_loaded(&mut self, index: usize, result: Result<Box<Reviewed>, String>) {
        let Some(b) = &mut self.batch else { return };
        if let Some(item) = b.items.iter_mut().find(|i| i.index == index && i.result.is_none()) {
            item.result = Some(result);
        }
        // A drag goes on in the reading pane, while the button is held (`drag_tick`).
        if !b.ready() || matches!(b.purpose, Purpose::Drag) {
            return;
        }
        if b.items.iter().any(|i| i.danger(&b.purpose).is_some()) {
            b.confirm = true;
        } else {
            self.finish_batch(false);
        }
    }

    /// Writes the batch's files (without those that can harm the PC when `only_safe`), and says
    /// what was done.
    fn finish_batch(&mut self, only_safe: bool) {
        let Some(b) = self.batch.take() else { return };
        let mut saved: Vec<PathBuf> = Vec::new();
        let mut unmarked = false;
        let mut left_out = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for item in b.items {
            let dangerous = item.danger(&b.purpose).is_some();
            let reviewed = match item.result {
                Some(Ok(r)) => r,
                Some(Err(e)) => {
                    problems.push(trf!("{name}: {error}", name = item.info.name, error = e));
                    continue;
                }
                None => continue,
            };
            if only_safe && dangerous {
                left_out += 1;
                continue;
            }
            let written = match &b.purpose {
                Purpose::SaveAs(path) => save_marked(path, &reviewed.data.bytes).map(|m| (path.clone(), m)),
                Purpose::Folder(dir) => save_marked_into(dir, &item.info.name, &reviewed.data.bytes),
                Purpose::Drag => continue,
            };
            match written {
                Ok((path, mark)) => {
                    unmarked |= mark == Mark::NotWritten;
                    saved.push(path);
                }
                Err(e) => problems.push(trf!("{name}: {error}", name = item.info.name, error = e)),
            }
        }
        let mut parts: Vec<String> = Vec::new();
        match (saved.as_slice(), &b.purpose) {
            ([], _) => {}
            ([path], _) if unmarked => {
                parts.push(trf!("Saved as {path}, but that drive cannot keep the \"from the internet\" mark: be careful when you open it.", path = path.display()));
            }
            ([path], _) => parts.push(trf!("Saved as {path}, marked as coming from the internet.", path = path.display())),
            (many, Purpose::Folder(dir)) if unmarked => {
                let (count, folder) = (many.len(), dir.display());
                parts.push(trf!("{count} attachments saved in {folder}, but that drive cannot keep the \"from the internet\" mark: be careful when you open them.", count = count, folder = folder));
            }
            (many, Purpose::Folder(dir)) => parts.push(trf!("{count} attachments saved in {folder}, marked as coming from the internet.", count = many.len(), folder = dir.display())),
            (_, _) => {}
        }
        match left_out {
            0 => {}
            1 => parts.push(tr("1 file that can harm your PC was left out.").to_owned()),
            n => parts.push(trf!("{count} files that can harm your PC were left out.", count = n)),
        }
        if !problems.is_empty() {
            parts.push(trf!("Not saved: {list}", list = problems.join(" · ")));
        }
        let text = parts.join(" ");
        if unmarked || !problems.is_empty() {
            self.warn(text);
        } else if !text.is_empty() {
            self.say(text);
        }
    }

    /// Puts a line in the strip of `key`.
    fn strip_notice(&mut self, key: &MessageKey, text: String) {
        self.strips.entry(key.clone()).or_default().notice = Some(text);
    }

    /// The drag under way in the pane of the message read: once its files are decoded and
    /// checked, they are written in a folder of MailALM's own and handed to Windows' drag, as long
    /// as the button is held. Called after the reading pane is drawn, in its window.
    pub(super) fn drag_tick(&mut self, ctx: &egui::Context) {
        let Some(b) = &self.batch else { return };
        if !matches!(b.purpose, Purpose::Drag) || self.reading.as_ref().is_none_or(|r| r.key != b.key) {
            return;
        }
        let key = b.key.clone();
        let held = ctx.input(|i| i.pointer.primary_down());
        if !b.ready() {
            if held {
                ctx.set_cursor_icon(CursorIcon::Progress);
                ctx.request_repaint();
            } else {
                self.batch = None;
                self.strip_notice(&key, tr("The attachments were still being read: drag them again.").to_owned());
            }
            return;
        }
        let Some(b) = self.batch.take() else { return };
        let mut problems: Vec<String> = Vec::new();
        let mut blocked: Vec<String> = Vec::new();
        let mut files: Vec<(String, Box<Reviewed>)> = Vec::new();
        for item in b.items {
            match item.result {
                Some(Ok(r)) if worst(&r.report).is_some() => blocked.push(item.info.name),
                Some(Ok(r)) => files.push((item.info.name, r)),
                Some(Err(e)) => problems.push(trf!("{name}: {error}", name = item.info.name, error = e)),
                None => {}
            }
        }
        if !problems.is_empty() {
            self.strip_notice(&key, trf!("Not read: {list}", list = problems.join(" · ")));
            return;
        }
        if !blocked.is_empty() {
            self.strip_notice(&key, trf!("Cannot be dragged: {names}. A file that can harm your PC is saved with Save to folder…, which asks you to confirm.", names = blocked.join(", ")));
            return;
        }
        // Let go already (a quick flick): nothing to drag.
        if !held || files.is_empty() {
            return;
        }
        let dir = match self.temp.subfolder() {
            Ok(d) => d,
            Err(e) => {
                self.strip_notice(&key, trf!("The drag did not start: {error}", error = e));
                return;
            }
        };
        let mut paths: Vec<PathBuf> = Vec::new();
        for (name, r) in &files {
            match save_marked_into(&dir, name, &r.data.bytes) {
                Ok((path, _)) => paths.push(path),
                Err(e) => {
                    self.strip_notice(&key, trf!("The drag did not start: {error}", error = e));
                    return;
                }
            }
        }
        match drag::drag_files(&dir, &paths) {
            Ok(Dragged::Dropped) if paths.len() == 1 => self.say(tr("The attachment was copied, marked as coming from the internet.")),
            Ok(Dragged::Dropped) => self.say(trf!("{count} attachments were copied, marked as coming from the internet.", count = paths.len())),
            Ok(Dragged::Cancelled) => {}
            Err(e) => self.strip_notice(&key, trf!("The drag did not start: {error}", error = e)),
        }
    }

    /// The confirmation before saving files that can harm the PC: what was found in each, and
    /// Cancel, Save only the safe ones, Save anyway. In the main window.
    pub(super) fn batch_dialog(&mut self, ctx: &egui::Context) {
        let Some(b) = &mut self.batch else { return };
        if !b.confirm {
            return;
        }
        let raise = !std::mem::replace(&mut b.raised, true);
        let total = b.items.len();
        let dangerous = b.items.iter().filter(|i| i.danger(&b.purpose).is_some()).count();
        let safe = b.items.iter().filter(|i| matches!(i.result, Some(Ok(_))) && i.danger(&b.purpose).is_none()).count();
        let mut answer: Option<Answer> = None;
        let frame = Frame::new()
            .fill(t::panel())
            .stroke(Stroke::new(1.0, t::line()))
            .corner_radius(14)
            .inner_margin(Margin::ZERO)
            .shadow(Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(120) });
        let modal = egui::Modal::new(Id::unique("mailalm-attachments-save")).frame(frame).backdrop_color(Color32::from_black_alpha(158)).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            // The heading.
            Frame::new().inner_margin(Margin::symmetric(22, 16)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Alert, t::danger());
                    let title = match (&b.purpose, total) {
                        (Purpose::Folder(_), 1) => tr("Save this attachment to a folder?").to_owned(),
                        (Purpose::Folder(_), n) => trf!("Save {count} attachments to a folder?", count = n),
                        _ => tr("Save this attachment?").to_owned(),
                    };
                    ui.label(RichText::new(title).font(fonts::bold(17.0)).color(t::text()));
                });
            });
            rule(ui);
            // Why it asks.
            let why = match (total, dangerous) {
                (1, _) => trf!("This file can harm your PC if you open it. Save it only if you expected it from {sender}.", sender = b.sender),
                (_, 1) => trf!("1 of these files can harm your PC if you open it. Save it only if you expected it from {sender}.", sender = b.sender),
                (_, n) => trf!("{count} of these files can harm your PC if you open them. Save them only if you expected them from {sender}.", count = n, sender = b.sender),
            };
            Frame::new().fill(t::danger_bg()).inner_margin(Margin::symmetric(22, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Alert, t::danger());
                    ui.add(egui::Label::new(RichText::new(why).size(13.0).color(t::danger())).wrap());
                });
            });
            // Where.
            Frame::new().inner_margin(Margin { left: 22, right: 22, top: 14, bottom: 8 }).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (icon, place) = match &b.purpose {
                        Purpose::Folder(dir) => (Icon::Folder, trf!("Into {folder}", folder = dir.display())),
                        Purpose::SaveAs(path) => (Icon::Download, trf!("As {path}", path = path.display())),
                        Purpose::Drag => (Icon::Folder, String::new()),
                    };
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                    icons::paint(ui.painter(), r, icon, t::muted());
                    ui.add(egui::Label::new(RichText::new(place).size(13.0).color(t::text())).wrap());
                });
            });
            // Each file, with what was found.
            Frame::new()
                .outer_margin(Margin { left: 22, right: 22, top: 0, bottom: 0 })
                .fill(t::panel2())
                .stroke(Stroke::new(1.0, t::line()))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(14, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().id_salt("mailalm-attachments-save-list").max_height((ctx.content_rect().height() - 360.0).max(160.0)).show(ui, |ui| {
                        for (n, item) in b.items.iter().enumerate() {
                            if n > 0 {
                                rule(ui);
                            }
                            file_row(ui, item, &b.purpose);
                        }
                    });
                });
            Frame::new().inner_margin(Margin { left: 22, right: 22, top: 14, bottom: 0 }).show(ui, |ui| {
                let mut note = tr("Every file is written with the \"from the internet\" mark: Office opens it in Protected View and Windows asks before running it.").to_owned();
                if matches!(b.purpose, Purpose::Folder(_)) {
                    note.push(' ');
                    note.push_str(tr("A file already in the folder is never replaced: \"(2)\" is added to the new name."));
                }
                ui.add(egui::Label::new(RichText::new(note).size(12.0).color(t::faint())).wrap());
            });
            // The answers.
            ui.add_space(18.0);
            rule(ui);
            Frame::new().fill(t::panel2()).corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 14, se: 14 }).inner_margin(Margin::symmetric(22, 16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let all = if total == 1 { tr("Save it anyway").to_owned() } else { trf!("Save all {count} anyway", count = total) };
                    let danger = Button::new(RichText::new(all).font(fonts::semibold(13.0)).color(Color32::from_rgb(0x1a, 0x05, 0x05))).fill(t::danger()).corner_radius(8);
                    if look::add(ui, true, vec2(14.0, 8.0), danger).clicked() {
                        answer = Some(Answer::All);
                    }
                    if safe > 0 && dangerous > 0 {
                        let label = if safe == 1 { tr("Save only the safe one").to_owned() } else { trf!("Save only the {count} safe ones", count = safe) };
                        let only = Button::new(RichText::new(label).font(fonts::semibold(13.0)).color(t::accent_text())).fill(t::folder_sel()).stroke(Stroke::new(1.0, t::accent())).corner_radius(8);
                        if look::add(ui, true, vec2(14.0, 8.0), only).clicked() {
                            answer = Some(Answer::SafeOnly);
                        }
                    }
                    if look::outline(ui, true, None, tr("Cancel")).clicked() {
                        answer = Some(Answer::Cancel);
                    }
                });
            });
        });
        if answer.is_none() && modal.should_close() {
            answer = Some(Answer::Cancel);
        }
        if raise {
            self.show_main_window(ctx);
        }
        match answer {
            Some(Answer::Cancel) => {
                self.batch = None;
                self.say(tr("Nothing was saved."));
            }
            Some(Answer::SafeOnly) => self.finish_batch(true),
            Some(Answer::All) => self.finish_batch(false),
            None => {}
        }
    }
}

/// A line across the dialog.
fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t::line());
}

/// A file of the confirmation: its icon, its name and size, and what was found.
fn file_row(ui: &mut Ui, item: &Item, purpose: &Purpose) {
    let (mark, color, verdict) = match &item.result {
        Some(Ok(r)) => match item.danger(purpose) {
            Some(why) => (Icon::CrossCircle, t::danger(), why),
            None => (Icon::CheckCircle, t::ok(), trf!("{kind} · nothing dangerous found", kind = r.report.real.label())),
        },
        Some(Err(e)) => (Icon::CrossCircle, t::danger(), trf!("Not read: {list}", list = e)),
        None => (Icon::Alert, t::warn(), tr("Reading…").to_owned()),
    };
    Frame::new().inner_margin(Margin::symmetric(0, 8)).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let (tile, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
            ui.painter().rect_filled(tile, 6.0, t::raised());
            crate::file_kind::paint(ui.painter(), tile.center(), 20.0, &item.info.name, &item.info.declared_type);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(&item.info.name).font(fonts::semibold(13.0)).color(t::text()));
                    ui.label(RichText::new(format!("· {}", size_text(item.info.size))).size(13.0).color(t::faint()));
                });
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                    icons::paint_with(ui.painter(), r, mark, color, 2.2);
                    ui.add(egui::Label::new(RichText::new(verdict).size(12.0).color(color)).wrap());
                });
            });
        });
    });
}
