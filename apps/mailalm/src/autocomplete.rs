//! The people search of every recipient field (K1): the compose window's To, Cc and Bcc, and an
//! event's guests. While typing, it offers every account's contacts first, then the people seen
//! in mail, each row with their picture (or initials), name, address and where it comes from.
//! ↑ and ↓ choose, Enter or Tab add, Esc closes, a click adds; the × of an address only seen in
//! mail forgets it. The field stays plain text, read and checked when the message or the event
//! is saved.

use std::cell::RefCell;

use egui::{Align2, Event, EventFilter, Frame, Id, InputState, Key, LayerId, Margin, Order, Rect, RichText, Sense, Separator, Stroke, SurrenderFocusOn, TextEdit, TextureId, Ui, Vec2, pos2, vec2};
use mailalm_engine::agenda::Suggestion;
use mailalm_mime::format_person;
use mailalm_model::Person;
use mailalm_model::pim::ContactOrigin;

use crate::fonts;
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::theme as t;
use crate::ui::{avatar_color, paint_avatar};

/// The radius of a row's picture.
const AVATAR: f32 = 14.0;
/// The height of a row.
const ROW_HEIGHT: f32 = 44.0;
/// The narrowest list, under a narrow field.
const LIST_MIN_WIDTH: f32 = 320.0;
/// The side of a row's × button.
const FORGET_SIDE: f32 = 22.0;

/// What the people fields of a window offer, and what they noted while drawn: the pictures they
/// showed, the addresses forgotten with a row's ×. The caller acts on [`Noted`] once the fields
/// are drawn.
pub struct People<'a> {
    suggest: &'a dyn Fn(&str) -> Vec<Suggestion>,
    picture: &'a dyn Fn(&str) -> Option<TextureId>,
    noted: RefCell<Noted>,
}

/// What the people fields noted in a frame.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Noted {
    /// The addresses whose picture was shown (looked up when not ready yet).
    pub wanted: Vec<String>,
    /// The addresses only seen in mail that are not to be offered any more (lower case).
    pub forgotten: Vec<String>,
}

impl<'a> People<'a> {
    /// The fields' search: `suggest` gives the people for what is typed, `picture` a person's
    /// picture when it is ready.
    pub fn new(suggest: &'a dyn Fn(&str) -> Vec<Suggestion>, picture: &'a dyn Fn(&str) -> Option<TextureId>) -> People<'a> {
        People { suggest, picture, noted: RefCell::new(Noted::default()) }
    }

    /// What the fields noted, for the caller to act on.
    pub fn noted(self) -> Noted {
        self.noted.into_inner()
    }

    /// The people offered for `typed`, without the addresses forgotten meanwhile.
    fn offer(&self, typed: &str) -> Vec<Suggestion> {
        let mut list = (self.suggest)(typed);
        let noted = self.noted.borrow();
        list.retain(|s| s.contact || !noted.forgotten.iter().any(|f| f.eq_ignore_ascii_case(s.person.address.trim())));
        list
    }

    /// The picture of `address` when it is ready; it is looked up otherwise.
    fn picture_of(&self, address: &str) -> Option<TextureId> {
        let mut noted = self.noted.borrow_mut();
        if !noted.wanted.iter().any(|a| a == address) {
            noted.wanted.push(address.to_owned());
        }
        (self.picture)(address)
    }

    /// `address` is not to be offered any more.
    fn forget(&self, address: &str) {
        let a = address.trim().to_lowercase();
        let mut noted = self.noted.borrow_mut();
        if !a.is_empty() && !noted.forgotten.contains(&a) {
            noted.forgotten.push(a);
        }
    }
}

/// The faint word on a row that says where the address comes from: the user's contacts, the
/// organization's directory, or people written to (Gmail's Other contacts, addresses seen in
/// mail).
fn source_tag(s: &Suggestion) -> &'static str {
    match (s.contact, s.origin) {
        (true, ContactOrigin::Own) => tr("Contact"),
        (true, ContactOrigin::Directory) => tr("Directory"),
        (true, ContactOrigin::Other) | (false, _) => tr("Written to"),
    }
}

