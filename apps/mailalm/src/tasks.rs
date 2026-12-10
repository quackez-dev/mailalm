//! The tasks page (PLAN.md, section 7, A1): each account's lists (Microsoft To Do, Google Tasks,
//! or the list kept on this computer for an IMAP account) and their tasks, and the tasks of every
//! account due this week: a new one added on a line, done or not with a click, and a task's title,
//! notes, due day and reminder edited beside the list (Google Tasks has no reminder in its API:
//! MailALM doesn't offer one there).

use egui::{Align, Frame, Key, Layout, Margin, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, vec2};
use mailalm_engine::PimCommand;
use mailalm_model::pim::{MAX_LINE, MAX_TEXT, Task, clean_line, clean_text, parse_date};
use mailalm_model::{AccountId, Provider};

use crate::agenda::{Ctx, Pim, look};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme as t;
use crate::time;

/// What the page shows: one list, or every account's tasks due this week.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    List,
    DueThisWeek,
}

#[derive(Default)]
pub struct TasksView {
    /// The list shown: its account and id.
    selected: Option<(AccountId, String)>,
    scope: Scope,
    show_done: bool,
    new_title: String,
    editing: Option<TaskEditor>,
}

/// A task being edited, beside the list.
struct TaskEditor {
    account: AccountId,
    task: Task,
    title: String,
    notes: String,
    due: String,
    reminder_date: String,
    reminder_time: String,
    error: Option<String>,
    confirm_delete: bool,
}

impl TaskEditor {
    fn new(account: AccountId, task: Task) -> TaskEditor {
        let due = task.due.map(|d| time::date(d.div_euclid(86_400))).unwrap_or_default();
        let (reminder_date, reminder_time) = match task.reminder {
            Some(r) => (time::date(time::local_day(r)), time::clock(r)),
            None => (String::new(), String::new()),
        };
        TaskEditor { account, title: task.title.clone(), notes: task.notes.clone(), due, reminder_date, reminder_time, task, error: None, confirm_delete: false }
    }

    /// The task the fields describe.
    fn build(&self, reminders: bool) -> Result<Task, String> {
        let title = clean_line(&self.title, MAX_LINE);
        if title.is_empty() {
            return Err(tr("Give the task a title.").to_owned());
        }
        let due = if self.due.trim().is_empty() { None } else { Some(parse_date(&self.due).ok_or(tr("The due day is not a date: write it as 2026-11-25."))? * 86_400) };
        let reminder = if !reminders || self.reminder_date.trim().is_empty() {
            None
        } else {
            let day = parse_date(&self.reminder_date).ok_or(tr("The reminder's day is not a date: write it as 2026-11-25."))?;
            let at = if self.reminder_time.trim().is_empty() { 9 * 3600 } else { time::parse_clock(&self.reminder_time).ok_or(tr("The reminder's time is not a time: write it as 09:00."))? };
            Some(time::utc_of_local(day * 86_400 + at))
        };
        Ok(Task { title, notes: clean_text(&self.notes, MAX_TEXT), due, reminder, ..self.task.clone() })
    }
}

/// The Monday of the week of a local day.
fn monday(day: i64) -> i64 {
    day - time::weekday_index(day)
}

/// Whether a task is due in the week that starts on `monday` (its due day is a UTC midnight).
fn due_in_week(task: &Task, monday: i64) -> bool {
    task.due.is_some_and(|d| {
        let day = d.div_euclid(86_400);
        day >= monday && day < monday + 7
    })
}

/// Where an account's tasks are kept, as the list pane says it.
fn service(p: Option<Provider>) -> &'static str {
    match p {
        Some(Provider::Outlook) => "Microsoft To Do",
        Some(Provider::Gmail) => "Google Tasks",
        _ => tr("On this computer"),
    }
}

/// One task shown: its account, its list's name, the task.
struct Row {
    account: AccountId,
    list: String,
    task: Task,
}

