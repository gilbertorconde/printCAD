//! The assistant panel on the right: chats with AI agents, one tab each.
//!
//! The app keeps the chats; this draws them and answers with commands.
//! Above the chat, the changes agents asked for that wait for the user's
//! OK. In the chat: the conversation (the agent's message, its thinking
//! folded away, the tools it called, its plan, its requests for
//! permission), and a box to write in: Enter sends, Shift+Enter starts a
//! new line, Up in an empty box brings back the last message sent, and `@`
//! lists the open files, selection and notes to mention, each a chip in the
//! text that Backspace or Delete takes away whole. Geometry also has
//! numbered buttons in message order: a click shows the whole group and
//! emphasizes that number, lost references say so, and Hide clears the
//! viewport's references without changing the message. The
//! agent's messages are markdown; each message copies from a button shown
//! on hover, and the header (or Alt+Up and Alt+Down) jumps between the
//! user's own messages. The history button beside the tabs lists the
//! chats closed before, this file's first and newest first, to search,
//! reopen as a tab or remove for good.

use egui::RichText;
use ui_kit::completion::{Candidate, Completer, Completion, cursor_of, nearest, place_cursor};
use ui_kit::markdown;
use ui_kit::tokens::*;
use ui_kit::widgets::{
    Card, RowLook, Tab, filter_field, icon_button, list_row_with, overline, primary_button,
    row_detail, secondary_button, small_secondary_button, tab_plus, toggle,
};
use ui_kit::{mono, sans, sans_medium};

use super::UiCommand;
use crate::contract::{ReferenceView, reference_color};
use agents::acp::{OptionValue, SessionOption};
use assistant::Approval;
use assistant::mentions::{Mention, MentionOption, find_tokens, geometry_in_text};
use assistant::{Chat, ChatEntry, ChatStatus, PastChat};

/// The panel's own state: whether it shows, the chat on screen and what
/// is being written in each chat.
#[derive(Debug, Default)]
pub struct AssistantState {
    pub open: bool,
    /// The chat on screen, by id.
    active: Option<String>,
    /// Chats known last frame: a new one comes to the front.
    known: usize,
    drafts: std::collections::HashMap<String, String>,
    /// The queued messages open in their cards' editors, by chat and
    /// queued id.
    queued_edits: std::collections::HashMap<(String, u64), QueuedEdit>,
    /// The rules of the document on screen, while they are being edited.
    rules_draft: Option<String>,
    /// The chat being renamed, by id, the name typed so far, and whether
    /// the field has had the keyboard yet.
    renaming: Option<(String, String, bool)>,
    /// Where each chat's conversation was scrolled to, last frame.
    scroll: std::collections::HashMap<String, ChatScroll>,
    /// The history of closed chats, while it is open.
    history: Option<HistoryView>,
}

/// A queued message as its card's editor holds it: the text, the
/// attachments taken off (by index), and whether the editor has had the
/// keyboard yet.
#[derive(Debug, Default)]
struct QueuedEdit {
    text: String,
    removed: Vec<usize>,
    focused: bool,
}

/// The history list's own state: the search typed and whether every
/// file's chats show, not only the document on screen's.
#[derive(Debug, Default)]
struct HistoryView {
    query: String,
    every_file: bool,
}

/// A conversation's scroll as last drawn: where the user's messages sit in
/// it, how far down it is, and a jump asked for.
#[derive(Debug, Default)]
struct ChatScroll {
    /// Each user message's entry and its top, from the top of the
    /// conversation.
    user_tops: Vec<(usize, f32)>,
    offset: f32,
    at_bottom: bool,
    jump: Option<Jump>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Jump {
    Previous,
    Next,
    Latest,
}

impl ChatScroll {
    /// The entry a jump lands on: the user's message above (or below) the
    /// top of the view, or the conversation's end.
    fn target(&self, jump: Jump, last: usize) -> Option<usize> {
        // A message whose top is at the view's top already counts as seen.
        const SLACK: f32 = 4.0;
        match jump {
            Jump::Previous => self
                .user_tops
                .iter()
                .rev()
                .find(|(_, top)| *top < self.offset - SLACK)
                .map(|(i, _)| *i),
            Jump::Next => self
                .user_tops
                .iter()
                .find(|(_, top)| *top > self.offset + SLACK)
                .map(|(i, _)| *i),
            Jump::Latest => Some(last),
        }
    }
}

impl AssistantState {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    /// Show chat `chat` with `text` in its box and the keyboard there, as
    /// if typed.
    pub fn type_into(&mut self, ctx: &egui::Context, chat: &str, text: &str) {
        self.open = true;
        self.active = Some(chat.to_string());
        self.drafts.insert(chat.to_string(), text.to_string());
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(("assistant_input", chat))));
    }
}

/// What the panel reads each frame.
pub struct AssistantInputs<'a> {
    pub task_open: bool,
    pub chats: &'a [Chat],
    pub approvals: &'a [Approval],
    pub agent_checkpoints: &'a [&'a crate::contract::AssistantCheckpoint],
    /// The agents of the Preferences, by name.
    pub agents: Vec<String>,
    /// The name of the document on screen, and the rules its agents keep
    /// to.
    pub document_name: &'a str,
    pub document_rules: &'a str,
    /// The paste key went down this frame.
    pub paste_pressed: bool,
    /// What the `@` list offers a chat, by the tab it works on.
    pub mentions: &'a [(uuid::Uuid, Vec<MentionOption>)],
    /// The closed chats the history offers, newest first.
    pub past_chats: &'a [PastChat],
    /// Geometry references currently shown in the viewport.
    pub references: Option<&'a ReferenceView>,
}

/// What the panel asked for beyond commands.
#[derive(Debug, Default)]
pub struct AssistantResult {
    /// Open Preferences on the AI agents page.
    pub open_agent_settings: bool,
}

pub fn draw_assistant(
    ui: &mut egui::Ui,
    state: &mut AssistantState,
    inputs: AssistantInputs<'_>,
    commands: &mut Vec<UiCommand>,
) -> AssistantResult {
    let mut result = AssistantResult::default();
    if !state.open {
        return result;
    }
    let AssistantInputs {
        task_open,
        chats,
        approvals,
        agent_checkpoints,
        agents,
        document_name,
        document_rules,
        paste_pressed,
        mentions,
        past_chats,
        references,
    } = inputs;
    // A chat opened since last frame takes the screen; one closed gives it
    // back to the last.
    if chats.len() > state.known {
        state.active = chats.last().map(|c| c.id.clone());
    }
    state.known = chats.len();
    if !state
        .active
        .as_ref()
        .is_some_and(|id| chats.iter().any(|c| &c.id == id))
    {
        state.active = chats.last().map(|c| c.id.clone());
    }

    // The viewport keeps its room whatever the window's size: the panel
    // never takes more than this, and its content never widens it.
    let reserved = if task_open {
        super::task_panel::TASK_PANEL_WIDTH + 180.
    } else {
        MIN_VIEWPORT_WIDTH
    };
    if task_open && ui.available_width() < reserved + MIN_PANEL_WIDTH {
        return result;
    }
    let room = (ui.available_width() - reserved).max(MIN_PANEL_WIDTH);
    egui::Panel::right("assistant_panel")
        .resizable(true)
        .default_size(380.0f32.min(room))
        .size_range(MIN_PANEL_WIDTH..=MAX_PANEL_WIDTH.min(room))
        .frame(
            egui::Frame::new()
                .fill(BG1)
                .inner_margin(egui::Margin::symmetric(10, 8)),
        )
        .show(ui, |ui| {
            super::panel_contents(ui, |ui| {
                // Nothing paints past the panel, whatever its content asks.
                ui.set_clip_rect(ui.max_rect());
                let panel = ui.max_rect();
                if let Some(chat) = state.active.clone() {
                    take_dropped_files(ui, panel, chat, commands);
                }
                tab_strip(ui, state, chats, &agents, commands, &mut result);
                history_list(ui, state, past_chats, commands);
                rename_row(ui, state, chats, commands);
                rules_editor(ui, state, document_name, document_rules, commands);
                ui.separator();
                if !approvals.is_empty() {
                    egui::ScrollArea::vertical()
                        .id_salt("approvals")
                        .max_height((ui.available_height() * 0.65).max(145.))
                        .show(ui, |ui| {
                            for approval in approvals {
                                ui.push_id(approval.id, |ui| {
                                    approval_card(ui, approval, chats, commands)
                                });
                            }
                        });
                }
                if !agent_checkpoints.is_empty() {
                    let header = egui::CollapsingHeader::new(format!(
                        "Assistant checkpoints ({})",
                        agent_checkpoints.len()
                    ))
                    .id_salt("agent_points")
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("agent_steps")
                            .max_height(210.)
                            .show(ui, |ui| {
                                for point in agent_checkpoints {
                                    ui.push_id(point.id, |ui| checkpoint(ui, point, commands));
                                }
                            });
                    });
                    super::widget_map::note(
                        ui.ctx(),
                        || "assistant-checkpoints".into(),
                        header.header_response.rect,
                    );
                }
                let Some(chat) = state
                    .active
                    .as_ref()
                    .and_then(|id| chats.iter().find(|c| &c.id == id))
                else {
                    empty(ui, &agents, commands, &mut result);
                    return;
                };
                // A chat from an earlier visit wakes once it is on screen.
                if chat.status == ChatStatus::Resting {
                    commands.push(UiCommand::WakeChat(chat.id.clone()));
                }
                let scroll = state.scroll.entry(chat.id.clone()).or_default();
                chat_header(ui, chat, scroll, commands);
                if let Some(view) = references.filter(|view| view.chat == chat.id) {
                    ui.horizontal_wrapped(|ui| {
                        let lost = view.lost.get(view.focus).copied().unwrap_or(true);
                        let status = if lost { " · lost" } else { "" };
                        ui.label(
                            RichText::new(format!(
                                "Reference {} of {}{status}",
                                view.focus + 1,
                                view.mentions.len()
                            ))
                            .font(sans(FONT_XS))
                            .color(if lost { WARNING } else { TEXT2 }),
                        );
                        let hide = small_secondary_button(ui, "Hide references");
                        super::widget_map::note(
                            ui.ctx(),
                            || format!("assistant-references:{}:hide", chat.id),
                            hide.rect,
                        );
                        if hide.clicked() {
                            commands.push(UiCommand::ClearReferences);
                        }
                    });
                }
                // Alt+Up and Alt+Down jump while the panel is in use.
                if ui.rect_contains_pointer(panel)
                    || ui.memory(|m| m.focused().is_some_and(|f| f == input_id(chat)))
                {
                    ui.input_mut(|i| {
                        if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp) {
                            scroll.jump = Some(Jump::Previous);
                        }
                        if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown) {
                            scroll.jump = Some(Jump::Next);
                        }
                    });
                }
                ui.add_space(SPACE_1);
                let draft = state.drafts.entry(chat.id.clone()).or_default();
                let options = mentions
                    .iter()
                    .find(|(tab, _)| *tab == chat.tab)
                    .map_or(&[][..], |(_, options)| options.as_slice());
                // The box to write in keeps the bottom; the conversation
                // scrolls in what is left above it.
                egui::Panel::bottom(egui::Id::new(("assistant_composer", &chat.id)))
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                        top: 6,
                        ..Default::default()
                    }))
                    .show(ui, |ui| {
                        queued_list(ui, chat, &mut state.queued_edits, references, commands);
                        input(
                            ui,
                            chat,
                            draft,
                            options,
                            paste_pressed,
                            references,
                            commands,
                        );
                    });
                let scroll = state.scroll.entry(chat.id.clone()).or_default();
                let land_on = scroll
                    .jump
                    .take()
                    .and_then(|jump| scroll.target(jump, chat.entries.len().saturating_sub(1)));
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let out = egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.set_max_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = SPACE_2;
                                let origin = ui.min_rect().top();
                                let mut user_tops = Vec::new();
                                // The last entries may still be growing.
                                let settled = chat.entries.len().saturating_sub(2);
                                for (index, entry) in chat.entries.iter().enumerate() {
                                    let force = index >= settled || land_on == Some(index);
                                    let rect = ui_kit::lazy::row(
                                        ui,
                                        ("entry", &chat.id, index),
                                        force,
                                        |ui| {
                                            draw_entry(
                                                ui, chat, index, entry, references, commands,
                                            );
                                        },
                                    )
                                    .rect;
                                    if matches!(entry, ChatEntry::User { .. }) {
                                        user_tops.push((index, rect.top() - origin));
                                    }
                                    if land_on == Some(index) {
                                        ui.scroll_to_rect(rect, Some(egui::Align::TOP));
                                    }
                                }
                                user_tops
                            });
                        scroll.user_tops = out.inner;
                        scroll.offset = out.state.offset.y;
                        scroll.at_bottom = out.state.offset.y + out.inner_rect.height()
                            >= out.content_size.y - 4.0;
                    });
            })
        });
    result
}

