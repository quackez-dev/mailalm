//! Settings → Junk and rules (JunkRules mockup): a tab per account, that account's blocked
//! senders, and the rules of every account beside them (`rules.rs`).
//!
//! Blocking is done on the account's server whenever the provider allows it:
//! - Gmail: a filter "from: …" → Spam (the Trash if Gmail refuses Spam), listed from Gmail with
//!   the "never to Spam" ones; removing one removes the filter.
//! - Outlook.com: Microsoft's API can't change its blocked senders list, so a typed sender becomes
//!   a server inbox rule "From … → move to Junk Email" (`rule_form::block_rule`); those rules are
//!   the list shown, and unblocking deletes the rule.
//! - IMAP: the same, as a MailALM rule run on new mail while MailALM is open.

use egui::{Color32, RichText, Sense, TextEdit, Ui, Vec2, vec2};
use mailalm_engine::{Command, RuleCommand, SenderCommand, SenderRuleKind};
use mailalm_model::rules::Where;
use mailalm_model::{AccountId, FolderRole, Provider};

use super::MailApp;
use super::controls::{self, Look, card, card_title, muted, note};
use crate::fonts;
use crate::i18n::{tr, trf};
use crate::icons::Icon;
use crate::rule_form::{block_rule, blocked_by, blocked_entry};
use crate::theme as t;

/// What removes a line of the list.
#[derive(Clone)]
enum Removal {
    /// A Gmail filter, by its id.
    Filter(String),
    /// A rule, by its id, where it runs.
    Rule(String, Where),
}

impl Removal {
    fn command(self) -> Command {
        match self {
            Removal::Filter(id) => Command::Senders(SenderCommand::Remove(id)),
            Removal::Rule(id, place) => Command::Rules(RuleCommand::Delete { id, place }),
        }
    }
}

/// One line of the blocked senders' list.
struct Blocked {
    who: String,
    how: &'static str,
    remove: Removal,
    /// The button's text ("Unblock", or "Remove" for a sender never sent to Spam).
    button: &'static str,
}

/// How an account blocks a sender, in a line (the dashed boxes of the other accounts).
fn how_it_blocks(provider: Provider) -> &'static str {
    match provider {
        Provider::Gmail => tr("Server filter \"from: …\" → Spam (the Trash if Gmail refuses Spam). Never to Spam: Junk ▾, Never block sender."),
        Provider::Outlook => tr("Server rule \"From … → move to Junk Email\": Outlook.com's own blocked senders list has no app access."),
        Provider::Imap(_) => tr("MailALM rule \"From … → move to Junk\", run on new mail while MailALM is open."),
    }
}