/// Where the part being typed starts (after the last comma or semicolon), and that part.
fn last_part(text: &str) -> (usize, &str) {
    let at = text.rfind([',', ';']).map_or(0, |i| i + 1);
    (at, text.get(at..).unwrap_or("").trim_start())
}

/// The field with the part being typed replaced by `p`, and a comma for the next one.
fn complete(text: &str, p: &Person) -> String {
    let (at, _) = last_part(text);
    let head = text.get(..at).unwrap_or("").trim_end();
    let sep = if head.is_empty() { "" } else { " " };
    format!("{head}{sep}{}, ", format_person(p))
}

/// The row chosen in a list of `len` after ↓ was pressed `down` times and ↑ `up` times: from the
/// last row ↓ goes to the first, and from the first ↑ goes to the last.
fn moved(selected: usize, len: usize, down: usize, up: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (selected.min(len - 1) + down % len + (len - up % len)) % len
}

/// A recipient field (`id` names it in its window) with the people `people` offers for what is
/// being typed, under it.
pub fn field(ui: &mut Ui, id: Id, text: &mut String, width: f32, hint: &str, people: &People<'_>) -> egui::Response {
    show(ui, id, text, width, hint, people, false)
}

/// [`field`] without its frame: the compose window's header rows (the mockup's bare fields, the
/// row's line under them).
pub fn bare_field(ui: &mut Ui, id: Id, text: &mut String, width: f32, hint: &str, people: &People<'_>) -> egui::Response {
    show(ui, id, text, width, hint, people, true)
}

/// The list's state between frames.
#[derive(Clone, Default)]
struct ListState {
    /// The row chosen with ↑ and ↓ (or the pointer).
    selected: usize,
    /// What was typed when `selected` was chosen: typing more starts again from the first row.
    typed: String,
    /// Whether the list was shown: its keys are then taken from the field.
    open: bool,
    /// What was typed when Esc closed the list: it stays closed until the typing changes.
    dismissed: Option<String>,
}

/// The keys the open list takes before the field sees them.
#[derive(Default)]
struct Keys {
    down: usize,
    up: usize,
    take: bool,
    close: bool,
}

/// What was done on a row.
enum RowAction {
    None,
    Hovered,
    Take,
    Forget,
}

/// Takes the presses of `key` without a modifier (Shift+Tab still goes back a field), and says
/// how many there were.
fn take_key(input: &mut InputState, key: Key) -> usize {
    let mut count = 0;
    input.events.retain(|e| {
        let hit = matches!(e, Event::Key { key: k, modifiers, pressed: true, .. } if *k == key && modifiers.is_none());
        count += usize::from(hit);
        !hit
    });
    count
}