const CHAT_TAB_MIN: f32 = 80.0;
/// What the buttons after the chat tabs take: New chat, the history and
/// Rules.
const HEADER_BUTTONS: f32 = 110.0;
/// The most the history list takes before it scrolls.
const HISTORY_HEIGHT: f32 = 260.0;
const CHAT_TAB_MAX: f32 = 160.0;
const MIN_PANEL_WIDTH: f32 = 320.0;
const MAX_PANEL_WIDTH: f32 = 720.0;
/// What the panel always leaves the viewport.
const MIN_VIEWPORT_WIDTH: f32 = 360.0;
/// The most of a tool's output a chat shows.
const OUTPUT_SHOWN: usize = 4000;

/// Files dropped on the panel go with the chat's next prompt; while
/// files hover over it, it says so.
fn take_dropped_files(
    ui: &mut egui::Ui,
    panel: egui::Rect,
    chat: String,
    commands: &mut Vec<UiCommand>,
) {
    let (hovering, dropped, pointer) = ui.ctx().input(|i| {
        (
            !i.raw.hovered_files.is_empty(),
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect::<Vec<_>>(),
            i.pointer.latest_pos(),
        )
    });
    // Some systems give no pointer position during a drag from outside.
    let here = pointer.is_none_or(|p| panel.contains(p));
    if hovering && here {
        ui.painter().rect_stroke(
            panel.shrink(2.0),
            RADIUS_MD,
            egui::Stroke::new(2.0, ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    if !dropped.is_empty() && here {
        // Taken here, they are not the window's to open.
        ui.ctx().input_mut(|i| i.raw.dropped_files.clear());
        commands.push(UiCommand::AttachPaths {
            chat,
            paths: dropped,
        });
    }
}

fn tab_strip(
    ui: &mut egui::Ui,
    state: &mut AssistantState,
    chats: &[Chat],
    agents: &[String],
    commands: &mut Vec<UiCommand>,
    result: &mut AssistantResult,
) {
    // The same tabs as the open documents'.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // Room is left for New chat, the history and Rules after the tabs.
        let available = ui.available_width() - HEADER_BUTTONS;
        let width = (available / chats.len().max(1) as f32).clamp(CHAT_TAB_MIN, CHAT_TAB_MAX);
        let mut reorder = ui_kit::widgets::TabReorder::default();
        for chat in chats {
            let on = state.active.as_deref() == Some(chat.id.as_str());
            let tab = Tab::new(&chat.title, on)
                .width(width)
                .closable("Close the chat and its agent")
                .draggable()
                .show(ui);
            reorder.push(&tab);
            if tab.closed {
                commands.push(UiCommand::CloseChat(chat.id.clone()));
            } else if tab.selected {
                state.active = Some(chat.id.clone());
            }
            if tab.response.double_clicked() {
                state.renaming = Some((chat.id.clone(), chat.title.clone(), false));
            }
            tab.response.context_menu(|ui| {
                ui.set_min_width(180.0);
                if ui
                    .button(RichText::new("Rename…").font(sans(FONT_SM)))
                    .clicked()
                {
                    state.renaming = Some((chat.id.clone(), chat.title.clone(), false));
                    ui.close();
                }
                let can_ask = !chat.titling
                    && !matches!(chat.status, ChatStatus::Resting | ChatStatus::Failed(_))
                    && chat
                        .entries
                        .iter()
                        .any(|e| matches!(e, ChatEntry::User { .. } | ChatEntry::Agent { .. }));
                if ui
                    .add_enabled(
                        can_ask,
                        egui::Button::new(
                            RichText::new("New title from the agent").font(sans(FONT_SM)),
                        ),
                    )
                    .on_hover_text("The agent names the conversation so far, apart from it")
                    .clicked()
                {
                    commands.push(UiCommand::RetitleChat(chat.id.clone()));
                    ui.close();
                }
                if ui
                    .button(RichText::new("Close chat").font(sans(FONT_SM)))
                    .clicked()
                {
                    commands.push(UiCommand::CloseChat(chat.id.clone()));
                    ui.close();
                }
            });
            let hover = match chat.titling {
                true => format!("{} · naming the chat…", chat.agent),
                false => format!("{} · double click to rename", chat.agent),
            };
            tab.response.on_hover_text(hover);
        }
        if let Some((from, to)) = reorder.finish(ui) {
            commands.push(UiCommand::MoveChat {
                chat: chats[from].id.clone(),
                to,
            });
        }
        let plus = tab_plus(ui, TAB_BAR - 8.0).on_hover_text("New chat");
        if icon_button(ui, "history", "Past chats").clicked() {
            state.history = match state.history {
                Some(_) => None,
                None => {
                    commands.push(UiCommand::ShowChatHistory);
                    Some(HistoryView::default())
                }
            };
        }
        let rules = ui
            .add(egui::Button::new(RichText::new("Rules").font(sans(FONT_XS))).small())
            .on_hover_text("What agents keep to in this document");
        if rules.clicked() {
            state.rules_draft = match state.rules_draft {
                Some(_) => None,
                None => Some(String::new()),
            };
        }
        egui::Popup::menu(&plus).show(|ui| {
            ui.set_min_width(180.0);
            new_chat_items(ui, agents, commands, result);
        });
    });
}

/// The past chats the history shows for `query`: the document on
/// screen's, and every file's after them when `every_file`, each group
/// newest first. Every word of the query is in the title, the agent's name
/// or the file's.
fn shown_past<'a>(past: &'a [PastChat], query: &str, every_file: bool) -> Vec<&'a PastChat> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut shown: Vec<&PastChat> = past
        .iter()
        .filter(|p| p.here || every_file)
        .filter(|p| {
            let text = format!("{} {} {}", p.chat.title, p.chat.agent, file_name(p)).to_lowercase();
            words.iter().all(|w| text.contains(w.as_str()))
        })
        .collect();
    shown.sort_by(|a, b| b.here.cmp(&a.here).then(b.chat.used.cmp(&a.chat.used)));
    shown
}

/// The name of the file a past chat was kept with.
fn file_name(past: &PastChat) -> String {
    match &past.file {
        Some(file) => std::path::Path::new(file)
            .file_name()
            .map_or_else(|| file.clone(), |n| n.to_string_lossy().into_owned()),
        None => "Unsaved document".to_string(),
    }
}

/// The history of closed chats, under the tabs while it is open: a row
/// reopens its chat as a tab, its bin removes it for good, Escape puts the
/// list away.
fn history_list(
    ui: &mut egui::Ui,
    state: &mut AssistantState,
    past: &[PastChat],
    commands: &mut Vec<UiCommand>,
) {
    let Some(view) = state.history.as_mut() else {
        return;
    };
    // Escape is the rename field's while a chat is being renamed.
    let mut close = state.renaming.is_none()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let now = assistant::chat_store::now_ms();
    Card::new().padding(SPACE_2).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            overline(ui, "Past chats");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close |= icon_button(ui, "close", "Put the list away").clicked();
                toggle(ui, &mut view.every_file, "Every file's chats")
                    .on_hover_text("List the chats of every file, not only this one's");
                ui.label(RichText::new("All files").font(sans(FONT_XS)).color(TEXT2));
            });
        });
        ui.add_space(SPACE_1);
        filter_field(ui, &mut view.query, "Search past chats", |_| {});
        ui.add_space(SPACE_1);
        let shown = shown_past(past, &view.query, view.every_file);
        if shown.is_empty() {
            let why = if past.is_empty() {
                "No chats closed yet"
            } else {
                "No past chat matches"
            };
            ui.label(RichText::new(why).font(sans(FONT_SM)).color(TEXT3));
            return;
        }
        egui::ScrollArea::vertical()
            .max_height(HISTORY_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut group = None;
                for p in shown {
                    if view.every_file && group != Some(p.here) {
                        group = Some(p.here);
                        overline(ui, if p.here { "This file" } else { "Other files" });
                    }
                    let mut detail = vec![p.chat.agent.clone()];
                    if !p.here {
                        detail.insert(0, file_name(p));
                    }
                    if let Some(used) = p.chat.used {
                        detail.push(super::start_page::humanize_age(used, now));
                    }
                    let mut forget = false;
                    let row = list_row_with(
                        ui,
                        ("past_chat", &p.file, &p.chat.session),
                        RowLook::default(),
                        ("assistant", TEXT2),
                        &p.chat.title,
                        |ui| row_detail(ui, &detail.join(" · ")),
                        |ui| {
                            forget = icon_button(ui, "delete", "Remove from the history for good")
                                .clicked();
                        },
                    );
                    if forget {
                        commands.push(UiCommand::ForgetChat {
                            file: p.file.clone(),
                            session: p.chat.session.clone(),
                        });
                    } else if row.on_hover_text("Reopen the chat").clicked() {
                        commands.push(UiCommand::ReopenChat {
                            file: p.file.clone(),
                            session: p.chat.session.clone(),
                        });
                        close = true;
                    }
                }
            });
    });
    if close {
        state.history = None;
    }
}