impl Pim {
    /// The list shown: the one chosen, else the focused account's default one, else the first.
    fn current_list(&self, cx: &Ctx<'_>) -> Option<(AccountId, String)> {
        if let Some((a, l)) = &self.tasks.selected
            && self.data.get(a).is_some_and(|d| d.lists.iter().any(|x| &x.id == l))
        {
            return Some((*a, l.clone()));
        }
        let focused = cx.ws.focused_account().map(|a| a.id);
        let ordered = cx.ws.accounts().iter().map(|a| a.id).filter(|id| Some(*id) == focused).chain(cx.ws.accounts().iter().map(|a| a.id));
        for id in ordered {
            if let Some(d) = self.data.get(&id) {
                let list = d.lists.iter().find(|l| l.default).or_else(|| d.lists.first());
                if let Some(l) = list {
                    return Some((id, l.id.clone()));
                }
            }
        }
        None
    }

    /// The tasks' commands, in the command bar.
    pub fn tasks_commands(&mut self, ui: &mut Ui, cx: &Ctx<'_>) {
        ui.spacing_mut().item_spacing.x = 4.0;
        if look::primary(ui, true, Some(Icon::Plus), tr("New task")).clicked() {
            self.new_task(cx, None);
        }
        self.sync_button(ui);
        look::separator(ui);
        look::check(ui, &mut self.tasks.show_done, tr("Show completed tasks"));
    }

    /// Opens a new task beside the list, in `account`'s default list (else the list shown).
    pub fn new_task(&mut self, cx: &Ctx<'_>, account: Option<AccountId>) {
        if let Some(a) = account
            && let Some(l) = self.data.get(&a).and_then(|d| d.lists.iter().find(|l| l.default).or_else(|| d.lists.first()))
        {
            self.tasks.selected = Some((a, l.id.clone()));
        }
        match self.current_list(cx) {
            Some((a, l)) => {
                self.tasks.selected = Some((a, l.clone()));
                self.tasks.editing = Some(TaskEditor::new(a, Task { list: l, ..Task::default() }));
            }
            None => self.warn(tr("No task list yet: wait for the accounts' tasks to be read.")),
        }
    }