/// The field, framed or `bare`, and its list.
fn show(ui: &mut Ui, id: Id, text: &mut String, width: f32, hint: &str, people: &People<'_>, bare: bool) -> egui::Response {
    let ctx = ui.ctx().clone();
    let state_id = id.with("mailalm-people-list");
    let list_id = id.with("mailalm-suggestions");
    let mut state: ListState = ctx.data(|d| d.get_temp(state_id)).unwrap_or_default();
    // The open list's keys, taken before the field moves its cursor or loses its focus.
    let mut keys = Keys::default();
    if state.open {
        ui.input_mut(|i| {
            keys.down = take_key(i, Key::ArrowDown);
            keys.up = take_key(i, Key::ArrowUp);
            keys.take = take_key(i, Key::Enter) + take_key(i, Key::Tab) > 0;
            keys.close = take_key(i, Key::Escape) > 0;
        });
    }
    let mut edit = TextEdit::singleline(text).id(id).desired_width(width).hint_text(hint.to_owned());
    if bare {
        edit = edit.frame(Frame::new().inner_margin(Margin::symmetric(0, 4)));
    }
    // Tab and Esc act on the open list, not on the window's focus.
    let filter = edit.get_event_filter();
    edit = edit.event_filter(EventFilter { tab: filter.tab || state.open, escape: filter.escape || state.open, ..filter });
    // A click on the list keeps the focus in the field.
    let on_list = state.open && ctx.pointer_interact_pos().and_then(|p| ctx.layer_id_at(p)) == Some(LayerId::new(Order::Foreground, list_id));
    let surrender = ctx.options(|o| o.input_options.surrender_focus_on);
    if on_list {
        ctx.options_mut(|o| o.input_options.surrender_focus_on = SurrenderFocusOn::Never);
    }
    let mut response = ui.add(edit);
    ctx.options_mut(|o| o.input_options.surrender_focus_on = surrender);

    // Enter before the list showed (typed fast) still takes the first person.
    let enter_away = !state.open && response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let typed = last_part(text).1.to_owned();
    if keys.close {
        state.dismissed = Some(typed.clone());
    }
    let searching = (response.has_focus() || enter_away) && !typed.is_empty() && !typed.contains('<') && state.dismissed.as_deref() != Some(typed.as_str());
    let list = if searching { people.offer(&typed) } else { Vec::new() };
    if state.typed != typed {
        state.selected = 0;
        state.typed = typed;
    }
    state.selected = moved(state.selected, list.len(), keys.down, keys.up);
    let mut taken = if list.is_empty() {
        None
    } else if enter_away {
        Some(0)
    } else {
        keys.take.then_some(state.selected)
    };
    let open = response.has_focus() && !list.is_empty() && taken.is_none();
    if open {
        let pointer_moved = ui.input(|i| i.pointer.is_moving());
        let list_width = response.rect.width().max(LIST_MIN_WIDTH);
        egui::Area::new(list_id).order(Order::Foreground).fixed_pos(response.rect.left_bottom() + vec2(0.0, 2.0)).show(&ctx, |ui| {
            Frame::new().fill(t::raised()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(Margin::same(4)).show(ui, |ui| {
                ui.set_width(list_width);
                ui.spacing_mut().item_spacing.y = 0.0;
                for (n, s) in list.iter().enumerate() {
                    match row(ui, people, s, n == state.selected) {
                        RowAction::Take => taken = Some(n),
                        RowAction::Forget => people.forget(&s.person.address),
                        RowAction::Hovered if pointer_moved => state.selected = n,
                        RowAction::Hovered | RowAction::None => {}
                    }
                }
                ui.add(Separator::default().spacing(8.0));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("↑ ↓ to choose · Enter or Tab to add · Esc to close")).size(11.0).color(t::faint()));
                });
                ui.add_space(4.0);
            });
        });
    }
    if let Some(s) = taken.and_then(|n| list.get(n)) {
        *text = complete(text, &s.person);
        response.mark_changed();
        response.request_focus();
        state.selected = 0;
        state.dismissed = None;
        // The cursor at the end, for the next address.
        if let Some(mut edit_state) = egui::text_edit::TextEditState::load(&ctx, id) {
            let end = egui::text::CCursor::new(text.chars().count());
            edit_state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            edit_state.store(&ctx, id);
        }
    }
    state.open = open;
    ctx.data_mut(|d| d.insert_temp(state_id, state));
    response
}