/// The name of the chat being renamed, typed under the tabs: Enter keeps
/// it, Escape leaves the name as it was.
fn rename_row(
    ui: &mut egui::Ui,
    state: &mut AssistantState,
    chats: &[Chat],
    commands: &mut Vec<UiCommand>,
) {
    let Some((chat, draft, focused)) = state.renaming.as_mut() else {
        return;
    };
    if !chats.iter().any(|c| &c.id == chat) {
        state.renaming = None;
        return;
    }
    let id = egui::Id::new(("rename_chat", chat.as_str()));
    let mut done = None;
    let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        line,
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if ui
                .button(RichText::new("Cancel").font(sans(FONT_XS)))
                .clicked()
            {
                done = Some(false);
            }
            if ui
                .button(RichText::new("Rename").font(sans(FONT_XS)))
                .clicked()
            {
                done = Some(true);
            }
            let edit = ui.add(
                egui::TextEdit::singleline(draft)
                    .id(id)
                    .font(sans(FONT_SM))
                    .hint_text("The chat's name")
                    .desired_width(ui.available_width()),
            );
            if !*focused {
                edit.request_focus();
                *focused = true;
            }
            // The field lets go of Enter and Escape as it takes them: they
            // are spent here, not on the task panel's OK and Cancel.
            if edit.lost_focus() {
                ui.input_mut(|i| {
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                        done = Some(true);
                    } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                        done = Some(false);
                    }
                });
            }
        },
    );
    match done {
        Some(true) => {
            commands.push(UiCommand::RenameChat {
                chat: chat.clone(),
                title: draft.clone(),
            });
            state.renaming = None;
        }
        Some(false) => state.renaming = None,
        None => {}
    }
}

/// The rules of the document on screen, edited in place: they go with it
/// when it is saved, beside the ones in Preferences for every document.
fn rules_editor(
    ui: &mut egui::Ui,
    state: &mut AssistantState,
    document_name: &str,
    document_rules: &str,
    commands: &mut Vec<UiCommand>,
) {
    let Some(draft) = state.rules_draft.as_mut() else {
        return;
    };
    // Opened: start from what the document holds.
    if draft.is_empty() && !document_rules.is_empty() {
        draft.push_str(document_rules);
    }
    let mut close = false;
    Card::new().padding(8.0).show(ui, |ui| {
        ui.label(
            RichText::new(format!("Rules for {document_name}"))
                .font(sans_medium(FONT_SM))
                .color(TEXT1),
        );
        ui.label(
            RichText::new(
                "Agents working on this document keep to these, after the rules in \
                 Preferences › AI agents. They are saved with the document.",
            )
            .font(sans(FONT_XS))
            .color(TEXT3),
        );
        ui.add(
            egui::TextEdit::multiline(draft)
                .hint_text("The lid stays 2 mm thick.\nDo not change the mounting holes.")
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .font(mono(FONT_SM)),
        );
        ui.horizontal(|ui| {
            if ui
                .button(RichText::new("Save").font(sans(FONT_SM)))
                .clicked()
            {
                commands.push(UiCommand::SetDocumentAgentRules(draft.trim().to_string()));
                close = true;
            }
            if ui
                .button(RichText::new("Cancel").font(sans(FONT_SM)))
                .clicked()
            {
                close = true;
            }
        });
    });
    if close {
        state.rules_draft = None;
    }
}

fn new_chat_items(
    ui: &mut egui::Ui,
    agents: &[String],
    commands: &mut Vec<UiCommand>,
    result: &mut AssistantResult,
) {
    for (index, name) in agents.iter().enumerate() {
        if ui.button(RichText::new(name).font(sans(FONT_SM))).clicked() {
            commands.push(UiCommand::NewChat(index));
            ui.close();
        }
    }
    if !agents.is_empty() {
        ui.separator();
    }
    if ui
        .button(RichText::new("Set up agents…").font(sans(FONT_SM)))
        .clicked()
    {
        result.open_agent_settings = true;
        ui.close();
    }
}

fn empty(
    ui: &mut egui::Ui,
    agents: &[String],
    commands: &mut Vec<UiCommand>,
    result: &mut AssistantResult,
) {
    ui.add_space(SPACE_3);
    ui.label(
        RichText::new(
            "Chat with an AI agent that can read and change the document: it uses the \
             same commands scripts do, and every change it makes can be undone.",
        )
        .font(sans(FONT_SM))
        .color(TEXT2),
    );
    ui.add_space(SPACE_2);
    if agents.is_empty() {
        ui.label(
            RichText::new("No agent is set up yet.")
                .font(sans(FONT_SM))
                .color(TEXT3),
        );
        if primary_button(ui, "Set up an agent").clicked() {
            result.open_agent_settings = true;
        }
        return;
    }
    for (index, name) in agents.iter().enumerate() {
        if secondary_button(ui, &format!("Chat with {name}")).clicked() {
            commands.push(UiCommand::NewChat(index));
        }
    }
}

fn checkpoint(
    ui: &mut egui::Ui,
    point: &crate::contract::AssistantCheckpoint,
    commands: &mut Vec<UiCommand>,
) {
    ui.separator();
    for line in &point.summary {
        ui.label(line);
    }
    if let Some(why) = &point.conflict {
        ui.colored_label(WARNING, why);
    }
    ui.horizontal_wrapped(|ui| {
        for (compare, label) in [(false, "Revert changes"), (true, "Compare previous")] {
            if !compare && point.conflict.is_some() {
                continue;
            }
            let button = small_secondary_button(ui, label);
            super::widget_map::note(
                ui.ctx(),
                || {
                    format!(
                        "assistant-checkpoint:{}:{}",
                        point.id,
                        if compare { "compare" } else { "revert" }
                    )
                },
                button.rect,
            );
            if button.clicked() {
                commands.push(UiCommand::AgentCheckpoint {
                    id: point.id,
                    compare,
                });
            }
        }
    });
}

fn approval_card(
    ui: &mut egui::Ui,
    approval: &Approval,
    chats: &[Chat],
    commands: &mut Vec<UiCommand>,
) {
    let asker = approval
        .chat
        .as_ref()
        .and_then(|id| chats.iter().find(|c| &c.id == id))
        .map(|c| format!("{} ({})", c.title, c.agent))
        .unwrap_or_else(|| "An MCP client".to_string());
    Card::new().padding(10.0).show(ui, |ui| {
        ui.label(
            RichText::new(format!("{asker} asks to make a change"))
                .font(sans_medium(FONT_SM))
                .color(WARNING),
        );
        // What the agent says the change is for, above what it runs.
        if let Some(description) = approval
            .request
            .args
            .get("description")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            ui.label(RichText::new(description).font(sans(FONT_SM)).color(TEXT1));
        }
        egui::ScrollArea::vertical()
            .id_salt("request")
            .max_height(140.0)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&approval.summary)
                            .font(mono(FONT_XS))
                            .color(TEXT1),
                    )
                    .selectable(true)
                    .wrap(),
                );
            });
        use assistant::Review;
        let id = approval.id;
        let button = |ui: &mut egui::Ui, label: &str, action: &str, primary: bool| {
            let response = if primary {
                primary_button(ui, label)
            } else {
                secondary_button(ui, label)
            };
            super::widget_map::note(
                ui.ctx(),
                || format!("proposal:{action}:{id}"),
                response.rect,
            );
            response.clicked()
        };
        match &approval.review {
            Review::Ready(rows) | Review::Incomplete(rows) => {
                ui.label("Ghost: green added · red removed · gray shared");
                egui::ScrollArea::vertical()
                    .id_salt("changes")
                    .max_height(190.)
                    .show(ui, |ui| {
                        for row in rows {
                            ui.label(row);
                        }
                    });
            }
            Review::Stale(why) => {
                ui.colored_label(WARNING, why);
            }
            Review::Unavailable(why) => {
                ui.colored_label(WARNING, format!("No preview: {why}"));
            }
            Review::Working => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Rebuilding a private copy…");
                });
            }
            Review::Uninspected => {}
        }
        ui.horizontal_wrapped(|ui| {
            if !matches!(approval.review, Review::Ready(_) | Review::Working)
                && button(ui, "Inspect changes", "inspect", true)
            {
                commands.push(UiCommand::InspectProposal(id));
            }
            let label = match approval.review {
                Review::Ready(_) => Some("Apply"),
                Review::Uninspected => Some("Allow"),
                Review::Unavailable(_) | Review::Incomplete(_) => Some("Allow without preview"),
                _ => None,
            };
            if let Some(label) = label
                && button(
                    ui,
                    label,
                    "apply",
                    matches!(approval.review, Review::Ready(_)),
                )
            {
                commands.push(UiCommand::SettleApproval { id, allow: true });
            }
            if button(ui, "Reject", "reject", false) {
                commands.push(UiCommand::SettleApproval { id, allow: false });
            }
            if !approval.always_ask
                && matches!(approval.review, Review::Uninspected)
                && let Some(chat) = &approval.chat
                && small_secondary_button(ui, "Allow all in this chat")
                    .on_hover_text("Turn off Ask before changes for this chat")
                    .clicked()
            {
                commands.push(UiCommand::SetChatAsk {
                    chat: chat.clone(),
                    ask: false,
                });
            }
        });
    });
    ui.add_space(SPACE_2);
}