    /// The tasks due this week, then the lists of every account, in the folder pane.
    pub fn tasks_sidebar(&mut self, ui: &mut Ui, cx: &Ctx<'_>) {
        let current = self.current_list(cx);
        let week = monday(time::local_day(time::now()));
        ui.add_space(4.0);
        let due_week: usize = self.data.values().map(|d| d.tasks.iter().filter(|x| !x.completed && due_in_week(x, week)).count()).sum();
        let in_week = self.tasks.scope == Scope::DueThisWeek;
        if nav_row(ui, Icon::Calendar, tr("Due this week"), due_week, in_week, 10.0).clicked() {
            self.tasks.scope = Scope::DueThisWeek;
            self.tasks.editing = None;
        }
        for a in cx.ws.accounts() {
            ui.add_space(12.0);
            // The account: a bar of its colour on the left, its name (600), where its tasks are kept.
            let top = ui.cursor().top();
            ui.horizontal(|ui| {
                ui.add_space(13.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(&a.name).font(fonts::semibold(13.0)).color(t::text()));
                    ui.label(RichText::new(service(Some(a.provider))).size(11.0).color(t::faint()));
                });
            });
            ui.add_space(2.0);
            let Some(d) = self.data.get(&a.id) else {
                ui.label(RichText::new(tr("   Waiting for the tasks…")).size(12.0).color(t::faint()));
                continue;
            };
            let mut picked: Option<String> = None;
            for l in &d.lists {
                let open = d.tasks.iter().filter(|x| x.list == l.id && !x.completed).count();
                let on = !in_week && current.as_ref().is_some_and(|(ca, cl)| *ca == a.id && *cl == l.id);
                if nav_row(ui, Icon::List, &l.name, open, on, 22.0).clicked() {
                    picked = Some(l.id.clone());
                }
            }
            let bottom = ui.cursor().top();
            let bar = egui::Rect::from_min_max(egui::pos2(ui.min_rect().left(), top), egui::pos2(ui.min_rect().left() + 3.0, bottom - 2.0));
            ui.painter().rect_filled(bar, 2.0, t::account(a.color));
            if let Some(l) = picked {
                self.tasks.selected = Some((a.id, l));
                self.tasks.scope = Scope::List;
                self.tasks.editing = None;
            }
        }
    }

    /// The tasks of the list shown (or due this week), and the task edited.
    pub fn tasks_page(&mut self, ui: &mut Ui, cx: &Ctx<'_>) {
        let current = self.current_list(cx);
        let mut sends: Vec<(AccountId, PimCommand)> = Vec::new();
        let mut edit: Option<(AccountId, Task)> = None;
        let today = time::local_day(time::now());
        let week = monday(today);
        let scope = self.tasks.scope;
        egui::CentralPanel::default().frame(Frame::new().fill(t::panel2()).inner_margin(Margin::ZERO)).show(ui, |ui| {
            if let Some(ed) = &mut self.tasks.editing {
                let reminders = cx.provider(ed.account) != Some(Provider::Gmail);
                let list = self.data.get(&ed.account).and_then(|d| d.lists.iter().find(|l| l.id == ed.task.list)).map_or_else(String::new, |l| l.name.clone());
                let place = format!("{} · {} · {}", cx.name(ed.account), list, service(cx.provider(ed.account)));
                let color = cx.color(ed.account);
                let mut close = false;
                egui::Panel::right("mailalm-task-editor")
                    .resizable(true)
                    .default_size(380.0)
                    .frame(Frame::new().fill(t::panel()).stroke(Stroke::new(1.0, t::line())).inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 18 }))
                    .show(ui, |ui| task_editor(ui, ed, reminders, &place, color, &mut sends, &mut close));
                if close {
                    self.tasks.editing = None;
                }
            }
            // What is shown: one list, or every account's tasks due this week.
            let (heading, sub, add_to, rows): (String, String, Option<(AccountId, String, String)>, Vec<Row>) = match scope {
                Scope::DueThisWeek => {
                    let mut rows = Vec::new();
                    for a in cx.ws.accounts() {
                        let Some(d) = self.data.get(&a.id) else { continue };
                        for x in d.tasks.iter().filter(|x| due_in_week(x, week) && (self.tasks.show_done || !x.completed)) {
                            let list = d.lists.iter().find(|l| l.id == x.list).map_or_else(String::new, |l| l.name.clone());
                            rows.push(Row { account: a.id, list, task: x.clone() });
                        }
                    }
                    let (_, m1, d1) = mailalm_model::query::civil_from_days(week);
                    let (_, m2, d2) = mailalm_model::query::civil_from_days(week + 6);
                    let span = if m1 == m2 { format!("{} {d1} – {d2}", time::month_short(m1)) } else { format!("{} {d1} – {} {d2}", time::month_short(m1), time::month_short(m2)) };
                    let add_to = current.as_ref().map(|(a, l)| {
                        let name = self.data.get(a).and_then(|d| d.lists.iter().find(|x| &x.id == l)).map_or_else(String::new, |x| x.name.clone());
                        (*a, l.clone(), format!("{} · {name}", cx.name(*a)))
                    });
                    (tr("Due this week").to_owned(), trf!("All accounts · {span}", span = span), add_to, rows)
                }
                Scope::List => {
                    let Some((account, list_id)) = current.clone() else {
                        Frame::new().inner_margin(Margin::symmetric(18, 16)).show(ui, |ui| {
                            ui.label(RichText::new(tr("No task list yet. Outlook accounts show Microsoft To Do, Gmail accounts Google Tasks, and IMAP accounts a list kept on this computer.")).color(t::faint()));
                        });
                        return;
                    };
                    let Some(d) = self.data.get(&account) else { return };
                    let list_name = d.lists.iter().find(|l| l.id == list_id).map_or_else(String::new, |l| l.name.clone());
                    let rows = d.tasks.iter().filter(|x| x.list == list_id && (self.tasks.show_done || !x.completed)).map(|x| Row { account, list: list_name.clone(), task: x.clone() }).collect();
                    let sub = format!("{} · {}", cx.name(account), service(cx.provider(account)));
                    (list_name.clone(), sub, Some((account, list_id.clone(), format!("{} · {list_name}", cx.name(account)))), rows)
                }
            };
            let mut rows = rows;
            rows.sort_by_key(|r| (r.task.completed, r.task.due.unwrap_or(i64::MAX), r.task.title.to_lowercase()));

            Frame::new().inner_margin(Margin { left: 18, right: 18, top: 16, bottom: 10 }).show(ui, |ui| {
                ui.label(RichText::new(heading).font(fonts::bold(20.0)).color(t::text()));
                ui.label(RichText::new(sub).size(13.0).color(t::faint()));
            });
            // The line that adds a task: a plus, the field, Enter.
            if let Some((account, list_id, place)) = add_to {
                Frame::new().outer_margin(Margin { left: 18, right: 18, top: 0, bottom: 10 }).inner_margin(Margin::symmetric(10, 6)).fill(t::panel()).stroke(Stroke::new(1.0, t::line())).corner_radius(8).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        icons::paint(ui.painter(), r, Icon::Plus, t::accent_text());
                        let typed = !self.tasks.new_title.trim().is_empty();
                        let width = ui.available_width() - if typed { 70.0 } else { 0.0 };
                        let field = ui.add(TextEdit::singleline(&mut self.tasks.new_title).frame(Frame::NONE).desired_width(width).hint_text(trf!("Add a task to {place}", place = place)));
                        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        let add = typed && look::flat(ui, true, None, tr("Add")).clicked();
                        if (add || enter) && !self.tasks.new_title.trim().is_empty() {
                            // Added from "due this week": due today, so that it shows there.
                            let due = (scope == Scope::DueThisWeek).then_some(today * 86_400);
                            let task = Task { list: list_id.clone(), title: clean_line(&self.tasks.new_title, MAX_LINE), due, ..Task::default() };
                            sends.push((account, PimCommand::SaveTask(Box::new(task))));
                            self.tasks.new_title.clear();
                            field.request_focus();
                        }
                    });
                });
            }
            if rows.is_empty() {
                Frame::new().inner_margin(Margin::symmetric(18, 8)).show(ui, |ui| {
                    ui.label(RichText::new(tr("Nothing to do here.")).color(t::faint()));
                });
            }
            let editing = self.tasks.editing.as_ref().map(|e| (e.account, e.task.clone()));
            ScrollArea::vertical().id_salt("mailalm-tasks").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for row in &rows {
                    let selected = editing.as_ref().is_some_and(|(a, x)| *a == row.account && *x == row.task);
                    match task_row(ui, cx, row, selected, today) {
                        RowAction::None => {}
                        RowAction::Toggle => {
                            let done = !row.task.completed;
                            let changed = Task { completed: done, completed_at: if done { Some(time::now()) } else { None }, ..row.task.clone() };
                            sends.push((row.account, PimCommand::SaveTask(Box::new(changed))));
                        }
                        RowAction::Edit => edit = Some((row.account, row.task.clone())),
                    }
                }
            });
        });
        if let Some((a, task)) = edit {
            self.tasks.editing = Some(TaskEditor::new(a, task));
        }
        for (a, c) in sends {
            if !cx.send(a, c) {
                self.warn(tr("The account is not running: the task was not changed."));
            }
        }
    }
}

