//! Settings → Junk and rules → the rules card (C5, JunkRules mockup): the rules of every account
//! in one list (each account's server rules first, with where each runs, and a switch that turns
//! it on or off where its host allows it; one made elsewhere that MailALM can't show is read only
//! and can only be deleted), the editor (conditions, actions, where it runs), the preview of the
//! cached messages a rule would touch before it is saved, and the explicit confirmation a
//! forwarding needs. A rule never runs a program: the model has no such action. "Move ▾ → Create a
//! rule from this message" opens the editor with the sender filled in.

use egui::{Align, Color32, Frame, Id, Layout, Margin, Rect, Response, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, UiBuilder, pos2, vec2};
use mailalm_engine::{Command, RuleCommand};
use mailalm_model::rules::{Rule, Where};
use mailalm_model::{AccountId, FolderScope, Provider, Summary};

use super::MailApp;
use super::controls::{self, Look, card, card_title, muted, note};
use super::settings_page::Section;
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::rule_form::{ActKind, ActRow, CondKind, CondRow, RuleForm, default_place, host_of, place_text, toggled};
use crate::theme as t;
use crate::time;

/// The most preview lines shown (the count says how many there are).
const PREVIEW_SHOWN: usize = 50;

/// The editor open.
struct Editing {
    account: AccountId,
    form: RuleForm,
    error: Option<String>,
    /// The preview asked, and what came back.
    preview: Option<(u64, Option<Vec<(String, Summary)>>)>,
    /// The preview looks in every folder, not only the Inbox.
    preview_everywhere: bool,
}

/// The rules card's state.
#[derive(Default)]
pub(in crate::ui) struct RulesPage {
    editing: Option<Editing>,
    next_preview: u64,
    /// The rule picked in the list (its account and id).
    selected: Option<(AccountId, String)>,
    /// A rule to delete, waiting for the user's confirmation.
    delete: Option<(AccountId, Rule)>,
    /// The forwarding's confirmation is open.
    confirm_forward: bool,
    /// The accounts whose rules were asked for since MailALM started (Refresh asks again).
    listed: Vec<AccountId>,
}

impl RulesPage {
    /// A preview came back.
    pub(in crate::ui) fn preview_arrived(&mut self, account: AccountId, id: u64, hits: Vec<(String, Summary)>) {
        if let Some(e) = &mut self.editing
            && e.account == account
            && let Some((asked, found)) = &mut e.preview
            && *asked == id
        {
            *found = Some(hits);
        }
    }

    /// An account was removed.
    pub(in crate::ui) fn forget(&mut self, account: AccountId) {
        if self.editing.as_ref().is_some_and(|e| e.account == account) {
            self.editing = None;
        }
        if self.selected.as_ref().is_some_and(|(a, _)| *a == account) {
            self.selected = None;
        }
        if self.delete.as_ref().is_some_and(|(a, _)| *a == account) {
            self.delete = None;
        }
        self.listed.retain(|a| *a != account);
    }
}