fn chat_header(
    ui: &mut egui::Ui,
    chat: &Chat,
    scroll: &mut ChatScroll,
    commands: &mut Vec<UiCommand>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&chat.agent)
                .font(sans_medium(FONT_SM))
                .color(TEXT1),
        );
        let (text, color) = match &chat.status {
            ChatStatus::Resting => ("earlier chat", TEXT3),
            ChatStatus::Starting => ("starting", TEXT3),
            ChatStatus::Ready => ("ready", SUCCESS),
            ChatStatus::Busy => ("working", ACCENT),
            ChatStatus::Failed(_) => ("stopped", DANGER),
        };
        ui.label(RichText::new(text).font(sans(FONT_XS)).color(color));
        let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let mut ask = chat.ask;
                if ui
                    .checkbox(
                        &mut ask,
                        RichText::new("Ask before changes").font(sans(FONT_XS)),
                    )
                    .on_hover_text("Hold each change the agent makes for your OK")
                    .changed()
                {
                    commands.push(UiCommand::SetChatAsk {
                        chat: chat.id.clone(),
                        ask,
                    });
                }
                if !scroll.at_bottom
                    && icon_button(ui, "chevrons-down", "Jump to the latest").clicked()
                {
                    scroll.jump = Some(Jump::Latest);
                }
                if scroll.target(Jump::Next, 0).is_some()
                    && icon_button(ui, "chevron-down", "Your next message (Alt+Down)").clicked()
                {
                    scroll.jump = Some(Jump::Next);
                }
                if scroll.target(Jump::Previous, 0).is_some()
                    && icon_button(ui, "chevron-up", "Your previous message (Alt+Up)").clicked()
                {
                    scroll.jump = Some(Jump::Previous);
                }
            },
        );
    });
    if let ChatStatus::Failed(why) = &chat.status {
        ui.add(
            egui::Label::new(RichText::new(why).font(mono(FONT_XS)).color(DANGER))
                .selectable(true)
                .wrap(),
        );
    }
}

fn draw_entry(
    ui: &mut egui::Ui,
    chat: &Chat,
    index: usize,
    entry: &ChatEntry,
    references: Option<&ReferenceView>,
    commands: &mut Vec<UiCommand>,
) {
    match entry {
        ChatEntry::User {
            text,
            attachments,
            mentions,
        } => {
            let rect = egui::Frame::new()
                .fill(BG3)
                .corner_radius(RADIUS_MD as u8)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !text.is_empty() {
                        ui.add(
                            egui::Label::new(with_chips(text, &tokens_of(mentions), TEXT1))
                                .selectable(true)
                                .wrap(),
                        );
                    }
                    reference_chips(
                        ui,
                        &chat.id,
                        &format!("entry:{index}"),
                        text,
                        mentions,
                        references,
                        commands,
                    );
                    if !attachments.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for name in attachments {
                                chip(ui, name);
                            }
                        });
                    }
                })
                .response
                .rect;
            copy_on_hover(ui, rect, text, BG3);
        }
        ChatEntry::Agent {
            text,
            thought: false,
        } => {
            let rect = ui
                .scope(|ui| {
                    markdown::show(
                        ui,
                        egui::Id::new(("chat_message", &chat.id, index)),
                        text,
                        markdown::Style::default(),
                    )
                })
                .response
                .rect;
            copy_on_hover(ui, rect, text, BG1);
        }
        ChatEntry::Agent {
            text,
            thought: true,
        } => {
            egui::CollapsingHeader::new(RichText::new("Thinking").font(sans(FONT_XS)).color(TEXT3))
                .id_salt((&chat.id, index))
                .show(ui, |ui| {
                    markdown::show(
                        ui,
                        egui::Id::new(("chat_thought", &chat.id, index)),
                        text,
                        markdown::Style {
                            size: FONT_XS,
                            color: TEXT3,
                        },
                    );
                });
        }
        ChatEntry::Tool {
            title,
            status,
            output,
            label,
            ..
        } => {
            let (mark, color) = match status.as_str() {
                "completed" => ("✓", SUCCESS),
                "failed" => ("×", DANGER),
                _ => ("…", TEXT3),
            };
            // One of printCAD's own tools says what it does, in words;
            // another's title can be a whole command line. Either is cut
            // to the panel's width; the hover shows the agent's title.
            let header = match label {
                Some(label) => egui::Label::new(
                    RichText::new(format!("{mark} {label}"))
                        .font(sans(FONT_XS))
                        .color(color),
                ),
                None => egui::Label::new(
                    RichText::new(format!("{mark} {title}"))
                        .font(mono(FONT_XS))
                        .color(color),
                ),
            }
            .truncate();
            match output {
                Some(output) => {
                    let id = ui.make_persistent_id((&chat.id, index));
                    egui::collapsing_header::CollapsingState::load_with_default_open(
                        ui.ctx(),
                        id,
                        false,
                    )
                    .show_header(ui, |ui| ui.add(header).on_hover_text(title))
                    .body(|ui| {
                        let shown = match output.char_indices().nth(OUTPUT_SHOWN) {
                            Some((cut, _)) => format!("{}\n…", &output[..cut]),
                            None => output.clone(),
                        };
                        ui.add(
                            egui::Label::new(RichText::new(shown).font(mono(FONT_XS)).color(TEXT2))
                                .selectable(true)
                                .wrap(),
                        );
                    });
                }
                None => {
                    ui.add(header).on_hover_text(title);
                }
            }
        }
        ChatEntry::Plan(entries) => {
            Card::new().padding(8.0).show(ui, |ui| {
                ui.label(
                    RichText::new("Plan")
                        .font(sans_medium(FONT_XS))
                        .color(TEXT2),
                );
                for step in entries {
                    let (mark, color) = match step.status.as_str() {
                        "completed" => ("✓", SUCCESS),
                        "in_progress" => ("•", ACCENT),
                        _ => ("–", TEXT3),
                    };
                    ui.label(
                        RichText::new(format!("{mark} {}", step.content))
                            .font(sans(FONT_XS))
                            .color(color),
                    );
                }
            });
        }
        ChatEntry::Permission {
            title,
            options,
            answer,
            ..
        } => {
            Card::new().padding(10.0).show(ui, |ui| {
                ui.label(
                    RichText::new(format!("The agent asks: {title}"))
                        .font(sans_medium(FONT_SM))
                        .color(WARNING),
                );
                match answer {
                    Some(chosen) => {
                        let name = options
                            .iter()
                            .find(|o| &o.id == chosen)
                            .map(|o| o.name.as_str())
                            .unwrap_or("Refused");
                        ui.label(RichText::new(name).font(sans(FONT_XS)).color(TEXT3));
                    }
                    None => {
                        ui.horizontal_wrapped(|ui| {
                            for option in options {
                                let clicked = if option.kind.starts_with("allow") {
                                    primary_button(ui, &option.name).clicked()
                                } else {
                                    secondary_button(ui, &option.name).clicked()
                                };
                                if clicked {
                                    commands.push(UiCommand::AnswerPermission {
                                        chat: chat.id.clone(),
                                        entry: index,
                                        option: Some(option.id.clone()),
                                    });
                                }
                            }
                        });
                    }
                }
            });
        }
        ChatEntry::Note(text) => {
            ui.label(
                RichText::new(text)
                    .font(sans(FONT_XS))
                    .color(TEXT3)
                    .italics(),
            );
        }
    }
}

/// A copy button at the top right of a message, while the pointer is over
/// it; `fill` matches what it sits on so the text under it does not show
/// through.
fn copy_on_hover(ui: &mut egui::Ui, rect: egui::Rect, text: &str, fill: egui::Color32) {
    if text.is_empty() || !ui.rect_contains_pointer(rect) {
        return;
    }
    let size = egui::vec2(20.0, 20.0);
    let top = rect.top().max(ui.clip_rect().top());
    let spot = egui::Rect::from_min_size(egui::pos2(rect.right() - size.x, top), size);
    ui.painter().rect_filled(spot, RADIUS_SM as u8, fill);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(spot));
    if icon_button(&mut child, "copy", "Copy the message").clicked() {
        ui.ctx().copy_text(text.to_string());
    }
}

fn input_id(chat: &Chat) -> egui::Id {
    egui::Id::new(("assistant_input", &chat.id))
}

/// The messages waiting for the agent's turn to end, above the box to
/// write in, in the order they go. Each card drags by its handle (or
/// moves with its arrows) to another place, opens in an editor where it
/// stands, goes now (Steer, stopping the agent's turn for it) or is
/// dropped. After Stop they wait for the user to let them go.
fn queued_list(
    ui: &mut egui::Ui,
    chat: &Chat,
    edits: &mut std::collections::HashMap<(String, u64), QueuedEdit>,
    references: Option<&ReferenceView>,
    commands: &mut Vec<UiCommand>,
) {
    // An editor whose message went, or was closed elsewhere, is let go.
    edits.retain(|(id, queued), _| {
        *id != chat.id || chat.queued.iter().any(|q| q.id == *queued && q.editing)
    });
    if chat.queued.is_empty() {
        return;
    }
    if chat.held {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Held after Stop")
                    .font(sans(FONT_XS))
                    .color(TEXT3),
            );
            if small_secondary_button(ui, "Send them")
                .on_hover_text("Send the queued messages, one per turn")
                .clicked()
            {
                commands.push(UiCommand::ResumeChatQueue(chat.id.clone()));
            }
        });
    }
    let last = chat.queued.len() - 1;
    for (at, queued) in chat.queued.iter().enumerate() {
        let key = (chat.id.clone(), queued.id);
        if queued.editing {
            edits.entry(key.clone()).or_insert_with(|| QueuedEdit {
                text: queued.text.clone(),
                ..Default::default()
            });
        }
        let card = egui::Frame::new()
            .fill(BG2)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .corner_radius(RADIUS_MD as u8)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    drag_handle(ui, chat, at, queued.id);
                    let label = match (at, queued.editing) {
                        (0, true) if !chat.held => "Next, waits for this edit",
                        (_, true) => "Editing",
                        (0, false) if !chat.held => "Next",
                        _ => "Queued",
                    };
                    ui.label(RichText::new(label).font(sans_medium(FONT_XS)).color(TEXT3));
                    if !queued.attachments.is_empty() && !queued.editing {
                        let n = queued.attachments.len();
                        ui.label(
                            RichText::new(match n {
                                1 => "1 attachment".to_string(),
                                n => format!("{n} attachments"),
                            })
                            .font(sans(FONT_XS))
                            .color(TEXT3),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        queued_actions(ui, chat, queued, at, last, edits, commands);
                    });
                });
                match edits.get_mut(&key) {
                    Some(edit) if queued.editing => {
                        queued_editor(ui, chat, queued, edit, references, commands);
                    }
                    _ => {
                        ui.add(
                            egui::Label::new(with_chips(
                                &queued_preview(&queued.text),
                                &tokens_of(&queued.mentions),
                                TEXT2,
                            ))
                            .wrap(),
                        );
                        reference_chips(
                            ui,
                            &chat.id,
                            &format!("queued:{}", queued.id),
                            &queued.text,
                            &queued.mentions,
                            references,
                            commands,
                        );
                    }
                }
            });
        drop_on_card(ui, chat, at, &card.response, commands);
        ui.add_space(SPACE_1);
    }
}