/// One person of the list: picture, name over address, where the address comes from, and the ×
/// that forgets an address only seen in mail. `selected`: the row Enter or Tab would add.
fn row(ui: &mut Ui, people: &People<'_>, s: &Suggestion, selected: bool) -> RowAction {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::CLICK);
    let painter = ui.painter().clone();
    // The row Enter would add on the selected folder's grey: its greys and the accent read on it.
    if selected {
        painter.rect_filled(rect, 6, t::folder_sel());
    }
    let address = s.person.address.as_str();
    let name = s.person.name.as_str();
    let centre = pos2(rect.left() + 8.0 + AVATAR, rect.center().y);
    let picture = people.picture_of(address);
    paint_avatar(&painter, centre, AVATAR, picture, avatar_color(address), if name.is_empty() { address } else { name }, fonts::semibold(11.0));

    let mut right = rect.right() - 8.0;
    let mut forget = false;
    if !s.contact {
        let x_rect = Rect::from_center_size(pos2(right - FORGET_SIDE / 2.0, rect.center().y), Vec2::splat(FORGET_SIDE));
        right -= FORGET_SIDE + 6.0;
        let x = ui.interact(x_rect, ui.scope_id().with(("mailalm-forget", address)), Sense::CLICK).on_hover_text(tr("Forget this address"));
        if x.hovered() {
            painter.rect_filled(x_rect, 4, t::line());
        }
        if selected || response.hovered() || x.hovered() {
            icons::paint(&painter, x_rect.shrink(6.0), Icon::Close, if x.hovered() { t::text() } else { t::muted() });
        }
        forget = x.clicked();
    }
    let tag = painter.layout_no_wrap(source_tag(s).to_owned(), fonts::regular(11.0), t::faint());
    let tag_at = pos2(right - tag.size().x, rect.center().y - tag.size().y / 2.0);
    let text_right = tag_at.x - 10.0;
    painter.galley(tag_at, tag, t::faint());

    let left = centre.x + AVATAR + 10.0;
    let clipped = painter.with_clip_rect(Rect::from_min_max(pos2(left, rect.top()), pos2(text_right.max(left), rect.bottom())));
    if name.is_empty() {
        clipped.text(pos2(left, rect.center().y), Align2::LEFT_CENTER, address, fonts::semibold(13.0), t::text());
    } else {
        clipped.text(pos2(left, rect.center().y - 1.0), Align2::LEFT_BOTTOM, name, fonts::semibold(13.0), t::text());
        clipped.text(pos2(left, rect.center().y + 1.0), Align2::LEFT_TOP, address, fonts::regular(12.0), t::muted());
    }

    if forget {
        RowAction::Forget
    } else if response.clicked() {
        RowAction::Take
    } else if response.hovered() {
        RowAction::Hovered
    } else {
        RowAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_part_typed_is_replaced() {
        let zoe = Person { name: "Zoe Park".into(), address: "zoe@studio.example".into() };
        assert_eq!(last_part("a@b.example, zo"), (12, "zo"));
        assert_eq!(complete("a@b.example, zo", &zoe), "a@b.example, Zoe Park <zoe@studio.example>, ");
        assert_eq!(complete("zo", &zoe), "Zoe Park <zoe@studio.example>, ");
        assert_eq!(last_part("x; y"), (2, "y"));
    }

    #[test]
    fn the_arrows_go_round_the_list() {
        assert_eq!(moved(0, 3, 1, 0), 1);
        assert_eq!(moved(2, 3, 1, 0), 0, "from the last, down goes to the first");
        assert_eq!(moved(0, 3, 0, 1), 2, "from the first, up goes to the last");
        assert_eq!(moved(1, 3, 2, 2), 1);
        assert_eq!(moved(7, 3, 0, 0), 2, "a shorter list keeps the choice on it");
        assert_eq!(moved(4, 0, 1, 0), 0);
    }

    #[test]
    fn a_forgotten_address_is_offered_no_more() {
        let person = |name: &str, address: &str, contact: bool| Suggestion { person: Person { name: name.into(), address: address.into() }, contact, origin: ContactOrigin::Own };
        let suggest = |_: &str| vec![person("Zoe Park", "zoe@studio.example", true), person("", "Zack@Example.com", false), person("Liz", "liz@zoetrope.example", false)];
        let picture = |_: &str| -> Option<TextureId> { None };
        let people = People::new(&suggest, &picture);
        assert_eq!(people.offer("z").len(), 3);
        people.forget(" zack@example.COM ");
        people.forget("zack@example.com");
        // A contact is never forgotten, even when asked.
        people.forget("zoe@studio.example");
        let names: Vec<String> = people.offer("z").into_iter().map(|s| s.person.address).collect();
        assert_eq!(names, ["zoe@studio.example", "liz@zoetrope.example"]);
        assert_eq!(source_tag(&person("", "a@b.example", true)), "Contact");
        assert_eq!(source_tag(&person("", "a@b.example", false)), "Written to");
        let from = |origin: ContactOrigin| Suggestion { origin, ..person("", "a@b.example", true) };
        assert_eq!(source_tag(&from(ContactOrigin::Directory)), "Directory");
        assert_eq!(source_tag(&from(ContactOrigin::Other)), "Written to");
        assert!(people.picture_of("liz@zoetrope.example").is_none());
        assert!(people.picture_of("liz@zoetrope.example").is_none());
        let noted = people.noted();
        assert_eq!(noted.wanted, ["liz@zoetrope.example"]);
        assert_eq!(noted.forgotten, ["zack@example.com", "zoe@studio.example"]);
    }
}