impl MailApp {
    /// The Junk and rules section.
    pub(super) fn junk_section(&mut self, ui: &mut Ui) {
        let accounts: Vec<(AccountId, String, Provider, Color32)> = self.ws.accounts().iter().map(|a| (a.id, a.name.clone(), a.provider, t::account(a.color))).collect();
        let Some(first) = accounts.first().map(|a| a.0) else {
            card(ui, |ui| muted(ui, tr("Add an account first.")));
            return;
        };
        let current = self.settings_ui.junk_account.filter(|a| accounts.iter().any(|(id, ..)| id == a)).unwrap_or(first);
        self.settings_ui.junk_account = Some(current);
        let mut chosen: Option<AccountId> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (id, name, _, color) in &accounts {
                if controls::account_tab(ui, *color, name, *id == current).clicked() && *id != current {
                    chosen = Some(*id);
                }
            }
        });
        if let Some(id) = chosen {
            self.settings_ui.junk_account = Some(id);
            self.settings_ui.block_error = None;
        }
        let current = self.settings_ui.junk_account.unwrap_or(first);
        // Gmail's filters, asked once per account; the rules of every account (the list of an
        // Outlook or IMAP account's blocked senders is made of its rules).
        if accounts.iter().any(|(id, _, p, _)| *id == current && *p == Provider::Gmail) && !self.settings_ui.senders_listed.contains(&current) {
            self.settings_ui.senders_listed.push(current);
            self.engine.send(current, Command::Senders(SenderCommand::List));
        }
        self.ask_rules(accounts.iter().map(|a| a.0).collect());
        ui.add_space(18.0);
        controls::two_columns(ui, 960.0, 0.55, |ui, column| {
            if column == 0 {
                self.blocked_card(ui, current);
            } else {
                self.rules_card(ui);
            }
        });
    }

    /// The blocked senders of an account: what blocks one, the list, how the others do it.
    fn blocked_card(&mut self, ui: &mut Ui, id: AccountId) {
        let Some(account) = self.ws.account(id) else { return };
        let (name, provider) = (account.name.clone(), account.provider);
        let others: Vec<(String, Provider, Color32)> =
            self.ws.accounts().iter().filter(|a| a.id != id).map(|a| (a.name.clone(), a.provider, t::account(a.color))).collect();
        let state = self.boxes.account(id);
        let junk = state.and_then(|s| s.folder_with_role(FolderRole::Junk)).map(|f| f.path.clone());
        // The list, or why there is none yet.
        let (list, waiting): (Vec<Blocked>, Option<&'static str>) = match provider {
            Provider::Gmail => match state.and_then(|s| s.sender_rules.as_ref()) {
                None => (Vec::new(), Some(tr("Reading Gmail's filters…"))),
                Some(rules) => (
                    rules
                        .iter()
                        .map(|r| {
                            let (how, button) = match r.kind {
                                SenderRuleKind::Spam => (tr("blocked: to Spam"), tr("Unblock")),
                                SenderRuleKind::Trash => (tr("blocked: to the Trash"), tr("Unblock")),
                                SenderRuleKind::NeverSpam => (tr("allowed: never to Spam"), tr("Remove")),
                            };
                            Blocked { who: r.address.clone(), how, remove: Removal::Filter(r.id.clone()), button }
                        })
                        .collect(),
                    None,
                ),
            },
            _ => match (state.and_then(|s| s.rules.as_ref()), &junk) {
                (_, None) if state.is_some_and(|s| !s.folders.is_empty()) => (Vec::new(), Some(tr("This account has no Junk folder: MailALM can't move a sender's mail there."))),
                (_, None) => (Vec::new(), Some(tr("Waiting for the account's folders…"))),
                (None, Some(_)) => (Vec::new(), Some(tr("Reading the rules…"))),
                (Some(rules), Some(junk)) => (
                    rules
                        .iter()
                        .filter_map(|r| {
                            let who = blocked_by(r, junk)?;
                            let how = if r.place == Where::Server { tr("Server rule → Junk") } else { tr("MailALM rule → Junk") };
                            Some(Blocked { who: who.to_owned(), how, remove: Removal::Rule(r.id.clone(), r.place), button: tr("Unblock") })
                        })
                        .collect(),
                    None,
                ),
            },
        };
        let can_block = provider == Provider::Gmail || junk.is_some();
        let mut block = false;
        let mut remove: Option<Removal> = None;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                card_title(ui, &trf!("Blocked senders · {account}", account = name));
                let (icon, text, fg, bg) = match provider {
                    Provider::Gmail => (Icon::Cloud, tr("Synced with Gmail"), t::ok(), t::ok_bg()),
                    Provider::Outlook => (Icon::Cloud, tr("Server rules on Outlook.com"), t::ok(), t::ok_bg()),
                    Provider::Imap(_) => (Icon::Computer, tr("Run by MailALM"), t::muted(), t::raised()),
                };
                controls::chip(ui, Some(icon), text, fg, bg);
            });
            muted(
                ui,
                match provider {
                    Provider::Gmail => tr("Blocking a sender makes a Gmail filter that sends their mail to Spam. Junk ▾, Block sender, on a message does the same."),
                    Provider::Outlook => tr("Junk ▾, Report junk, on a message reports it to Outlook.com, which moves it to Junk Email. Outlook.com does not let apps change its blocked senders: below are the senders blocked from MailALM."),
                    Provider::Imap(_) => tr("This server keeps no blocked senders MailALM can reach: MailALM moves their new mail to the Junk folder itself, while it runs."),
                },
            );
            ui.add_enabled_ui(can_block, |ui| {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 110.0).max(160.0);
                    let edit = ui.add(
                        TextEdit::singleline(&mut self.settings_ui.block_text)
                            .hint_text(tr("address@example.com or @example.com"))
                            .desired_width(width)
                            .margin(egui::Margin::symmetric(10, 7)),
                    );
                    let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if controls::button(ui, tr("Block"), &Look::primary().icon(Icon::Ban, 15.0)).clicked() || entered {
                        block = true;
                    }
                });
            });
            if let Some(e) = &self.settings_ui.block_error {
                ui.label(RichText::new(e).size(12.0).color(t::danger()));
            }
            note(
                ui,
                match provider {
                    Provider::Gmail => tr("A typed address or @domain becomes a Gmail filter: \"from: …\" → Spam."),
                    Provider::Outlook => tr("A typed address has no message to report, so it becomes a server rule: \"From … → move to Junk Email\"."),
                    Provider::Imap(_) => tr("A typed address becomes a MailALM rule: \"From … → move to Junk\"."),
                },
            );
            // The list.
            egui::Frame::new().stroke(egui::Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                let (head, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
                ui.painter().rect_filled(head, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, t::panel2());
                let sender_w = (width - 24.0 - 100.0) * 0.6;
                let font = fonts::semibold(12.0);
                ui.painter().text(egui::pos2(head.left() + 12.0, head.center().y), egui::Align2::LEFT_CENTER, tr("Sender"), font.clone(), t::faint());
                ui.painter().text(egui::pos2(head.left() + 22.0 + sender_w, head.center().y), egui::Align2::LEFT_CENTER, tr("How"), font, t::faint());
                if let Some(text) = waiting {
                    controls::row_line(ui);
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
                        ui.label(RichText::new(text).size(12.5).color(t::muted()));
                    });
                } else if list.is_empty() {
                    controls::row_line(ui);
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
                        ui.label(RichText::new(tr("No sender is blocked from MailALM yet.")).size(12.5).color(t::muted()));
                    });
                }
                for (i, b) in list.iter().enumerate() {
                    controls::row_line(ui);
                    let (row, _) = ui.allocate_exact_size(vec2(width, 38.0), Sense::hover());
                    let p = ui.painter_at(row);
                    let sender = egui::Rect::from_min_max(row.min, egui::pos2(row.left() + 12.0 + sender_w, row.bottom()));
                    p.with_clip_rect(sender).text(egui::pos2(row.left() + 12.0, row.center().y), egui::Align2::LEFT_CENTER, &b.who, fonts::regular(13.0), t::text());
                    // The way it is blocked, as a chip.
                    let galley = p.layout_no_wrap(b.how.to_owned(), fonts::regular(12.0), t::muted());
                    let chip = egui::Rect::from_min_size(egui::pos2(row.left() + 22.0 + sender_w, row.center().y - galley.size().y / 2.0 - 2.0), galley.size() + vec2(16.0, 4.0));
                    p.rect_filled(chip, 10.0, t::raised());
                    p.rect_stroke(chip, 10.0, egui::Stroke::new(1.0, t::line()), egui::StrokeKind::Inside);
                    p.galley(chip.min + vec2(8.0, 2.0), galley, t::muted());
                    let mut inner = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("mailalm-blocked-row", i))
                            .max_rect(egui::Rect::from_min_max(egui::pos2(row.right() - 100.0, row.top()), row.max))
                            .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    );
                    inner.add_space(12.0);
                    if controls::small(&mut inner, b.button).clicked() {
                        remove = Some(b.remove.clone());
                    }
                }
            });
            controls::inset(ui, |ui| {
                ui.label(
                    RichText::new(match provider {
                        Provider::Gmail => tr("Gmail filters made by MailALM (a sender's address, to Spam, to the Trash, or never to Spam). Other filters are left alone, in Gmail's settings."),
                        Provider::Outlook => tr("Safe senders and Outlook.com's own blocked senders have no app access: manage them in Outlook.com's settings (Mail, Junk email)."),
                        Provider::Imap(_) => tr("The server's own junk filter, if it has one, is managed on the provider's webmail."),
                    })
                    .size(12.5)
                    .color(t::muted()),
                );
            });
            if !others.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(8.0);
                    let width = ((ui.available_width() - 8.0 * (others.len().min(3) as f32 - 1.0)) / others.len().min(3) as f32).max(170.0);
                    for (other, p, color) in &others {
                        egui::Frame::new().stroke(egui::Stroke::new(1.0, t::line())).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                            ui.set_width(width - 26.0);
                            ui.horizontal(|ui| {
                                let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 4.0, *color);
                                ui.label(RichText::new(other).font(fonts::semibold(13.0)).color(t::text()));
                            });
                            ui.label(RichText::new(how_it_blocks(*p)).size(12.0).color(t::muted()));
                        });
                    }
                });
            }
        });
        if let Some(r) = remove {
            self.engine.send(id, r.command());
        }
        if block {
            self.block_typed(id, provider, junk);
        }
    }

    /// Blocks what was typed, on the account's server when it can.
    fn block_typed(&mut self, id: AccountId, provider: Provider, junk: Option<String>) {
        let Some(entry) = blocked_entry(&self.settings_ui.block_text) else {
            self.settings_ui.block_error = Some(tr("Type an address (name@example.com) or a domain (@example.com).").to_owned());
            return;
        };
        let sent = match (provider, junk) {
            (Provider::Gmail, _) => self.engine.send(id, Command::Senders(SenderCommand::Block(entry.clone()))),
            (_, Some(junk)) => self.engine.send(id, Command::Rules(RuleCommand::Save(Box::new(block_rule(&entry, &junk, provider))))),
            (_, None) => false,
        };
        if sent {
            self.settings_ui.block_text.clear();
            self.settings_ui.block_error = None;
            self.say(trf!("Blocking {sender}… the list shows it once the account has it.", sender = entry));
        } else {
            self.settings_ui.block_error = Some(tr("The account is not running: nothing was done.").to_owned());
        }
    }
}
