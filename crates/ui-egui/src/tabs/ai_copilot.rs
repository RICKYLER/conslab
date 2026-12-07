//! View › Window › AI Copilot: in-app AI editing assistant, local DSP
//! quick-cuts (Silence Cut, Beat Markers), optional Whisper auto-captions, and
//! Preview-Plan-Before-Apply cards with atomic 1-click Apply / Undo.

use crate::agents::plan_stage::{PlanStatus, apply_plan, format_duration_short, undo_plan};
use crate::ai_copilot::providers::AiProvider;
use crate::ai_copilot::transcribe::discover_whisper_cli;
use crate::ai_copilot::{ChatAuthor, save_credentials};
use crate::app::ConsLabApp;
use crate::egui::{self, CornerRadius, RichText, Stroke, Ui, vec2};
use crate::i18n::tr;
use crate::theme;

pub fn ui(ui: &mut Ui, app: &mut ConsLabApp) {
    app.copilot.ensure_creds_loaded();

    ui.vertical(|ui| {
        header_bar(ui, app);
        if app.copilot.settings_open {
            ui.add_space(4.0);
            settings_panel(ui, app);
        }
        ui.add_space(4.0);
        quick_actions_bar(ui, app);
        ui.separator();

        // Reserve bottom composer height so chat scroll fills the center cleanly.
        let composer_h = 84.0;
        let feed_h = (ui.available_height() - composer_h).max(120.0);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), feed_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| chat_and_plans_feed(ui, app),
        );

        ui.separator();
        prompt_composer(ui, app);
    });
}

fn header_bar(ui: &mut Ui, app: &mut ConsLabApp) {
    ui.horizontal_wrapped(|ui| {
        let provider = app.settings.ai_copilot.provider;
        let model = if app.settings.ai_copilot.model.trim().is_empty() {
            provider.default_model()
        } else {
            app.settings.ai_copilot.model.trim()
        };
        ui.label(
            RichText::new(tr("AI Copilot"))
                .strong()
                .color(theme::accent()),
        );
        ui.label(
            RichText::new(format!("{} · {model}", provider.label()))
                .small()
                .color(theme::text_dim()),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let settings_label = if app.copilot.settings_open {
                tr("Hide Settings")
            } else {
                tr("Settings")
            };
            if ui
                .selectable_label(app.copilot.settings_open, settings_label)
                .clicked()
            {
                app.copilot.settings_open = !app.copilot.settings_open;
            }
            if ui.button(tr("Clear")).clicked() && !app.copilot.is_busy() {
                app.copilot.entries.clear();
                app.copilot.plans.clear();
            }
        });
    });
}