/// What the rule does, in a line.
fn actions_text(r: &Rule) -> String {
    use mailalm_model::rules::Action;
    r.actions
        .iter()
        .map(|a| match a {
            Action::MoveTo(p) => trf!("move to {folder}", folder = p),
            Action::MarkRead => tr("mark as read").to_owned(),
            Action::Flag => tr("flag").to_owned(),
            Action::Category(c) => trf!("category {category}", category = c),
            Action::Delete => tr("move to the Trash").to_owned(),
            Action::Forward(to) => trf!("forward to {addresses}", addresses = to.join(", ")),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the rule looks for, in a line.
fn conditions_text(r: &Rule) -> String {
    use mailalm_model::rules::Condition;
    if r.conditions.is_empty() {
        return tr("every message").to_owned();
    }
    r.conditions
        .iter()
        .map(|c| {
            let words = c.words().join(", ");
            match c {
                Condition::From(_) => trf!("from {words}", words = words),
                Condition::To(_) => trf!("to {words}", words = words),
                Condition::Subject(_) => trf!("subject has {words}", words = words),
                Condition::Body(_) => trf!("text has {words}", words = words),
                Condition::Words(_) => trf!("subject or text has {words}", words = words),
                Condition::HasAttachment => tr("has an attachment").to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(tr(" and "))
}

/// What the editor asks of the main window.
enum Ask {
    Preview(Box<Rule>, FolderScope),
    Save,
    Delete,
    Close,
}

/// One rule of the list, with its account.
struct Line {
    account: AccountId,
    provider: Provider,
    color: Color32,
    account_name: String,
    rule: Rule,
}

/// A rule in the list: its account's colour, its name, what it does, where it runs, and its
/// switch. The row's response (a click picks it), and the rule turned on or off if its switch was.
fn rule_row(ui: &mut Ui, l: &Line, selected: bool) -> (Response, Option<Rule>) {
    let mut turned: Option<Rule> = None;
    let stroke = if selected { t::accent() } else { t::line() };
    let fill = if selected { t::panel2() } else { Color32::TRANSPARENT };
    let scope = ui.scope_builder(UiBuilder::new().id_salt(("mailalm-rule-row", l.account, &l.rule.id)).sense(Sense::click()), |ui| {
        Frame::new()
            .fill(fill)
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(8)
            .inner_margin(Margin { left: 28, right: 12, top: 12, bottom: 12 })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    let text_width = (ui.available_width() - 48.0).max(80.0);
                    ui.vertical(|ui| {
                        ui.set_width(text_width);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.add(egui::Label::new(RichText::new(l.rule.title()).font(fonts::semibold(13.0)).color(t::text())).selectable(false));
                        let summary = format!("{} · {} → {}", l.account_name, conditions_text(&l.rule), actions_text(&l.rule));
                        let summary = if l.rule.stop { trf!("{rule}; then stop", rule = summary) } else { summary };
                        ui.add(egui::Label::new(RichText::new(summary).size(12.0).color(t::muted())).selectable(false));
                        ui.add_space(3.0);
                        let (icon, text, fg, bg) = match l.rule.place {
                            Where::Server => (Icon::Cloud, tr("Runs on the server"), t::ok(), t::ok_bg()),
                            Where::Local => (Icon::Computer, tr("Runs in MailALM, when it is open"), t::muted(), t::raised()),
                        };
                        controls::chip(ui, Some(icon), text, fg, bg).on_hover_text(place_text(l.rule.place, l.provider));
                        if l.rule.read_only() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(trf!("Made elsewhere with what MailALM can't show ({features}): it can only be deleted here.", features = l.rule.unsupported.join(", ")))
                                        .size(11.5)
                                        .color(t::warn()),
                                )
                                .selectable(false),
                            );
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        let mut on = l.rule.enabled;
                        let can = toggled(&l.rule, l.provider);
                        let response = ui.add_enabled_ui(can.is_some(), |ui| controls::switch(ui, &mut on, tr("Rule enabled"))).inner;
                        let why = match l.rule.place {
                            Where::Server if l.provider == Provider::Gmail => tr("Gmail can't turn a filter off: delete it instead."),
                            _ => tr("This rule can't be turned off from MailALM: change it or delete it."),
                        };
                        if response.on_disabled_hover_text(why).changed() {
                            turned = can;
                        }
                    });
                });
            })
            .response
    });
    let frame = scope.inner.rect;
    let bar = Rect::from_min_max(pos2(frame.left() + 12.0, frame.top() + 12.0), pos2(frame.left() + 16.0, frame.bottom() - 12.0));
    ui.painter().rect_filled(bar, 2.0, l.color);
    (scope.response, turned)
}