/// What a queued message's card can do, right to left: drop it, move it
/// down and up, open it in the editor and send it ahead of the rest;
/// while it is open, Cancel and Save instead.
fn queued_actions(
    ui: &mut egui::Ui,
    chat: &Chat,
    queued: &assistant::Queued,
    at: usize,
    last: usize,
    edits: &std::collections::HashMap<(String, u64), QueuedEdit>,
    commands: &mut Vec<UiCommand>,
) {
    let key = (chat.id.clone(), queued.id);
    let (chat_id, id) = (chat.id.clone(), queued.id);
    if icon_button(ui, "close", "Remove it from the queue").clicked() {
        commands.push(UiCommand::UnqueueChat {
            chat: chat_id.clone(),
            queued: id,
        });
    }
    let mut move_to = |ui: &mut egui::Ui, icon: &str, hint: &str, to: Option<usize>| {
        let response = ui.add_enabled_ui(to.is_some(), |ui| icon_button(ui, icon, hint));
        if let Some(to) = to
            && response.inner.clicked()
        {
            commands.push(UiCommand::MoveQueued {
                chat: chat_id.clone(),
                queued: id,
                to,
            });
        }
    };
    move_to(
        ui,
        "chevron-down",
        "Move it down",
        (at < last).then_some(at + 1),
    );
    move_to(ui, "chevron-up", "Move it up", at.checked_sub(1));
    let text = |label: &str| egui::Button::new(RichText::new(label).font(sans(FONT_XS)));
    if let Some(edit) = edits.get(&key)
        && queued.editing
    {
        if ui.add(text("Cancel")).on_hover_text("Esc").clicked() {
            commands.push(UiCommand::EditQueued {
                chat: chat_id.clone(),
                queued: id,
                editing: false,
            });
        }
        if ui.add(text("Save")).on_hover_text("Enter").clicked() {
            commands.push(UiCommand::SaveQueued {
                chat: chat_id.clone(),
                queued: id,
                text: edit.text.clone(),
                removed: edit.removed.clone(),
            });
        }
        return;
    }
    if ui
        .add(text("Edit").frame(false))
        .on_hover_text("Edit it here; it keeps its place")
        .clicked()
    {
        commands.push(UiCommand::EditQueued {
            chat: chat_id.clone(),
            queued: id,
            editing: true,
        });
    }
    let hint = match chat.status {
        ChatStatus::Busy => "Send it now: the agent's turn stops for it, the rest go on after it",
        _ => "Send it now, ahead of the rest",
    };
    if ui
        .add(text("Steer").frame(false))
        .on_hover_text(hint)
        .clicked()
    {
        commands.push(UiCommand::SteerChat {
            chat: chat_id,
            queued: id,
        });
    }
}

/// A queued message open in its card: the attachments to take off and the
/// text, its mentions as chips. Enter keeps the edit, Shift+Enter starts a
/// new line and Esc leaves it as it was.
fn queued_editor(
    ui: &mut egui::Ui,
    chat: &Chat,
    queued: &assistant::Queued,
    edit: &mut QueuedEdit,
    references: Option<&ReferenceView>,
    commands: &mut Vec<UiCommand>,
) {
    let id = egui::Id::new(("assistant_queued", &chat.id, queued.id));
    if !queued.attachments.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (index, attachment) in queued.attachments.iter().enumerate() {
                if !edit.removed.contains(&index) && chip(ui, &attachment.name()).clicked() {
                    edit.removed.push(index);
                }
            }
        });
    }
    let tokens = tokens_of(&queued.mentions);
    let mut save = false;
    if ui.memory(|m| m.has_focus(id)) {
        remove_whole_token(ui, id, &mut edit.text, &tokens);
        ui.input_mut(|i| {
            i.events.retain(|e| match e {
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none() => {
                    save = true;
                    false
                }
                _ => true,
            });
        });
    }
    let mut chips = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
        let mut job = with_chips(text.as_str(), &tokens, TEXT1);
        job.wrap.max_width = wrap;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let response = ui.add(
        egui::TextEdit::multiline(&mut edit.text)
            .id(id)
            .font(sans(FONT_SM))
            .layouter(&mut chips)
            .desired_rows(2)
            .desired_width(ui.available_width()),
    );
    reference_chips(
        ui,
        &chat.id,
        &format!("queued:{}", queued.id),
        &edit.text,
        &queued.mentions,
        references,
        commands,
    );
    if !edit.focused {
        edit.focused = true;
        response.request_focus();
    }
    // Esc takes the keyboard away before the editor sees it.
    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        commands.push(UiCommand::EditQueued {
            chat: chat.id.clone(),
            queued: queued.id,
            editing: false,
        });
    } else if save {
        commands.push(UiCommand::SaveQueued {
            chat: chat.id.clone(),
            queued: queued.id,
            text: edit.text.clone(),
            removed: edit.removed.clone(),
        });
    }
}

/// A queued message dragged by its card's handle.
#[derive(Clone, Copy)]
struct DraggedQueued {
    chat_tab: egui::Id,
    queued: u64,
    from: usize,
}

/// The handle a queued message's card drags by.
fn drag_handle(ui: &mut egui::Ui, chat: &Chat, from: usize, queued: u64) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(14.0, 20.0), egui::Sense::drag());
    let response = response.on_hover_cursor(egui::CursorIcon::Grab);
    let lit = response.hovered() || response.dragged();
    if let Some(image) = ui_kit::icon::image(
        ui.ctx(),
        "drag-handle",
        14.0,
        if lit { TEXT1 } else { TEXT3 },
    ) {
        image.paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0)),
        );
    }
    if response.drag_started() {
        response.dnd_set_drag_payload(DraggedQueued {
            chat_tab: egui::Id::new(&chat.id),
            queued,
            from,
        });
    }
    if response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
}

/// While a queued message is dragged over card `at`, a line shows where
/// it goes (above the card's middle, before it; below, after it), and the
/// drop moves it there.
fn drop_on_card(
    ui: &egui::Ui,
    chat: &Chat,
    at: usize,
    card: &egui::Response,
    commands: &mut Vec<UiCommand>,
) {
    let Some(dragged) = card.dnd_hover_payload::<DraggedQueued>() else {
        return;
    };
    if dragged.chat_tab != egui::Id::new(&chat.id) {
        return;
    }
    let rect = card.rect;
    let before = ui
        .ctx()
        .pointer_hover_pos()
        .is_some_and(|p| p.y < rect.center().y);
    let slot = if before { at } else { at + 1 };
    let to = queued_drop_place(dragged.from, slot);
    if to != dragged.from {
        let y = if before {
            rect.top() - SPACE_1 / 2.0
        } else {
            rect.bottom() + SPACE_1 / 2.0
        };
        ui.painter().hline(
            rect.left()..=rect.right(),
            y,
            egui::Stroke::new(2.0, ACCENT),
        );
    }
    if let Some(dragged) = card.dnd_release_payload::<DraggedQueued>()
        && to != dragged.from
    {
        commands.push(UiCommand::MoveQueued {
            chat: chat.id.clone(),
            queued: dragged.queued,
            to,
        });
    }
}

/// The place a queued message dragged from `from` takes when dropped in
/// the gap before card `slot` (the count of cards for after the last).
fn queued_drop_place(from: usize, slot: usize) -> usize {
    if slot > from { slot - 1 } else { slot }
}

/// A queued message as its card shows it: the first few lines.
fn queued_preview(text: &str) -> String {
    const LINES: usize = 3;
    let lines: Vec<&str> = text.trim().lines().collect();
    match lines.len() > LINES {
        true => format!("{}…", lines[..LINES].join("\n")),
        false => lines.join("\n"),
    }
}