/// A line of the list pane: an icon, a name, a count; the selected folder's grey when chosen (as
/// the mail's folder pane).
fn nav_row(ui: &mut Ui, icon: Icon, name: &str, count: usize, on: bool, indent: f32) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let p = ui.painter();
    if on {
        p.rect_filled(rect, 6.0, t::folder_sel());
    } else if response.hovered() {
        p.rect_filled(rect, 6.0, t::raised());
    }
    let y = rect.center().y;
    icons::paint_with(p, egui::Rect::from_center_size(egui::pos2(rect.left() + indent + 8.0, y), Vec2::splat(15.0)), icon, t::text(), 1.8);
    let font = if on { fonts::semibold(13.0) } else { fonts::regular(13.0) };
    let mut right = rect.right() - 10.0;
    if count > 0 {
        let n = p.text(egui::pos2(right, y), egui::Align2::RIGHT_CENTER, count.to_string(), fonts::regular(13.0), if on { t::accent_text() } else { t::faint() });
        right = n.left() - 8.0;
    }
    let x = rect.left() + indent + 24.0;
    look::text_cut(p, egui::pos2(x, y), egui::Align2::LEFT_CENTER, name, font, t::text(), right - x);
    response
}

enum RowAction {
    None,
    Toggle,
    Edit,
}