impl MailApp {
    /// "Move ▾ → Create a rule from this message": the editor, in Settings, with the sender.
    pub(super) fn rule_from_message(&mut self) {
        let Some(key) = self.selected.clone() else {
            self.say(tr("Select a message first."));
            return;
        };
        let (Some(provider), Some(s)) = (self.account(key.account).map(|a| a.provider), self.summary_of(&key).cloned()) else {
            self.say(tr("A rule is made for a message of an account."));
            return;
        };
        self.rules.editing = Some(Editing { account: key.account, form: RuleForm::from_message(provider, &s), error: None, preview: None, preview_everywhere: false });
        self.rules.selected = None;
        self.settings_ui.junk_account = Some(key.account);
        self.ask_rules(vec![key.account]);
        self.open_settings(Section::Junk);
        self.say(tr("Choose what the rule does with this sender's messages, then save it (Settings, Junk and rules)."));
    }

    /// Asks the accounts' rules, once for each since MailALM started.
    pub(super) fn ask_rules(&mut self, accounts: Vec<AccountId>) {
        for id in accounts {
            if !self.rules.listed.contains(&id) {
                self.rules.listed.push(id);
                self.engine.send(id, Command::Rules(RuleCommand::List));
            }
        }
    }

    /// The rules of every account, and the editor.
    pub(super) fn rules_card(&mut self, ui: &mut Ui) {
        let accounts: Vec<(AccountId, String, Provider, Color32)> = self.ws.accounts().iter().map(|a| (a.id, a.name.clone(), a.provider, t::account(a.color))).collect();
        let mut lines: Vec<Line> = Vec::new();
        let mut reading: Vec<String> = Vec::new();
        for (id, name, provider, color) in &accounts {
            match self.boxes.account(*id).and_then(|s| s.rules.as_ref()) {
                None => reading.push(name.clone()),
                Some(list) => {
                    // The server's first, as they run.
                    let ordered = list.iter().filter(|r| r.place == Where::Server).chain(list.iter().filter(|r| r.place == Where::Local));
                    for r in ordered {
                        lines.push(Line { account: *id, provider: *provider, color: *color, account_name: name.clone(), rule: r.clone() });
                    }
                }
            }
        }
        // The editor's account: its provider, folders and Inbox.
        let edit_account = self.rules.editing.as_ref().map(|e| e.account);
        let edit_provider = edit_account.and_then(|id| accounts.iter().find(|a| a.0 == id)).map_or(Provider::Gmail, |a| a.2);
        let folders: Vec<String> = edit_account.and_then(|id| self.boxes.account(id)).map(|s| s.folders.iter().map(|f| f.path.clone()).collect()).unwrap_or_default();
        let inbox = edit_account.and_then(|id| self.boxes.account(id)).and_then(|s| s.inbox()).map(|f| f.path.clone());
        let new_for = self.settings_ui.junk_account.filter(|a| accounts.iter().any(|x| x.0 == *a)).or(accounts.first().map(|a| a.0));

        let mut ask: Option<Ask> = None;
        let mut turned: Vec<(AccountId, Rule)> = Vec::new();
        let mut picked: Option<(AccountId, Rule)> = None;
        let mut delete: Option<(AccountId, Rule)> = None;
        let mut new_rule = false;
        let mut refresh = false;
        let mut move_to: Option<AccountId> = None;
        let selected = self.rules.selected.clone();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                card_title(ui, tr("Rules · all accounts"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if new_for.is_some() && controls::button(ui, tr("New rule"), &Look::outline_accent().icon(Icon::Plus, 14.0)).clicked() {
                        new_rule = true;
                    }
                    if !accounts.is_empty() && icons::button(ui, Icon::Refresh, vec2(30.0, 28.0), t::muted(), t::panel2(), tr("Refresh")).clicked() {
                        refresh = true;
                    }
                });
            });
            if accounts.is_empty() {
                muted(ui, tr("Add an account first."));
            }
            for name in &reading {
                note(ui, &trf!("{account}: reading the rules…", account = name));
            }
            if lines.is_empty() && reading.is_empty() && !accounts.is_empty() {
                muted(ui, tr("No rule yet."));
            }
            for l in &lines {
                let is_selected = selected.as_ref().is_some_and(|(a, id)| *a == l.account && *id == l.rule.id);
                let (row, turn) = rule_row(ui, l, is_selected);
                if let Some(r) = turn {
                    turned.push((l.account, r));
                }
                if row.clicked() {
                    picked = Some((l.account, l.rule.clone()));
                }
                row.context_menu(|ui| {
                    if !l.rule.read_only() && ui.button(tr("Edit…")).clicked() {
                        picked = Some((l.account, l.rule.clone()));
                        ui.close();
                    }
                    if ui.button(tr("Delete…")).clicked() {
                        delete = Some((l.account, l.rule.clone()));
                        ui.close();
                    }
                });
            }
            // A rule made elsewhere, picked: what it is, and its deletion.
            if let Some((account, id)) = &selected
                && self.rules.editing.is_none()
                && let Some(l) = lines.iter().find(|l| l.account == *account && l.rule.id == *id && l.rule.read_only())
            {
                controls::accent_card(ui, |ui| {
                    ui.label(RichText::new(l.rule.title()).font(fonts::semibold(13.0)).color(t::text()));
                    muted(ui, &trf!("Made elsewhere with what MailALM can't show ({features}): it can only be deleted here.", features = l.rule.unsupported.join(", ")));
                    if controls::button(ui, tr("Delete…"), &Look::plain(t::danger())).clicked() {
                        delete = Some((l.account, l.rule.clone()));
                    }
                });
            }
            if let Some(e) = &mut self.rules.editing {
                let account_name = accounts.iter().find(|a| a.0 == e.account).map(|a| a.1.clone()).unwrap_or_default();
                controls::accent_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let title = if e.form.id.is_empty() { tr("New rule") } else { tr("Change the rule") };
                        ui.label(RichText::new(title).font(fonts::bold(15.0)).color(t::text()));
                        if e.form.id.is_empty() && accounts.len() > 1 {
                            egui::ComboBox::from_id_salt("mailalm-rule-account").selected_text(account_name.clone()).show_ui(ui, |ui| {
                                for (id, name, ..) in &accounts {
                                    if ui.selectable_label(*id == e.account, name.as_str()).clicked() && *id != e.account {
                                        move_to = Some(*id);
                                    }
                                }
                            });
                        } else {
                            ui.label(RichText::new(&account_name).color(t::muted()));
                        }
                    });
                    if let Some(a) = editor(ui, e, edit_provider, &folders, &mut self.rules.next_preview, inbox.as_deref()) {
                        ask = Some(a);
                    }
                });
            }
            note(ui, tr("Rule actions: move, mark as read, flag, category, delete. Forwarding asks for your confirmation when the rule is saved. Rules never start a program."));
        });

        if refresh {
            self.rules.listed.clear();
            self.ask_rules(accounts.iter().map(|a| a.0).collect());
        }
        for (account, rule) in turned {
            if !self.engine.send(account, Command::Rules(RuleCommand::Save(Box::new(rule)))) {
                self.warn(tr("The account is not running: nothing was changed."));
            }
        }
        if let Some((account, rule)) = picked {
            self.rules.selected = Some((account, rule.id.clone()));
            self.rules.editing =
                (!rule.read_only()).then(|| Editing { account, form: RuleForm::from_rule(&rule), error: None, preview: None, preview_everywhere: false });
        }
        if new_rule && let Some(account) = new_for {
            let provider = accounts.iter().find(|a| a.0 == account).map_or(Provider::Gmail, |a| a.2);
            self.rules.selected = None;
            self.rules.editing = Some(Editing { account, form: RuleForm::new(provider), error: None, preview: None, preview_everywhere: false });
        }
        if let Some(account) = move_to
            && let Some(e) = &mut self.rules.editing
        {
            let provider = accounts.iter().find(|a| a.0 == account).map_or(Provider::Gmail, |a| a.2);
            e.account = account;
            e.form.place = default_place(provider);
            e.preview = None;
            e.error = None;
            // Another account's folders: the folder to move to is chosen again.
            for a in &mut e.form.actions {
                if a.kind == ActKind::MoveTo {
                    a.value.clear();
                }
            }
        }
        if let Some(d) = delete {
            self.rules.delete = Some(d);
        }
        match ask {
            Some(Ask::Preview(rule, scope)) => {
                let pid = self.rules.next_preview;
                if let Some(e) = &mut self.rules.editing {
                    e.preview = Some((pid, None));
                    let account = e.account;
                    self.engine.send(account, Command::Rules(RuleCommand::Preview { id: pid, rule, folders: scope }));
                }
            }
            Some(Ask::Save) => self.save_rule(),
            Some(Ask::Delete) => {
                if let Some(e) = &self.rules.editing
                    && let Some(l) = lines.iter().find(|l| l.account == e.account && l.rule.id == e.form.id)
                {
                    self.rules.delete = Some((l.account, l.rule.clone()));
                }
            }
            Some(Ask::Close) => {
                self.rules.editing = None;
                self.rules.selected = None;
            }
            None => {}
        }
        self.rules_dialogs(ui.ctx());
    }

    /// Saves the rule edited, once the forwarding (if any) is confirmed.
    fn save_rule(&mut self) {
        let provider = self.rules.editing.as_ref().and_then(|e| self.account(e.account)).map(|a| a.provider);
        let Some(e) = &mut self.rules.editing else { return };
        let Some(provider) = provider else {
            e.error = Some(tr("The account is not running: the rule was not saved.").to_owned());
            return;
        };
        if e.form.needs_forward_confirmation(e.account) && e.form.place == Where::Server {
            self.rules.confirm_forward = true;
            return;
        }
        match e.form.build(e.account, provider) {
            Ok(rule) => {
                let account = e.account;
                let name = rule.title();
                if self.engine.send(account, Command::Rules(RuleCommand::Save(Box::new(rule)))) {
                    self.rules.editing = None;
                    self.rules.selected = None;
                    self.say(trf!("Saving the rule \"{name}\"… the list shows it once the account has it.", name = name));
                } else if let Some(e) = &mut self.rules.editing {
                    e.error = Some(tr("The account is not running: the rule was not saved.").to_owned());
                    // A save that failed asks for the forwarding's confirmation again.
                    e.form.forget_forward_confirmation();
                }
            }
            Err(err) => {
                e.error = Some(err);
                e.form.forget_forward_confirmation();
            }
        }
    }

    fn rules_dialogs(&mut self, ctx: &egui::Context) {
        if self.rules.confirm_forward {
            let to = self
                .rules
                .editing
                .as_ref()
                .map(|e| e.form.actions.iter().filter(|a| a.kind == ActKind::Forward).map(|a| a.value.clone()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            let mut answer: Option<bool> = None;
            let m = egui::Modal::new(Id::unique("mailalm-confirm-forward")).show(ctx, |ui| {
                ui.set_width(500.0);
                ui.heading(tr("Forward these messages?"));
                ui.add_space(6.0);
                ui.label(trf!("This rule makes the account's server send a copy of every message it matches to {to}, from now on, even while MailALM is closed, without asking again.", to = to));
                ui.label(RichText::new(tr("Mail leaves your account this way without you seeing it: make sure the address is yours or someone you trust, and that the conditions are narrow.")).color(t::warn()));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Forward these messages")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        answer = Some(false);
                    }
                });
            });
            if m.should_close() && answer.is_none() {
                answer = Some(false);
            }
            if let Some(yes) = answer {
                self.rules.confirm_forward = false;
                if yes {
                    if let Some(e) = &mut self.rules.editing {
                        e.form.confirm_forward(e.account);
                    }
                    self.save_rule();
                }
            }
        }
        if let Some((account, rule)) = self.rules.delete.clone() {
            let mut answer: Option<bool> = None;
            let m = egui::Modal::new(Id::unique("mailalm-delete-rule")).show(ctx, |ui| {
                ui.set_width(460.0);
                ui.heading(tr("Delete this rule?"));
                ui.add_space(6.0);
                ui.label(RichText::new(rule.title()).strong());
                ui.label(match rule.place {
                    Where::Server => tr("It is deleted from the account's server: it stops running there."),
                    Where::Local => tr("MailALM stops running it."),
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Delete")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        answer = Some(false);
                    }
                });
            });
            if m.should_close() && answer.is_none() {
                answer = Some(false);
            }
            if let Some(yes) = answer {
                self.rules.delete = None;
                if yes {
                    if self.rules.editing.as_ref().is_some_and(|e| e.account == account && e.form.id == rule.id) {
                        self.rules.editing = None;
                    }
                    self.rules.selected = None;
                    if !self.engine.send(account, Command::Rules(RuleCommand::Delete { id: rule.id.clone(), place: rule.place })) {
                        self.warn(tr("The account is not running: the rule was not deleted."));
                    }
                }
            }
        }
    }
}