/// The box to write in, and under it the bar with the agent's session
/// options (permission mode, model, effort ...), its working spinner and
/// Send, or Stop while it works.
fn input(
    ui: &mut egui::Ui,
    chat: &Chat,
    draft: &mut String,
    options: &[MentionOption],
    paste_pressed: bool,
    references: Option<&ReferenceView>,
    commands: &mut Vec<UiCommand>,
) {
    // A resting chat takes a message too: sending wakes it.
    let open = matches!(
        chat.status,
        ChatStatus::Ready | ChatStatus::Busy | ChatStatus::Resting
    );
    let busy = chat.status == ChatStatus::Busy;
    let sendable = !draft.trim().is_empty() || !chat.attachments.is_empty();
    let id = input_id(chat);
    let mut send = false;
    // The `@` list has the keys while it shows, before the box's own.
    let tokens = tokens_of(&chat.mentions);
    let offered = offered_mentions(&tokens, options);
    let listed: Vec<Candidate> = offered.iter().map(|(c, _)| c.clone()).collect();
    let find = |text: &str, cursor: usize| {
        let range = mention_word(text, cursor)?;
        if tokens.contains(&&text[range.clone()]) {
            return None;
        }
        let shown = ranked_mentions(&text[range.start + 1..cursor], &listed);
        Some((range, shown))
    };
    let completion = Completion::begin(
        ui,
        id,
        draft,
        Completer {
            find: &find,
            after: " ",
            above: true,
        },
    );
    if open && !completion.open && ui.memory(|m| m.has_focus(id)) {
        remove_whole_token(ui, id, draft, &tokens);
    }
    // Up in an empty box brings back the last message sent, to edit.
    if open && draft.is_empty() && ui.memory(|m| m.has_focus(id)) {
        let last = chat.entries.iter().rev().find_map(|e| match e {
            ChatEntry::User { text, .. } if !text.is_empty() => Some(text),
            _ => None,
        });
        if let Some(last) = last
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp))
        {
            draft.clone_from(last);
            if let Some(mut edit) = egui::TextEdit::load_state(ui.ctx(), id) {
                let end = egui::text::CCursor::new(draft.chars().count());
                edit.cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
                edit.store(ui.ctx(), id);
            }
        }
    }
    if open && ui.memory(|m| m.has_focus(id)) {
        let mut pasted_files = Vec::new();
        let mut pasted_text = false;
        send = ui.input_mut(|i| {
            let mut hit = false;
            i.events.retain(|e| match e {
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.is_none() => {
                    hit = true;
                    false
                }
                // Files copied in a file manager paste as their paths.
                egui::Event::Paste(text) => {
                    pasted_text = true;
                    match pasted_paths(text) {
                        Some(paths) => {
                            pasted_files.extend(paths);
                            false
                        }
                        None => true,
                    }
                }
                _ => true,
            });
            hit
        });
        if !pasted_files.is_empty() {
            commands.push(UiCommand::AttachPaths {
                chat: chat.id.clone(),
                paths: pasted_files,
            });
        }
        // A clipboard holding a picture and no text pastes nothing as
        // text: the picture goes with the message.
        if paste_pressed && !pasted_text {
            commands.push(UiCommand::AttachClipboard(chat.id.clone()));
        }
    }
    egui::Frame::new()
        .fill(BG2)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .corner_radius(RADIUS_MD as u8)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                if !chat.attachments.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (index, attachment) in chat.attachments.iter().enumerate() {
                            if chip(ui, &attachment.name()).clicked() {
                                commands.push(UiCommand::Detach {
                                    chat: chat.id.clone(),
                                    index,
                                });
                            }
                        }
                    });
                }
                let hint = match chat.status {
                    ChatStatus::Starting => "The agent is starting…",
                    ChatStatus::Resting => "Continue this chat (Enter sends)",
                    ChatStatus::Failed(_) => "The chat has stopped",
                    ChatStatus::Busy => {
                        "Write the next message (Enter queues it for when the agent is done)"
                    }
                    _ => "Ask the agent (Enter sends, Shift+Enter for a new line)",
                };
                let mut chips = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                    let mut job = with_chips(text.as_str(), &tokens, TEXT1);
                    job.wrap.max_width = wrap;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let response = ui.add_enabled(
                    open,
                    egui::TextEdit::multiline(draft)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .font(sans(FONT_SM))
                        .layouter(&mut chips)
                        .desired_rows(2)
                        .desired_width(ui.available_width())
                        .hint_text(hint),
                );
                let done = completion.finish(ui, response, draft);
                if let Some(taken) = done.taken
                    && let Some((_, option)) = offered.iter().find(|(c, _)| c.text == taken.text)
                {
                    commands.push(UiCommand::AddMention {
                        chat: chat.id.clone(),
                        option: option.clone(),
                    });
                }
                reference_chips(
                    ui,
                    &chat.id,
                    "draft",
                    draft,
                    &chat.mentions,
                    references,
                    commands,
                );
                ui.horizontal(|ui| {
                    attach_menu(ui, chat, open, commands);
                    // Send (or Stop) keeps the right end; the options take
                    // the rest, on more lines when it is narrow.
                    let line = ui.spacing().interact_size.y;
                    let end = 52.0;
                    let rest = (ui.available_width() - end).max(0.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(rest, line),
                        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                        |ui| {
                            if busy {
                                ui.add(egui::Spinner::new().size(12.0).color(TEXT3));
                            }
                            for option in ordered(&chat.options) {
                                option_control(ui, chat, option, commands);
                            }
                        },
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), line),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if busy {
                                if stop_button(ui).on_hover_text("Stop the agent").clicked() {
                                    commands.push(UiCommand::CancelChat(chat.id.clone()));
                                }
                            } else if ui
                                .add_enabled(
                                    open && sendable,
                                    egui::Button::new(RichText::new("Send").font(sans(FONT_XS))),
                                )
                                .clicked()
                            {
                                send = true;
                            }
                        },
                    );
                });
            });
        });
    if send && sendable {
        commands.push(UiCommand::SendChat {
            chat: chat.id.clone(),
            text: std::mem::take(draft),
        });
    }
}

/// Number geometry in message order without changing the editable or copied text.
fn reference_chips(
    ui: &mut egui::Ui,
    chat: &str,
    message: &str,
    text: &str,
    mentions: &[Mention],
    references: Option<&ReferenceView>,
    commands: &mut Vec<UiCommand>,
) {
    let geometry = geometry_in_text(text, mentions);
    if geometry.is_empty() {
        return;
    }
    let shown = references.filter(|view| {
        view.chat == chat
            && view.mentions.len() == geometry.len()
            && view.mentions.iter().zip(&geometry).all(|(a, b)| a == *b)
    });
    ui.push_id(("assistant_references", chat, message), |ui| {
        ui.horizontal_wrapped(|ui| {
            for (focus, mention) in geometry.iter().enumerate() {
                let active = shown.is_some_and(|view| view.focus == focus);
                let lost = shown.is_some_and(|view| view.lost.get(focus).copied().unwrap_or(true));
                let status = match (lost, active) {
                    (true, true) => " · lost · active",
                    (true, false) => " · lost",
                    (false, true) => " · active",
                    (false, false) => "",
                };
                let [r, g, b] = reference_color(focus);
                let color = egui::Color32::from_rgb(
                    (r * 255.0).round() as u8,
                    (g * 255.0).round() as u8,
                    (b * 255.0).round() as u8,
                );
                let response = ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!("{} {}{status}", focus + 1, mention.token))
                                .font(sans(FONT_XS))
                                .color(color),
                        )
                        .selected(active),
                    )
                    .on_hover_text(if lost {
                        "Reference lost; the original geometry cannot be identified"
                    } else {
                        "Show this message's geometry references; emphasize this number"
                    });
                super::widget_map::note(
                    ui.ctx(),
                    || format!("assistant-reference:{chat}:{message}:{}", focus + 1),
                    response.rect,
                );
                if response.clicked() {
                    commands.push(UiCommand::ShowReferences {
                        chat: chat.to_string(),
                        mentions: geometry.iter().map(|mention| (*mention).clone()).collect(),
                        focus,
                    });
                }
            }
        });
    });
}

/// The tokens of `mentions`, as text.
fn tokens_of(mentions: &[Mention]) -> Vec<&str> {
    mentions.iter().map(|m| m.token.as_str()).collect()
}

/// `text` laid out with each of `tokens` in it drawn as a chip.
fn with_chips(text: &str, tokens: &[&str], color: egui::Color32) -> egui::text::LayoutJob {
    let plain = egui::TextFormat {
        font_id: sans(FONT_SM),
        color,
        ..Default::default()
    };
    let chip = egui::TextFormat {
        color: ACCENT,
        background: ACCENT_DIM,
        ..plain.clone()
    };
    let mut job = egui::text::LayoutJob::default();
    let mut at = 0;
    for (range, _) in find_tokens(text, tokens) {
        job.append(&text[at..range.start], 0.0, plain.clone());
        job.append(&text[range.clone()], 0.0, chip.clone());
        at = range.end;
    }
    job.append(&text[at..], 0.0, plain);
    job
}

/// The `@` word at byte `cursor` of `text`, `@` and all, to the end of
/// the word: an `@` at the start of a word with no space between it and
/// the cursor.
fn mention_word(text: &str, cursor: usize) -> Option<std::ops::Range<usize>> {
    let cursor = cursor.min(text.len());
    let start = text[..cursor].rfind(|c: char| c.is_whitespace() || c == '@')?;
    if !text[start..].starts_with('@') {
        return None;
    }
    let opens = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || c == '(');
    let end = text[cursor..]
        .find(char::is_whitespace)
        .map_or(text.len(), |n| cursor + n);
    opens.then_some(start..end)
}

/// What the `@` list offers, each with the token it puts in: a mention
/// taken anew each time (the selection) numbered past the ones `taken`.
fn offered_mentions(taken: &[&str], options: &[MentionOption]) -> Vec<(Candidate, MentionOption)> {
    options
        .iter()
        .map(|option| {
            let mut token = option.token.clone();
            if option.source.taken_anew() {
                let mut n = 1;
                while taken.contains(&token.as_str()) {
                    n += 1;
                    token = format!("{}-{n}", option.token);
                }
            }
            let candidate = Candidate {
                text: token.clone(),
                detail: option.detail.clone(),
            };
            (
                candidate,
                MentionOption {
                    token,
                    ..option.clone()
                },
            )
        })
        .collect()
}

/// The most entries the `@` list shows.
const MENTIONS_SHOWN: usize = 8;

/// The entries most like `word` (typed after the `@`), as the list shows
/// them; all of them, in order, for no word.
fn ranked_mentions(word: &str, listed: &[Candidate]) -> Vec<Candidate> {
    let bare: Vec<Candidate> = listed
        .iter()
        .map(|c| Candidate {
            text: c.text.trim_start_matches('@').to_string(),
            detail: c.detail.clone(),
        })
        .collect();
    nearest(word, &bare, MENTIONS_SHOWN)
        .into_iter()
        .map(|c| Candidate {
            text: format!("@{}", c.text),
            ..c
        })
        .collect()
}

/// Backspace just after a mention's token, or Delete just before it,
/// takes the whole token away.
fn remove_whole_token(ui: &mut egui::Ui, id: egui::Id, text: &mut String, tokens: &[&str]) {
    let collapsed = egui::TextEdit::load_state(ui.ctx(), id)
        .and_then(|s| s.cursor.char_range())
        .is_some_and(|r| r.primary == r.secondary);
    if !collapsed {
        return;
    }
    let cursor = cursor_of(ui, id, text);
    let found = find_tokens(text, tokens);
    let none = egui::Modifiers::NONE;
    let hit = ui.input_mut(|i| {
        let back = found.iter().find(|(r, _)| r.end == cursor);
        let ahead = found.iter().find(|(r, _)| r.start == cursor);
        match (back, ahead) {
            (Some((r, _)), _) if i.consume_key(none, egui::Key::Backspace) => Some(r.clone()),
            (_, Some((r, _))) if i.consume_key(none, egui::Key::Delete) => Some(r.clone()),
            _ => None,
        }
    });
    if let Some(range) = hit {
        text.replace_range(range.clone(), "");
        place_cursor(ui, id, text, range.start);
    }
}

/// The files a paste names, when every line of it is a `file://` URI or
/// the absolute path of a file that exists; `None` for any other text.
fn pasted_paths(text: &str) -> Option<Vec<std::path::PathBuf>> {
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let path = match line.strip_prefix("file://") {
            Some(uri) => std::path::PathBuf::from(percent_decoded(uri)?),
            None => std::path::PathBuf::from(line),
        };
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        paths.push(path);
    }
    (!paths.is_empty()).then_some(paths)
}