fn settings_panel(ui: &mut Ui, app: &mut ConsLabApp) {
    egui::Frame::new()
        .fill(theme::panel_dark())
        .stroke(Stroke::new(1.0, theme::separator()))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(8.0)
        .show(ui, |ui| {
            let mut changed_settings = false;
            let mut changed_creds = false;

            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Provider:"));
                let prev = app.settings.ai_copilot.provider;
                egui::ComboBox::from_id_salt("ai_copilot_provider")
                    .selected_text(prev.label())
                    .show_ui(ui, |ui| {
                        for p in AiProvider::ALL {
                            ui.selectable_value(&mut app.settings.ai_copilot.provider, p, p.label());
                        }
                    });
                if app.settings.ai_copilot.provider != prev {
                    app.settings.ai_copilot.model =
                        app.settings.ai_copilot.provider.default_model().to_string();
                    changed_settings = true;
                }
            });

            let cur_provider = app.settings.ai_copilot.provider;
            ui.horizontal(|ui| {
                ui.label(tr("Model:"));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut app.settings.ai_copilot.model)
                            .desired_width(170.0),
                    )
                    .changed()
                {
                    changed_settings = true;
                }
                if cur_provider == AiProvider::Ollama && ui.button(tr("Refresh")).clicked() {
                    let ctx = ui.ctx().clone();
                    app.copilot_refresh_ollama_models(&ctx);
                }
            });

            if cur_provider == AiProvider::Ollama && !app.copilot.ollama_models.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for m in app.copilot.ollama_models.clone() {
                        if ui
                            .selectable_label(app.settings.ai_copilot.model == m, &m)
                            .clicked()
                        {
                            app.settings.ai_copilot.model = m;
                            changed_settings = true;
                        }
                    }
                });
            }
            if let Some(status) = &app.copilot.ollama_status {
                ui.label(RichText::new(status).small().color(theme::text_dim()));
            }

            if cur_provider.requires_key() {
                ui.horizontal(|ui| {
                    ui.label(tr("API Key:"));
                    if let Some(slot) = app.copilot.creds.key_for_mut(cur_provider)
                        && ui
                            .add(
                                egui::TextEdit::singleline(slot)
                                    .password(true)
                                    .desired_width(210.0),
                            )
                            .changed()
                    {
                        changed_creds = true;
                    }
                    if ui
                        .checkbox(&mut app.settings.ai_copilot.remember_key, tr("Save locally"))
                        .changed()
                    {
                        changed_settings = true;
                        changed_creds = true;
                    }
                });
            }

            ui.horizontal(|ui| {
                ui.label(tr("Endpoint (optional):"));
                if ui
                    .add(
                        egui::TextEdit::singleline(
                            &mut app.settings.ai_copilot.endpoint_override,
                        )
                        .hint_text(cur_provider.default_endpoint())
                        .desired_width(220.0),
                    )
                    .changed()
                {
                    changed_settings = true;
                }
            });

            ui.separator();
            ui.label(RichText::new(tr("Local Audio Sense (Zero API Cost)")).strong());
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Silence dBFS:"));
                changed_settings |= ui
                    .add(
                        egui::DragValue::new(&mut app.settings.ai_copilot.silence_threshold_db)
                            .range(-70.0..=-10.0)
                            .speed(0.5),
                    )
                    .changed();
                ui.label(tr("Min ms:"));
                changed_settings |= ui
                    .add(
                        egui::DragValue::new(&mut app.settings.ai_copilot.min_silence_ms)
                            .range(150..=5000)
                            .speed(25.0),
                    )
                    .changed();
                ui.label(tr("Pad ms:"));
                changed_settings |= ui
                    .add(
                        egui::DragValue::new(&mut app.settings.ai_copilot.pad_ms)
                            .range(0..=500)
                            .speed(10.0),
                    )
                    .changed();
                changed_settings |= ui
                    .checkbox(&mut app.settings.ai_copilot.ripple_cuts, tr("Ripple cut"))
                    .changed();
            });

            ui.collapsing(tr("Whisper Captions (Optional)"), |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("whisper-cli:"));
                    changed_settings |= ui
                        .add(
                            egui::TextEdit::singleline(
                                &mut app.settings.ai_copilot.whisper_cli_path,
                            )
                            .desired_width(170.0),
                        )
                        .changed();
                    if ui.button(tr("Find")).clicked()
                        && let Some(found) = discover_whisper_cli()
                    {
                        app.settings.ai_copilot.whisper_cli_path = found.display().to_string();
                        changed_settings = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tr("GGML model:"));
                    changed_settings |= ui
                        .add(
                            egui::TextEdit::singleline(
                                &mut app.settings.ai_copilot.whisper_model_path,
                            )
                            .desired_width(210.0),
                        )
                        .changed();
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Or API URL:"));
                    changed_settings |= ui
                        .add(
                            egui::TextEdit::singleline(
                                &mut app.settings.ai_copilot.whisper_api_url,
                            )
                            .hint_text("https://api.openai.com/v1")
                            .desired_width(210.0),
                        )
                        .changed();
                });
            });

            if changed_creds {
                save_credentials(&app.copilot.creds, app.settings.ai_copilot.remember_key);
            }
            if changed_settings {
                let _ = app.settings.save();
            }
        });
}

fn quick_actions_bar(ui: &mut Ui, app: &mut ConsLabApp) {
    let busy = app.copilot.is_busy();
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!busy, |ui| {
            if ui
                .button(tr("Remove Dead Silence"))
                .on_hover_text(tr(
                    "Scan audio locally (free, offline) and preview cuts for silent pauses.",
                ))
                .clicked()
            {
                let ctx = ui.ctx().clone();
                app.copilot_run_silence_cut(&ctx);
            }
            if ui
                .button(tr("Snap Beat Markers"))
                .on_hover_text(tr(
                    "Detect musical beats locally and preview timeline markers.",
                ))
                .clicked()
            {
                let ctx = ui.ctx().clone();
                app.copilot_run_beat_markers(&ctx);
            }
            if ui
                .button(tr("Auto Captions"))
                .on_hover_text(tr(
                    "Transcribe speech via local whisper-cli or Whisper API and preview caption clips.",
                ))
                .clicked()
            {
                let ctx = ui.ctx().clone();
                app.copilot_run_auto_captions(&ctx);
            }
        });
    });
}

fn chat_and_plans_feed(ui: &mut Ui, app: &mut ConsLabApp) {
    let mut plan_action: Option<(u64, PlanBtn)> = None;
    let entries = app.copilot.entries.clone();
    let plans = app.copilot.plans.clone();

    egui::ScrollArea::vertical()
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for entry in &entries {
                let (prefix, color) = match entry.author {
                    ChatAuthor::User => (tr("You"), theme::accent()),
                    ChatAuthor::Assistant => (tr("Copilot"), theme::text_strong()),
                    ChatAuthor::System => (tr("System"), theme::text_dim()),
                };
                ui.add_space(4.0);
                ui.label(RichText::new(prefix).small().strong().color(color));
                ui.label(&entry.text);
                if !entry.tool_trace.is_empty() {
                    ui.collapsing(
                        format!("{} ({})", tr("Tools used"), entry.tool_trace.len()),
                        |ui| {
                            ui.label(
                                RichText::new(entry.tool_trace.join(" -> "))
                                    .small()
                                    .color(theme::text_dim()),
                            );
                        },
                    );
                }
                if let Some(pid) = entry.plan_id
                    && let Some(plan) = plans.iter().find(|p| p.id == pid)
                    && let Some(act) = render_plan_card(ui, plan)
                {
                    plan_action = Some((pid, act));
                }
            }
        });

    if let Some((pid, act)) = plan_action
        && let Some(idx) = app.copilot.plans.iter().position(|p| p.id == pid)
    {
        let mut plan = app.copilot.plans[idx].clone();
        match act {
            PlanBtn::Apply => {
                if let Err(e) = apply_plan(app, &mut plan) {
                    app.report_error(e);
                } else {
                    app.notify(tr("AI edit plan applied (1 undo step)."));
                }
            }
            PlanBtn::Undo => {
                if let Err(e) = undo_plan(app, &mut plan) {
                    app.report_error(e);
                } else {
                    app.notify(tr("Reverted AI edit plan."));
                }
            }
            PlanBtn::Discard => {
                plan.status = PlanStatus::Discarded;
            }
        }
        app.copilot.plans[idx] = plan;
    }
}