/// The editor; what it asks of the main window.
fn editor(ui: &mut Ui, e: &mut Editing, provider: Provider, folders: &[String], next_preview: &mut u64, inbox: Option<&str>) -> Option<Ask> {
    let mut ask = None;
    let server_ok = host_of(provider).is_some();
    ui.horizontal(|ui| {
        ui.label(tr("Name"));
        ui.add(TextEdit::singleline(&mut e.form.name).desired_width(320.0).hint_text(if provider == Provider::Gmail { tr("Gmail filters have no name") } else { "" }));
    });
    ui.horizontal(|ui| {
        ui.label(tr("Runs"));
        ui.add_enabled_ui(server_ok && e.form.id.is_empty(), |ui| {
            ui.radio_value(&mut e.form.place, Where::Server, tr("On the server"));
        });
        ui.add_enabled_ui(e.form.id.is_empty(), |ui| {
            ui.radio_value(&mut e.form.place, Where::Local, tr("In MailALM"));
        });
    });
    note(ui, place_text(e.form.place, provider));
    controls::switch_row(ui, &mut e.form.enabled, tr("On"), "");
    controls::switch_row(ui, &mut e.form.stop, tr("Then stop: the rules after it don't run on these messages"), "");
    ui.add_space(4.0);
    ui.label(RichText::new(tr("WHEN EVERY CONDITION HOLDS (words separated by commas: any of them)")).size(11.0).color(t::faint()));
    let mut remove: Option<usize> = None;
    for (i, c) in e.form.conditions.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("mailalm-rule-cond", i)).selected_text(c.kind.label()).width(190.0).show_ui(ui, |ui| {
                for k in CondKind::ALL {
                    ui.selectable_value(&mut c.kind, k, k.label());
                }
            });
            if c.kind != CondKind::HasAttachment {
                ui.add(TextEdit::singleline(&mut c.words).desired_width(260.0));
            }
            if ui.small_button(tr("Remove")).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        e.form.conditions.remove(i);
    }
    if ui.small_button(tr("Add a condition")).clicked() {
        e.form.conditions.push(CondRow { kind: CondKind::Subject, words: String::new() });
    }
    ui.add_space(4.0);
    ui.label(RichText::new(tr("THEN")).size(11.0).color(t::faint()));
    let mut remove: Option<usize> = None;
    for (i, a) in e.form.actions.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("mailalm-rule-act", i)).selected_text(a.kind.label()).width(190.0).show_ui(ui, |ui| {
                for k in ActKind::ALL {
                    ui.selectable_value(&mut a.kind, k, k.label());
                }
            });
            match a.kind {
                ActKind::MoveTo => {
                    let shown = if a.value.is_empty() { tr("Choose a folder").to_owned() } else { a.value.clone() };
                    egui::ComboBox::from_id_salt(("mailalm-rule-folder", i)).selected_text(shown).width(220.0).show_ui(ui, |ui| {
                        for f in folders {
                            ui.selectable_value(&mut a.value, f.clone(), f.as_str());
                        }
                    });
                }
                ActKind::Category => {
                    ui.add(TextEdit::singleline(&mut a.value).desired_width(200.0).hint_text(tr("Category or label")));
                }
                ActKind::Forward => {
                    ui.add(TextEdit::singleline(&mut a.value).desired_width(240.0).hint_text(tr("address@example.com")));
                }
                _ => {}
            }
            if ui.small_button(tr("Remove")).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        e.form.actions.remove(i);
    }
    if ui.small_button(tr("Add an action")).clicked() {
        e.form.actions.push(ActRow { kind: ActKind::MarkRead, value: String::new() });
    }
    if e.form.forwards() {
        ui.label(
            RichText::new(tr("Forwarding is only for a rule on the server, and MailALM asks you to confirm it when you save: it sends your mail to another address."))
                .size(11.5)
                .color(t::warn()),
        );
    }
    if let Some(err) = &e.error {
        ui.label(RichText::new(err).color(t::danger()));
    }
    // The preview: the cached messages it would touch.
    match &e.preview {
        Some((_, None)) => {
            muted(ui, tr("Looking through the cached messages…"));
        }
        Some((_, Some(hits))) => {
            let touched = if hits.len() == 1 { tr("1 cached message would be touched").to_owned() } else { trf!("{count} cached messages would be touched", count = hits.len()) };
            ui.label(RichText::new(touched).font(fonts::semibold(13.0)).color(t::text()));
            note(ui, tr("A rule acts on mail that arrives after it is saved: these messages stay where they are."));
            ScrollArea::vertical().id_salt("mailalm-rule-preview").max_height(200.0).show(ui, |ui| {
                for (folder, s) in hits.iter().take(PREVIEW_SHOWN) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(time::short(s.date)).size(12.0).color(t::faint()));
                        ui.label(RichText::new(s.from.display()).size(12.5));
                        ui.label(RichText::new(if s.subject.is_empty() { tr("(no subject)") } else { s.subject.as_str() }).size(12.5).color(t::muted()));
                        ui.label(RichText::new(folder).size(11.5).color(t::faint()));
                    });
                }
            });
        }
        None => {}
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if controls::primary(ui, tr("Save the rule")).clicked() {
            ask = Some(Ask::Save);
        }
        if controls::secondary(ui, tr("Cancel")).clicked() {
            ask = Some(Ask::Close);
        }
        if controls::button(ui, tr("Show matches"), &Look::plain(t::accent_text())).on_hover_text(tr("Looks through the messages MailALM has cached; nothing is changed")).clicked() {
            let folders = match (e.preview_everywhere, inbox) {
                (false, Some(p)) => FolderScope::Folder(p.to_owned()),
                _ => FolderScope::Account,
            };
            *next_preview += 1;
            ask = Some(Ask::Preview(Box::new(e.form.rule()), folders));
        }
        controls::switch(ui, &mut e.preview_everywhere, tr("in every folder, not only the Inbox"));
        ui.label(RichText::new(tr("in every folder, not only the Inbox")).size(12.0).color(t::muted()));
        if !e.form.id.is_empty() && controls::button(ui, tr("Delete…"), &Look::plain(t::danger())).clicked() {
            ask = Some(Ask::Delete);
        }
    });
    note(ui, tr("A rule never starts a program: MailALM has no such action."));
    ask
}