/// A task in the list: its round check, its title (struck out when done), then where it is, when
/// it is due (in red once late) and its reminder.
fn task_row(ui: &mut Ui, cx: &Ctx<'_>, row: &Row, selected: bool, today: i64) -> RowAction {
    let task = &row.task;
    let mut action = RowAction::None;
    let width = ui.available_width();
    // The task open beside the list on the selected folder's grey: its accent, greys and red
    // chip read on it (they would not on the selection's blue).
    let inner = Frame::new().fill(if selected { t::folder_sel() } else { egui::Color32::TRANSPARENT }).inner_margin(Margin::symmetric(18, 10)).show(ui, |ui| {
        ui.set_width(width - 36.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let check = look::round_check(ui, task.completed).on_hover_text(if task.completed { tr("Mark as not done") } else { tr("Mark as done") });
            if check.clicked() {
                action = RowAction::Toggle;
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let title = if task.completed { RichText::new(&task.title).strikethrough().color(t::faint()) } else { RichText::new(&task.title).color(t::text()) };
                // The title opens the task beside the list.
                if ui.add(egui::Label::new(title.size(13.0)).wrap().selectable(false).sense(Sense::click())).on_hover_text(tr("Edit")).clicked() {
                    action = RowAction::Edit;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        look::dot(ui, cx.color(row.account), 7.0);
                        ui.label(RichText::new(format!("{} · {}", cx.name(row.account), row.list)).size(12.0).color(t::faint()));
                    });
                    if let Some(due) = task.due {
                        let day = due.div_euclid(86_400);
                        let late = !task.completed && day < today;
                        let text = trf!("Due {weekday} {date}", weekday = time::day_short(day), date = time::date(day));
                        if late {
                            look::pill(ui, Some(Icon::Alert), &text, t::danger(), t::danger_bg());
                        } else {
                            ui.label(RichText::new(text).size(12.0).color(if day == today { t::accent_text() } else { t::faint() }));
                        }
                    }
                    if let Some(r) = task.reminder {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let (b, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            icons::paint(ui.painter(), b, Icon::Bell, t::faint());
                            ui.label(RichText::new(format!("{} {}", time::day_short(time::local_day(r)), time::clock(r))).size(12.0).color(t::faint()));
                        });
                    }
                });
            });
        });
    });
    // A line under each task.
    let rect = inner.response.rect;
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t::line()));
    action
}