#[derive(Clone, Copy)]
enum PlanBtn {
    Apply,
    Undo,
    Discard,
}

fn render_plan_card(
    ui: &mut Ui,
    plan: &crate::agents::plan_stage::PendingEditPlan,
) -> Option<PlanBtn> {
    let mut clicked = None;
    let border_col = match plan.status {
        PlanStatus::Pending => theme::accent(),
        PlanStatus::Applied => theme::text_strong(),
        PlanStatus::Undone | PlanStatus::Discarded => theme::separator(),
    };
    egui::Frame::new()
        .fill(theme::panel_dark())
        .stroke(Stroke::new(1.0, border_col))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.label(RichText::new(&plan.headline).strong());
            if plan.time_saved_secs >= 0.1 {
                ui.label(
                    RichText::new(format!(
                        "{}: {}",
                        tr("Estimated time saved"),
                        format_duration_short(plan.time_saved_secs)
                    ))
                    .small()
                    .color(theme::text_dim()),
                );
            }
            if !plan.details.is_empty() {
                ui.collapsing(
                    format!("{} ({})", tr("Operations"), plan.details.len()),
                    |ui| {
                        for d in &plan.details {
                            ui.label(RichText::new(format!("• {d}")).small());
                        }
                    },
                );
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| match plan.status {
                PlanStatus::Pending => {
                    if ui
                        .button(RichText::new(tr("Apply")).color(theme::accent()).strong())
                        .clicked()
                    {
                        clicked = Some(PlanBtn::Apply);
                    }
                    if ui.button(tr("Discard")).clicked() {
                        clicked = Some(PlanBtn::Discard);
                    }
                }
                PlanStatus::Applied => {
                    ui.label(RichText::new(tr("Applied")).small().color(theme::accent()));
                    if ui.button(tr("Undo")).clicked() {
                        clicked = Some(PlanBtn::Undo);
                    }
                }
                PlanStatus::Undone => {
                    ui.label(RichText::new(tr("Undone")).small().color(theme::text_dim()));
                    if ui.button(tr("Re-Apply")).clicked() {
                        clicked = Some(PlanBtn::Apply);
                    }
                    if ui.button(tr("Discard")).clicked() {
                        clicked = Some(PlanBtn::Discard);
                    }
                }
                PlanStatus::Discarded => {
                    ui.label(
                        RichText::new(tr("Discarded"))
                            .small()
                            .color(theme::text_dim()),
                    );
                }
            });
        });
    clicked
}

fn prompt_composer(ui: &mut Ui, app: &mut ConsLabApp) {
    let busy = app.copilot.is_busy();
    let send_shortcut = ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);

    ui.add_enabled_ui(!busy, |ui| {
        let resp = ui.add_sized(
            vec2(ui.available_width(), 44.0),
            egui::TextEdit::multiline(&mut app.copilot.prompt_input)
                .hint_text(tr("Ask Copilot to edit clips, trim silence, grade color, add transitions..."))
                .desired_rows(2),
        );
        if resp.has_focus() && send_shortcut && !app.copilot.prompt_input.trim().is_empty() {
            let prompt = std::mem::take(&mut app.copilot.prompt_input);
            let ctx = ui.ctx().clone();
            app.copilot_send_prompt(&ctx, prompt);
        }
    });

    ui.horizontal(|ui| {
        ui.checkbox(
            &mut app.copilot.include_vision_frame,
            tr("Include frame (Vision)"),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if busy {
                if ui.button(tr("Cancel")).clicked() {
                    app.copilot.cancel();
                }
                ui.spinner();
                if let Some(lbl) = app.copilot.busy_label() {
                    ui.label(RichText::new(lbl).small().color(theme::text_dim()));
                }
            } else {
                let can_send = !app.copilot.prompt_input.trim().is_empty();
                if ui.add_enabled(can_send, egui::Button::new(tr("Send"))).clicked() {
                    let prompt = std::mem::take(&mut app.copilot.prompt_input);
                    let ctx = ui.ctx().clone();
                    app.copilot_send_prompt(&ctx, prompt);
                }
            }
        });
    });
}