fn percent_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The "+" menu: files, or a picture of the view, to go with the next
/// prompt.
fn attach_menu(ui: &mut egui::Ui, chat: &Chat, open: bool, commands: &mut Vec<UiCommand>) {
    let plus = match ui_kit::icon::image(ui.ctx(), "plus", 14.0, TEXT2) {
        Some(icon) => egui::containers::menu::MenuButton::new(icon),
        None => egui::containers::menu::MenuButton::new(RichText::new("+").font(sans(FONT_SM))),
    };
    ui.add_enabled_ui(open, |ui| {
        plus.ui(ui, |ui| {
            ui.set_min_width(200.0);
            if ui
                .button(RichText::new("Files…").font(sans(FONT_SM)))
                .on_hover_text("Pictures go as pictures, small text files with their text, other files as a path the agent can open")
                .clicked()
            {
                commands.push(UiCommand::AttachFiles(chat.id.clone()));
                ui.close();
            }
            if ui
                .button(RichText::new("Picture of the view").font(sans(FONT_SM)))
                .clicked()
            {
                commands.push(UiCommand::AttachView(chat.id.clone()));
                ui.close();
            }
            if ui
                .button(RichText::new("Picture from the clipboard").font(sans(FONT_SM)))
                .on_hover_text("Ctrl+V in the message box does the same")
                .clicked()
            {
                commands.push(UiCommand::AttachClipboard(chat.id.clone()));
                ui.close();
            }
        })
        .0
        .on_hover_text(
            "Attach files or a picture of the view or the clipboard (or drop files on the panel)",
        );
    });
}

/// An attachment's name in a small rounded box; with a pointer on it,
/// clicking takes it off.
fn chip(ui: &mut egui::Ui, name: &str) -> egui::Response {
    egui::Frame::new()
        .fill(BG4)
        .corner_radius(RADIUS_SM as u8)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(name).font(sans(FONT_XS)).color(TEXT1));
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_text("Click to take it off")
}

/// The options in the order the bar shows them: the permission mode, the
/// model, the effort, then the rest as the agent lists them.
fn ordered(options: &[SessionOption]) -> Vec<&SessionOption> {
    let rank = |o: &SessionOption| match o.category.as_str() {
        "mode" => 0,
        "model" => 1,
        "thought_level" => 2,
        _ => 3,
    };
    let mut out: Vec<&SessionOption> = options.iter().collect();
    out.sort_by_key(|o| rank(o));
    out
}

/// One session option: a dropdown of its choices, or a switch.
fn option_control(
    ui: &mut egui::Ui,
    chat: &Chat,
    option: &SessionOption,
    commands: &mut Vec<UiCommand>,
) {
    let mut set = |value: serde_json::Value| {
        commands.push(UiCommand::SetChatOption {
            chat: chat.id.clone(),
            id: option.id.clone(),
            value,
        })
    };
    let hover = if option.description.is_empty() {
        option.name.clone()
    } else {
        format!("{}: {}", option.name, option.description)
    };
    match &option.value {
        OptionValue::Toggle(on) => {
            let mut on = *on;
            if toggle(ui, &mut on, &option.name)
                .on_hover_text(&hover)
                .changed()
            {
                set(serde_json::Value::Bool(on));
            }
            ui.label(RichText::new(&option.name).font(sans(FONT_XS)).color(TEXT2));
        }
        OptionValue::Select { current, choices } => {
            let label = RichText::new(option.current_name())
                .font(sans(FONT_XS))
                .color(TEXT2);
            let button = match ui_kit::icon::image(ui.ctx(), "chevron-down", 12.0, TEXT3) {
                Some(chevron) => egui::containers::menu::MenuButton::new((label, chevron)),
                None => egui::containers::menu::MenuButton::new(label),
            };
            let response = button
                .config(
                    egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClick),
                )
                .ui(ui, |ui| {
                    ui.set_min_width(220.0);
                    ui.label(
                        RichText::new(&option.name)
                            .font(sans_medium(FONT_XS))
                            .color(TEXT3),
                    );
                    for choice in choices {
                        let on = &choice.value == current;
                        let text = RichText::new(&choice.name).font(sans(FONT_SM));
                        let mut row = ui.selectable_label(on, text);
                        if !choice.description.is_empty() {
                            row = row.on_hover_text(&choice.description);
                        }
                        if row.clicked() && !on {
                            set(serde_json::Value::String(choice.value.clone()));
                        }
                    }
                })
                .0;
            response.on_hover_text(hover);
        }
    }
}