/// The task edited: where it is, its title, due day, reminder, notes; Save, Delete, Close.
fn task_editor(ui: &mut Ui, ed: &mut TaskEditor, reminders: bool, place: &str, color: egui::Color32, sends: &mut Vec<(AccountId, PimCommand)>, close: &mut bool) {
    let new = ed.task.remote.id.is_empty();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        look::dot(ui, color, 8.0);
        ui.label(RichText::new(place).size(12.0).color(t::muted()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if look::icon_button(ui, Icon::Close, 26.0, 15.0, tr("Close")).clicked() {
                *close = true;
            }
        });
    });
    ui.add_space(10.0);
    if new {
        ui.label(RichText::new(tr("New task")).font(fonts::semibold(18.0)).color(t::text()));
        ui.add_space(8.0);
    }
    look::field_label(ui, tr("Title"));
    ui.add(look::field(&mut ed.title).desired_width(f32::INFINITY).font(fonts::semibold(15.0)));
    ui.add_space(10.0);
    egui::Grid::new("mailalm-task-fields").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label(RichText::new(tr("Due")).color(t::muted()));
        ui.add(look::field(&mut ed.due).desired_width(120.0).hint_text("2026-11-25"));
        ui.end_row();
        ui.label(RichText::new(tr("Reminder")).color(t::muted()));
        if reminders {
            ui.horizontal(|ui| {
                ui.add(look::field(&mut ed.reminder_date).desired_width(120.0).hint_text("2026-11-25"));
                ui.add(look::field(&mut ed.reminder_time).desired_width(64.0).hint_text("09:00"));
            });
        } else {
            ui.label(RichText::new(tr("Google Tasks has no reminders in its API.")).size(12.0).color(t::faint()));
        }
        ui.end_row();
    });
    ui.add_space(12.0);
    look::field_label(ui, tr("Notes"));
    ui.add(TextEdit::multiline(&mut ed.notes).background_color(t::panel2()).margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY).desired_rows(5));
    if let Some(e) = &ed.error {
        ui.add_space(6.0);
        ui.label(RichText::new(e.as_str()).color(t::danger()));
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if look::primary(ui, true, Some(Icon::Check), tr("Save")).clicked() {
            match ed.build(reminders) {
                Ok(task) => {
                    sends.push((ed.account, PimCommand::SaveTask(Box::new(task))));
                    *close = true;
                }
                Err(e) => ed.error = Some(e),
            }
        }
        if !new && look::outline(ui, true, Some(Icon::Trash), tr("Delete…")).clicked() {
            ed.confirm_delete = true;
        }
        if look::flat(ui, true, None, tr("Close")).clicked() {
            *close = true;
        }
    });
    if ed.confirm_delete {
        ui.add_space(8.0);
        Frame::new().fill(t::warn_bg()).corner_radius(8).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.label(RichText::new(tr("Delete this task?")).font(fonts::semibold(13.0)).color(t::warn()));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if look::primary(ui, true, Some(Icon::Trash), tr("Delete")).clicked() {
                    sends.push((ed.account, PimCommand::DeleteTask(Box::new(ed.task.clone()))));
                    *close = true;
                }
                if look::outline(ui, true, None, tr("Keep it")).clicked() {
                    ed.confirm_delete = false;
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailalm_model::query::days_from_civil;

    #[test]
    fn the_fields_make_the_task() {
        let mut ed = TaskEditor::new(AccountId(1), Task { list: "L".into(), ..Task::default() });
        assert!(ed.build(true).is_err(), "a title is needed");
        ed.title = "Pay the studio".into();
        ed.due = "2026-11-30".into();
        let t = ed.build(true).expect("a task");
        assert_eq!(t.due.map(|d| d % 86_400), Some(0), "a day, at midnight UTC");
        assert_eq!(t.list, "L");
        ed.reminder_date = "2026-11-29".into();
        ed.reminder_time = "25:00".into();
        assert!(ed.build(true).is_err());
        assert!(ed.build(false).expect("no reminder asked").reminder.is_none());
    }

    #[test]
    fn due_this_week_is_monday_to_sunday() {
        let mon = days_from_civil(2026, 11, 23);
        assert_eq!(monday(days_from_civil(2026, 11, 29)), mon, "Sunday is the week's last day");
        let due = |y, m, d| Task { due: Some(days_from_civil(y, m, d) * 86_400), ..Task::default() };
        assert!(due_in_week(&due(2026, 11, 23), mon));
        assert!(due_in_week(&due(2026, 11, 29), mon));
        assert!(!due_in_week(&due(2026, 11, 22), mon));
        assert!(!due_in_week(&due(2026, 11, 30), mon));
        assert!(!due_in_week(&Task::default(), mon), "no due day");
    }
}