/// A small square in the danger colour: stops the agent's turn.
fn stop_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    let fill = if response.hovered() {
        DANGER
    } else {
        DANGER.gamma_multiply(0.85)
    };
    ui.painter().rect_filled(rect.shrink(5.0), 2.0, fill);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The history lists this file's chats first, each group newest first,
    /// and searches titles, agents and files alike.
    #[test]
    fn past_chats_list_this_files_first_newest_first() {
        let past = |title: &str, file: &str, here: bool, used: u64| PastChat {
            file: Some(file.into()),
            tab: None,
            chat: assistant::chat_store::SavedChat {
                agent: "Claude".into(),
                session: title.into(),
                title: title.into(),
                named: false,
                folder: None,
                used: Some(used),
            },
            here,
        };
        let all = [
            past("old here", "/x/a.prtcad", true, 1),
            past("new there", "/x/b.prtcad", false, 9),
            past("new here", "/x/a.prtcad", true, 5),
        ];
        let titles = |query: &str, every: bool| -> Vec<&str> {
            shown_past(&all, query, every)
                .iter()
                .map(|p| p.chat.title.as_str())
                .collect()
        };
        assert_eq!(titles("", false), ["new here", "old here"]);
        assert_eq!(titles("", true), ["new here", "old here", "new there"]);
        assert_eq!(titles("b.prtcad NEW", true), ["new there"]);
    }

    /// A select option of a chat's agent, with these choices.
    fn select(id: &str, category: &str, choices: &[&str]) -> agents::acp::SessionOption {
        agents::acp::SessionOption {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            category: category.into(),
            value: agents::acp::OptionValue::Select {
                current: choices[0].into(),
                choices: choices
                    .iter()
                    .map(|c| agents::acp::OptionChoice {
                        value: c.to_string(),
                        name: c.to_string(),
                        description: String::new(),
                    })
                    .collect(),
            },
            via: agents::acp::OptionVia::Config,
        }
    }

    /// Lay the panel out in a window `width` wide, with a busy chat whose
    /// tool title is one very long line: the input's rect, what is left for
    /// the viewport, and everything the panel painted, before clipping.
    fn lay_out(width: f32) -> (egui::Rect, egui::Rect, egui::Rect) {
        let long = format!(
            "jq -r '.[0].text' {}",
            "/home/someone/a/long/path".repeat(12)
        );
        let mut chats = [Chat::for_test(
            "c",
            ChatStatus::Busy,
            vec![
                ChatEntry::User {
                    text: "make a box".into(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                },
                ChatEntry::Tool {
                    input: None,
                    label: None,
                    id: "t".into(),
                    title: long.clone(),
                    kind: "execute".into(),
                    status: "pending".into(),
                    output: Some(long),
                },
            ],
        )];
        // An agent's options as wide as a real one's.
        chats[0].options = vec![
            select("mode", "mode", &["Bypass permissions", "Manual"]),
            select("model", "model", &["Opus 5.5 (1M context)", "Sonnet 5"]),
            select("effort", "thought_level", &["Default", "Max"]),
            agents::acp::SessionOption {
                id: "fast".into(),
                name: "Fast mode".into(),
                description: String::new(),
                category: "other".into(),
                value: agents::acp::OptionValue::Toggle(false),
                via: agents::acp::OptionVia::Config,
            },
        ];
        let ctx = egui::Context::default();
        ui_kit::apply_theme(&ctx);
        let mut state = AssistantState {
            open: true,
            ..Default::default()
        };
        let mut viewport = egui::Rect::NOTHING;
        let mut painted = egui::Rect::NOTHING;
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 860.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                draw_assistant(
                    ui,
                    &mut state,
                    AssistantInputs {
                        task_open: false,
                        chats: &chats,
                        approvals: &[],
                        agent_checkpoints: &[],
                        agents: vec!["Test".into()],
                        document_name: "Test",
                        document_rules: "",
                        paste_pressed: false,
                        mentions: &[],
                        past_chats: &[],
                        references: None,
                    },
                    &mut Vec::new(),
                );
                viewport = ui.available_rect_before_wrap();
            });
            output.textures_delta.clear();
            painted = output
                .shapes
                .iter()
                .map(|s| s.shape.visual_bounding_rect())
                .filter(|r| r.is_finite() && r.is_positive())
                .fold(egui::Rect::NOTHING, |all, r| all.union(r));
        }
        let input = ctx
            .read_response(egui::Id::new(("assistant_input", "c")))
            .expect("the input is drawn")
            .rect;
        (input, viewport, painted)
    }

    #[test]
    fn a_long_line_neither_widens_the_panel_nor_moves_the_input_off_the_bottom() {
        for width in [780.0, 1600.0] {
            let (input, viewport, painted) = lay_out(width);
            assert!(
                painted.left() >= viewport.right() - 1.0 && painted.right() <= width + 1.0,
                "at {width}: everything the panel paints is in it: {painted:?}, {viewport:?}"
            );
            assert!(
                viewport.width() >= MIN_VIEWPORT_WIDTH - 1.0,
                "at {width}: the viewport keeps its room: {viewport:?}"
            );
            assert!(
                width - viewport.width() <= 380.0 + 1.0,
                "at {width}: the panel stays at its width: {viewport:?}"
            );
            assert!(
                input.left() >= viewport.right() && input.right() <= width,
                "at {width}: the panel's content stays in the panel: {input:?}, {viewport:?}"
            );
            assert!(
                input.bottom() > 860.0 - 110.0 && input.height() < 120.0,
                "at {width}: the input sits at the bottom, a few lines tall: {input:?}"
            );
        }
    }

    /// One frame of the panel over `chats`, with these events: the
    /// commands it gave.
    fn frame(
        ctx: &egui::Context,
        state: &mut AssistantState,
        chats: &[Chat],
        options: &[MentionOption],
        events: Vec<egui::Event>,
    ) -> Vec<UiCommand> {
        frame_with_references(ctx, state, chats, options, None, events).0
    }

    fn frame_with_references(
        ctx: &egui::Context,
        state: &mut AssistantState,
        chats: &[Chat],
        options: &[MentionOption],
        references: Option<&ReferenceView>,
        events: Vec<egui::Event>,
    ) -> (Vec<UiCommand>, egui::FullOutput) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mentions = [(uuid::Uuid::nil(), options.to_vec())];
        let mut commands = Vec::new();
        let mut output = ctx.run_ui(raw, |ui| {
            draw_assistant(
                ui,
                state,
                AssistantInputs {
                    task_open: false,
                    chats,
                    approvals: &[],
                    agent_checkpoints: &[],
                    agents: vec!["Test".into()],
                    document_name: "Test",
                    document_rules: "",
                    paste_pressed: false,
                    mentions: &mentions,
                    past_chats: &[],
                    references,
                },
                &mut commands,
            );
        });
        output.textures_delta.clear();
        (commands, output)
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn click_at(position: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn text_center(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing visible label: {label}"))
    }

    #[test]
    fn geometry_chips_in_drafts_queue_and_history_show_the_ordered_set_and_clear_it() {
        let mention = |token: &str, kind: &str| Mention {
            token: token.into(),
            kind: kind.into(),
            block: format!("captured {token}"),
        };
        let mentions = vec![
            mention("@selection", "selection"),
            mention("@part.prtcad", "file"),
            mention("@#7", "note"),
            mention("@selection-2", "selection"),
        ];
        let text = "@part.prtcad @selection-2 then @#7 then @selection @selection-2";
        let ordered = vec![
            mentions[3].clone(),
            mentions[2].clone(),
            mentions[0].clone(),
        ];
        for location in ["draft", "queued", "editing", "sent"] {
            let mut chat = Chat::for_test("c", ChatStatus::Ready, Vec::new());
            let mut state = AssistantState {
                open: true,
                ..Default::default()
            };
            match location {
                "draft" => {
                    chat.mentions = mentions.clone();
                    state.drafts.insert(chat.id.clone(), text.into());
                }
                "queued" | "editing" => {
                    chat.mentions = mentions.clone();
                    chat.enqueue(text.into());
                    if location == "editing" {
                        chat.editing_queued(chat.queued[0].id, true);
                    }
                }
                "sent" => chat.entries.push(ChatEntry::User {
                    text: text.into(),
                    attachments: Vec::new(),
                    mentions: mentions.clone(),
                }),
                _ => unreachable!(),
            }
            let chats = [chat];
            let ctx = egui::Context::default();
            ui_kit::apply_theme(&ctx);
            frame(&ctx, &mut state, &chats, &[], Vec::new());
            let (_, output) =
                frame_with_references(&ctx, &mut state, &chats, &[], None, Vec::new());
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.text().starts_with(['1', '2', '3', '4']) =>
                    {
                        Some(text.galley.text())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                labels,
                ["1 @selection-2", "2 @#7", "3 @selection"],
                "{location}"
            );
            let position = text_center(&output, "2 @#7");
            frame(&ctx, &mut state, &chats, &[], click_at(position, true));
            let commands = frame(&ctx, &mut state, &chats, &[], click_at(position, false));
            let [
                UiCommand::ShowReferences {
                    chat,
                    mentions,
                    focus,
                },
            ] = commands.as_slice()
            else {
                panic!("{location}: {commands:?}");
            };
            assert_eq!(chat, "c");
            assert_eq!(mentions, &ordered);
            assert_eq!(*focus, 1);

            let references = ReferenceView {
                chat: "c".into(),
                mentions: ordered.clone(),
                focus: 1,
                lost: vec![false, true, false],
            };
            let (_, output) =
                frame_with_references(&ctx, &mut state, &chats, &[], Some(&references), Vec::new());
            text_center(&output, "2 @#7 · lost · active");
            text_center(&output, "Reference 2 of 3 · lost");
            let position = text_center(&output, "Hide references");
            frame_with_references(
                &ctx,
                &mut state,
                &chats,
                &[],
                Some(&references),
                click_at(position, true),
            );
            let (commands, _) = frame_with_references(
                &ctx,
                &mut state,
                &chats,
                &[],
                Some(&references),
                click_at(position, false),
            );
            assert!(
                matches!(commands.as_slice(), [UiCommand::ClearReferences]),
                "{location}: {commands:?}"
            );
            let (_, output) =
                frame_with_references(&ctx, &mut state, &chats, &[], None, Vec::new());
            text_center(&output, "2 @#7");
            let mut other_capture = ReferenceView {
                chat: "c".into(),
                mentions: ordered.clone(),
                focus: 1,
                lost: vec![false, true, false],
            };
            other_capture.mentions[1]
                .block
                .push_str(" different geometry");
            let (_, output) = frame_with_references(
                &ctx,
                &mut state,
                &chats,
                &[],
                Some(&other_capture),
                Vec::new(),
            );
            text_center(&output, "2 @#7");
            if location == "draft" {
                assert_eq!(state.drafts["c"], text, "viewing preserves editable text");
                state
                    .drafts
                    .insert("c".into(), "@selection then @#7".into());
                let (_, output) =
                    frame_with_references(&ctx, &mut state, &chats, &[], None, Vec::new());
                text_center(&output, "1 @selection");
                text_center(&output, "2 @#7");
            }
        }
    }

    /// A queued message open in its card is edited where it stands: Enter
    /// keeps the edit with its attachments, Esc leaves it as it was.
    #[test]
    fn a_queued_message_is_edited_in_its_card() {
        let mut chat = Chat::for_test("c", ChatStatus::Busy, Vec::new());
        chat.attachments
            .push(agents::acp::Attachment::File("/x/a.png".into()));
        for text in ["first", "second", "third"] {
            chat.enqueue(text.into());
        }
        let second = chat.queued[1].id;
        chat.editing_queued(second, true);
        let chats = [chat];
        let ctx = egui::Context::default();
        ui_kit::apply_theme(&ctx);
        let mut state = AssistantState {
            open: true,
            ..Default::default()
        };
        frame(&ctx, &mut state, &chats, &[], Vec::new());
        frame(&ctx, &mut state, &chats, &[], Vec::new());
        let typed = vec![egui::Event::Text(" now".into()), key(egui::Key::Enter)];
        let saved = frame(&ctx, &mut state, &chats, &[], typed);
        let [
            UiCommand::SaveQueued {
                queued,
                text,
                removed,
                ..
            },
        ] = saved.as_slice()
        else {
            panic!("{saved:?}")
        };
        assert_eq!((*queued, text.as_str()), (second, "second now"));
        assert!(removed.is_empty());

        let left = frame(&ctx, &mut state, &chats, &[], vec![key(egui::Key::Escape)]);
        assert!(
            matches!(
                left.as_slice(),
                [UiCommand::EditQueued { editing: false, .. }]
            ),
            "{left:?}"
        );
    }

    /// `@` lists the files and the selection; the arrows and Enter take
    /// one into the text as a token, the selection numbered past one the
    /// message has; Backspace takes a chip away whole.
    #[test]
    fn at_lists_what_to_mention_and_a_chip_goes_whole() {
        use assistant::mentions::MentionSource;
        let tab = uuid::Uuid::nil();
        let options = [
            MentionOption {
                source: MentionSource::File(tab),
                token: "@bracket.prtcad".into(),
                detail: "/parts/bracket.prtcad".into(),
            },
            MentionOption {
                source: MentionSource::Selection(tab),
                token: "@selection".into(),
                detail: "2 faces".into(),
            },
        ];
        let mut chats = [Chat::for_test("c", ChatStatus::Ready, Vec::new())];
        let ctx = egui::Context::default();
        ui_kit::apply_theme(&ctx);
        let mut state = AssistantState {
            open: true,
            ..Default::default()
        };
        let id = egui::Id::new(("assistant_input", "c"));
        frame(&ctx, &mut state, &chats, &options, Vec::new());
        ctx.memory_mut(|m| m.request_focus(id));
        frame(&ctx, &mut state, &chats, &options, Vec::new());
        frame(
            &ctx,
            &mut state,
            &chats,
            &options,
            vec![egui::Event::Text("join @".into())],
        );
        assert!(
            ctx.memory(|m| m.area_rect(id.with("completion_popup")))
                .is_some_and(|r| r.height() > 2.0 * 22.0),
            "both entries listed"
        );
        let taken = frame(
            &ctx,
            &mut state,
            &chats,
            &options,
            vec![key(egui::Key::ArrowDown), key(egui::Key::Enter)],
        );
        assert_eq!(state.drafts["c"], "join @selection ");
        let [UiCommand::AddMention { option, .. }] = taken.as_slice() else {
            panic!("{taken:?}")
        };
        assert_eq!(option.token, "@selection");
        // The host keeps it; a second selection is a mention of its own.
        chats[0].mentions.push(Mention {
            token: "@selection".into(),
            kind: "selection".into(),
            block: String::new(),
        });
        frame(
            &ctx,
            &mut state,
            &chats,
            &options,
            vec![egui::Event::Text("@sel".into())],
        );
        let taken = frame(
            &ctx,
            &mut state,
            &chats,
            &options,
            vec![key(egui::Key::Tab)],
        );
        assert_eq!(state.drafts["c"], "join @selection @selection-2 ");
        assert!(
            matches!(taken.as_slice(), [UiCommand::AddMention { option, .. }] if option.token == "@selection-2")
        );
        // Not taken back by the host: Backspace takes the space, then a
        // letter of a plain word; a known token goes whole.
        for _ in 0..2 {
            frame(
                &ctx,
                &mut state,
                &chats,
                &options,
                vec![key(egui::Key::Backspace)],
            );
        }
        assert_eq!(state.drafts["c"], "join @selection @selection-");
        state.drafts.insert("c".into(), "join @selection".into());
        let mut edit = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        edit.cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(15),
            )));
        egui::TextEdit::store_state(&ctx, id, edit);
        frame(
            &ctx,
            &mut state,
            &chats,
            &options,
            vec![key(egui::Key::Backspace)],
        );
        assert_eq!(state.drafts["c"], "join ");
    }

    #[test]
    fn a_paste_of_copied_files_names_them_and_other_text_stays_text() {
        let dir = std::env::temp_dir().join(format!("printcad-paste-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a b.step");
        let b = dir.join("notes.txt");
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "x").unwrap();
        let uri = format!("file://{}", a.display()).replace(' ', "%20");
        assert_eq!(
            pasted_paths(&format!("{uri}\r\n{}\n", b.display())),
            Some(vec![a.clone(), b.clone()])
        );
        assert_eq!(pasted_paths("make the wall 2 mm"), None);
        assert_eq!(
            pasted_paths(&format!("{}\nand some words", b.display())),
            None
        );
        assert_eq!(
            pasted_paths(&dir.join("gone.txt").display().to_string()),
            None
        );
        assert_eq!(pasted_paths("notes.txt"), None, "relative paths are text");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
