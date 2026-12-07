//! Workspace modes (Video Edit vs. Live Stream), the top-left swipeable mode
//! switcher pill, and the slide-out quick-action tray.

use serde::{Deserialize, Serialize};

use crate::app::ConsLabApp;
use crate::commands::Cmd;
use crate::dock::Tab;
use crate::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::live_studio::{self, AddTab};
use crate::theme;

/// Width of the top-left tray toggle button in the title bar.
pub(crate) const TRAY_BUTTON_W: f32 = 24.0;
/// Width of the swipeable mode pill in the title bar.
pub(crate) const MODE_PILL_W: f32 = 128.0;
/// Full width of the slide-out quick tray when open.
const TRAY_WIDTH: f32 = 244.0;

/// High-level workspace mode separating video editing from live streaming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkspaceMode {
    #[default]
    VideoEdit,
    LiveStream,
}

impl WorkspaceMode {
    pub const ALL: [WorkspaceMode; 2] = [WorkspaceMode::VideoEdit, WorkspaceMode::LiveStream];

    pub fn label(self) -> &'static str {
        match self {
            WorkspaceMode::VideoEdit => tr("Video Edit"),
            WorkspaceMode::LiveStream => tr("Live Stream"),
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            WorkspaceMode::VideoEdit => tr("Edit"),
            WorkspaceMode::LiveStream => tr("Live"),
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            WorkspaceMode::VideoEdit => tr("Timeline, effects & export"),
            WorkspaceMode::LiveStream => tr("Scenes, camera & go live"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            WorkspaceMode::VideoEdit => Icon::FilmStrip,
            WorkspaceMode::LiveStream => Icon::Broadcast,
        }
    }
}

/// Runtime UI state for the workspace switcher and slide-out quick tray.
#[derive(Clone, Debug, Default)]
pub(crate) struct WorkspaceState {
    pub mode: WorkspaceMode,
    pub tray_open: bool,
    pill_drag_t: Option<f32>,
    card_drag_t: Option<f32>,
    tray_drag_w: Option<f32>,
}

/// Top-left tray toggle button in the title bar (`☰` / sidebar icon).
/// Clicking toggles the tray; dragging right pulls it open.
pub(crate) fn tray_button(ui: &mut Ui, app: &mut ConsLabApp, r: Rect) {
    let id = ui.id().with("workspace-tray-btn");
    let resp = ui.interact(r, id, Sense::click_and_drag());
    let open = app.workspace.tray_open;
    let hot = resp.hovered() || resp.is_pointer_button_down_on() || open;

    if hot {
        let fill = if open { theme::tab_on() } else { theme::hover() };
        ui.painter().rect_filled(r, 4.0, fill);
    }
    if open {
        ui.painter().rect_stroke(
            r,
            4.0,
            Stroke::new(1.0, theme::accent()),
            StrokeKind::Inside,
        );
    }

    let color = if open {
        theme::accent()
    } else if hot {
        theme::text_strong()
    } else {
        theme::text()
    };
    let icon_rect = Rect::from_center_size(r.center(), vec2(15.0, 15.0));
    icons::paint(ui.painter(), icon_rect, Icon::SidebarTray, color);

    if resp.clicked() {
        app.toggle_workspace_tray();
    } else if resp.dragged() && resp.drag_delta().x > 8.0 && !app.workspace.tray_open {
        app.workspace.tray_open = true;
    }

    let tip = if open {
        tr("Close quick tray")
    } else {
        tr("Open quick tray")
    };
    resp.on_hover_text(tip);
}

/// Title-bar swipeable pill (`Edit ⇄ Live`) that lets the user drag/swipe or
/// click to switch cleanly between Video Edit and Live Stream modes.
pub(crate) fn swipe_mode_pill(ui: &mut Ui, app: &mut ConsLabApp, r: Rect) {
    let mut drag_t = app.workspace.pill_drag_t;
    let live_active = live_studio::is_live(app);
    let next = swipe_switch(
        ui,
        r,
        ui.id().with("title-bar-mode-pill"),
        app.workspace.mode,
        &mut drag_t,
        true,
        live_active,
    );
    app.workspace.pill_drag_t = drag_t;
    if let Some(mode) = next {
        app.set_workspace_mode(mode);
    }
}

/// Shared swipeable / clickable segmented pill control (`VideoEdit` <-> `LiveStream`).
/// Returns `Some(new_mode)` when the user finishes a swipe or clicks a segment.
fn swipe_switch(
    ui: &mut Ui,
    r: Rect,
    id: Id,
    current: WorkspaceMode,
    drag_t: &mut Option<f32>,
    compact: bool,
    live_active: bool,
) -> Option<WorkspaceMode> {
    let resp = ui
        .interact(r, id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tr("Swipe or click to switch workspace"));

    let target_t = mode_to_t(current);
    let anim_t = ui
        .ctx()
        .animate_bool_responsive(id.with("thumb"), current == WorkspaceMode::LiveStream);

    if resp.drag_started() {
        *drag_t = Some(target_t);
    }
    if resp.dragged() {
        let half = (r.width() * 0.5).max(1.0);
        let cur = drag_t.unwrap_or(target_t);
        *drag_t = Some((cur + resp.drag_delta().x / half).clamp(0.0, 1.0));
    }

    let mut chosen = None;
    if resp.drag_stopped() {
        let final_t = drag_t.take().unwrap_or(target_t);
        let next = t_to_mode(final_t);
        if next != current {
            chosen = Some(next);
        }
    } else if resp.clicked() {
        let next = match resp.interact_pointer_pos() {
            Some(pos) if pos.x < r.center().x => WorkspaceMode::VideoEdit,
            Some(_) => WorkspaceMode::LiveStream,
            None => match current {
                WorkspaceMode::VideoEdit => WorkspaceMode::LiveStream,
                WorkspaceMode::LiveStream => WorkspaceMode::VideoEdit,
            },
        };
        if next != current {
            chosen = Some(next);
        }
    }

    let t = drag_t.unwrap_or(anim_t).clamp(0.0, 1.0);
    let radius = CornerRadius::same((r.height() * 0.5).round().clamp(4.0, 14.0) as u8);
    let painter = ui.painter();
    painter.rect_filled(r, radius, theme::bg());
    painter.rect_stroke(
        r,
        radius,
        Stroke::new(1.0, theme::separator()),
        StrokeKind::Inside,
    );

    let inner = r.shrink(2.0);
    let half_w = (inner.width() * 0.5).max(1.0);
    let thumb_x = inner.left() + t * half_w;
    let thumb = Rect::from_min_size(pos2(thumb_x, inner.top()), vec2(half_w, inner.height()));
    let thumb_radius = CornerRadius::same((thumb.height() * 0.5).round().clamp(3.0, 12.0) as u8);
    let thumb_fill = if resp.hovered() || drag_t.is_some() {
        theme::accent().gamma_multiply(1.08)
    } else {
        theme::accent()
    };
    painter.rect_filled(thumb, thumb_radius, thumb_fill);

    let left_slot = Rect::from_min_size(inner.min, vec2(half_w, inner.height()));
    let right_slot = Rect::from_min_size(
        pos2(inner.left() + half_w, inner.top()),
        vec2(half_w, inner.height()),
    );

    let active_fg = Color32::from_rgb(0x11, 0x13, 0x17);
    let idle_fg = if resp.hovered() {
        theme::text_strong()
    } else {
        theme::text_dim()
    };
    let left_fg = lerp_color(active_fg, idle_fg, t);
    let right_fg = lerp_color(idle_fg, active_fg, t);

    let font = FontId::proportional(if compact { 11.0 } else { 12.0 });
    paint_slot(
        painter,
        left_slot,
        WorkspaceMode::VideoEdit,
        compact,
        false,
        left_fg,
        &font,
    );
    paint_slot(
        painter,
        right_slot,
        WorkspaceMode::LiveStream,
        compact,
        live_active,
        right_fg,
        &font,
    );

    chosen
}

fn paint_slot(
    painter: &egui::Painter,
    slot: Rect,
    mode: WorkspaceMode,
    compact: bool,
    live_dot: bool,
    fg: Color32,
    font: &FontId,
) {
    let label = if compact {
        mode.short_label()
    } else {
        mode.label()
    };
    let icon_sz = if compact { 11.0 } else { 13.0 };
    let dot_extra = if live_dot { 7.0 } else { 0.0 };
    let galley = painter.layout_no_wrap(label.to_string(), font.clone(), fg);
    let total_w = (icon_sz + 4.0 + galley.size().x + dot_extra).min(slot.width() - 4.0);
    let start_x = slot.center().x - total_w * 0.5;
    let icon_rect = Rect::from_center_size(
        pos2(start_x + icon_sz * 0.5, slot.center().y),
        vec2(icon_sz, icon_sz),
    );
    icons::paint(painter, icon_rect, mode.icon(), fg);

    let text_x = icon_rect.right() + 4.0;
    let text_max = (slot.right() - text_x - dot_extra - 2.0).max(8.0);
    crate::widgets::fit_text(
        painter,
        pos2(text_x, slot.center().y),
        Align2::LEFT_CENTER,
        label,
        font.clone(),
        fg,
        text_max,
    );
    if live_dot {
        let dot_x = (text_x + galley.size().x.min(text_max) + 5.0).min(slot.right() - 5.0);
        painter.circle_filled(
            pos2(dot_x, slot.center().y),
            3.0,
            Color32::from_rgb(0xDC, 0x26, 0x26),
        );
    }
}

/// Slide-out left quick tray + edge swipe handle.
pub(crate) fn left_tray(ui: &mut Ui, app: &mut ConsLabApp) {
    let ctx = ui.ctx().clone();
    let anim_t = ctx.animate_bool_responsive(Id::new("workspace-tray-anim"), app.workspace.tray_open);
    let max_w = (ui.available_width() * 0.42).clamp(160.0, TRAY_WIDTH + 48.0);
    let target_w = app
        .workspace
        .tray_drag_w
        .unwrap_or(TRAY_WIDTH * anim_t)
        .clamp(0.0, max_w);

    if target_w < 2.0 {
        // Slim left-edge swipe strip when closed so the user can pull the tray open.
        let avail = ui.available_rect_before_wrap();
        let strip = Rect::from_min_max(avail.min, pos2(avail.left() + 5.0, avail.bottom()));
        let resp = ui
            .interact(strip, Id::new("workspace-tray-edge-pull"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal)
            .on_hover_text(tr("Swipe right to open quick tray"));
        if resp.hovered() {
            ui.painter().rect_filled(
                strip,
                0.0,
                theme::accent().gamma_multiply(0.35),
            );
        }
        if resp.drag_started() {
            app.workspace.tray_drag_w = Some(12.0);
        }
        if resp.dragged() {
            let cur = app.workspace.tray_drag_w.unwrap_or(12.0);
            app.workspace.tray_drag_w = Some((cur + resp.drag_delta().x).clamp(0.0, max_w));
        }
        if resp.drag_stopped() {
            let final_w = app.workspace.tray_drag_w.take().unwrap_or(0.0);
            app.workspace.tray_open = final_w >= TRAY_WIDTH * 0.35;
        }
        return;
    }

    egui::Panel::left("workspace-tray")
        .exact_size(target_w)
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(theme::panel())
                .stroke(Stroke::new(1.0, theme::separator()))
                .inner_margin(egui::Margin::symmetric(10, 8)),
        )
        .show(ui, |ui| {
            let panel_rect = ui.max_rect();
            ui.set_clip_rect(panel_rect);

            // Header row.
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Workspace")).strong().color(theme::text_strong()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text(tr("Close quick tray"))
                        .clicked()
                    {
                        app.workspace.tray_open = false;
                        app.workspace.tray_drag_w = None;
                    }
                });
            });
            ui.add_space(4.0);

            // Full-width swipeable mode card inside the tray.
            let pill_w = ui.available_width().max(120.0);
            let (card_rect, _) = ui.allocate_exact_size(vec2(pill_w, 28.0), Sense::hover());
            let mut card_drag = app.workspace.card_drag_t;
            let live_active = live_studio::is_live(app);
            let next_mode = swipe_switch(
                ui,
                card_rect,
                Id::new("tray-mode-card"),
                app.workspace.mode,
                &mut card_drag,
                false,
                live_active,
            );
            app.workspace.card_drag_t = card_drag;
            if let Some(m) = next_mode {
                app.set_workspace_mode(m);
            }

            ui.add_space(4.0);
            ui.label(
                RichText::new(app.workspace.mode.subtitle())
                    .small()
                    .color(theme::text_dim()),
            );
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("workspace-tray-scroll")
                .show(ui, |ui| match app.workspace.mode {
                    WorkspaceMode::VideoEdit => tray_video_edit(ui, app),
                    WorkspaceMode::LiveStream => tray_live_stream(ui, app),
                });

            // Right-edge swipe handle to drag the tray wider or shut.
            let handle = Rect::from_min_max(
                pos2(panel_rect.right() - 6.0, panel_rect.top()),
                pos2(panel_rect.right() + 2.0, panel_rect.bottom()),
            );
            let drag = ui
                .interact(handle, Id::new("workspace-tray-resize"), Sense::drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            if drag.hovered() || drag.dragged() {
                ui.painter().line_segment(
                    [
                        pos2(panel_rect.right() - 1.0, panel_rect.top() + 8.0),
                        pos2(panel_rect.right() - 1.0, panel_rect.bottom() - 8.0),
                    ],
                    Stroke::new(2.0, theme::accent()),
                );
            }
            if drag.drag_started() {
                app.workspace.tray_drag_w = Some(target_w);
            }
            if drag.dragged() {
                let cur = app.workspace.tray_drag_w.unwrap_or(target_w);
                app.workspace.tray_drag_w = Some((cur + drag.drag_delta().x).clamp(0.0, max_w));
            }
            if drag.drag_stopped() {
                let final_w = app.workspace.tray_drag_w.take().unwrap_or(TRAY_WIDTH);
                app.workspace.tray_open = final_w >= TRAY_WIDTH * 0.5;
            }
        });
}

fn tray_video_edit(ui: &mut Ui, app: &mut ConsLabApp) {
    if live_studio::is_live(app) || live_studio::is_recording(app) {
        egui::Frame::new()
            .fill(theme::panel_dark())
            .stroke(Stroke::new(1.0, Color32::from_rgb(0xDC, 0x26, 0x26)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(tr("Live stream running"))
                        .small()
                        .strong()
                        .color(Color32::from_rgb(0xDC, 0x26, 0x26)),
                );
                if ui.button(tr("Return to Live Stream")).clicked() {
                    app.set_workspace_mode(WorkspaceMode::LiveStream);
                }
            });
        ui.add_space(6.0);
    }

    tray_section(ui, tr("Project"));
    for cmd in [
        Cmd::New,
        Cmd::Open,
        Cmd::Save,
        Cmd::ImportMedia,
        Cmd::Render,
    ] {
        if tray_cmd_button(ui, app, cmd) {
            cmd.run(app);
        }
    }

    ui.add_space(8.0);
    tray_section(ui, tr("Panels"));
    for tab in [
        Tab::Explorer,
        Tab::ProjectMedia,
        Tab::VideoFx,
        Tab::Transitions,
        Tab::ColorGrading,
        Tab::MixingConsole,
        Tab::AiCopilot,
    ] {
        let open = app.is_tab_open(tab);
        let btn = ui.add_sized(
            vec2(ui.available_width(), 24.0),
            egui::Button::selectable(open, tab.title()),
        );
        if btn.clicked() {
            app.toggle_tab(tab);
        }
    }
}

fn tray_live_stream(ui: &mut Ui, app: &mut ConsLabApp) {
    let is_live = live_studio::is_live(app);
    let is_rec = live_studio::is_recording(app);

    tray_section(ui, tr("Broadcast"));
    let go_label = if is_live {
        RichText::new(tr("Stop Stream")).color(theme::error()).strong()
    } else {
        RichText::new(tr("Go Live")).strong()
    };
    if ui
        .add_sized(vec2(ui.available_width(), 28.0), egui::Button::new(go_label))
        .clicked()
    {
        live_studio::toggle_stream(app);
    }

    let rec_text = if is_rec {
        let s = live_studio::recording_secs(app);
        RichText::new(format!("{} ({s}s)", tr("Stop & Add to Timeline"))).color(theme::error())
    } else {
        RichText::new(tr("Record"))
    };
    if ui
        .add_sized(vec2(ui.available_width(), 26.0), egui::Button::new(rec_text))
        .clicked()
    {
        live_studio::toggle_record(app);
    }

    let settings_shown = live_studio::stream_settings_visible(app);
    if ui
        .add_sized(
            vec2(ui.available_width(), 24.0),
            egui::Button::selectable(settings_shown, tr("Stream Key & Platform")),
        )
        .clicked()
    {
        live_studio::toggle_stream_settings(app);
    }

    ui.add_space(8.0);
    tray_section(ui, tr("Add Sources"));
    let sources = [
        (AddTab::Screen, tr("Screen")),
        (AddTab::Window, tr("Window")),
        (AddTab::Camera, tr("Camera")),
        (AddTab::Audio, tr("Audio")),
        (AddTab::Overlay, tr("Overlay")),
    ];
    egui::Grid::new("tray-add-sources-grid")
        .num_columns(2)
        .spacing(vec2(6.0, 6.0))
        .show(ui, |ui| {
            let col_w = ((ui.available_width() - 6.0) * 0.5).max(70.0);
            for (i, (tab, label)) in sources.into_iter().enumerate() {
                if ui
                    .add_sized(vec2(col_w, 24.0), egui::Button::new(label))
                    .clicked()
                {
                    live_studio::open_add_source(app, tab);
                }
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        tray_section(ui, tr("Scenes"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("+")
                .on_hover_text(tr("New Scene"))
                .clicked()
            {
                live_studio::add_new_scene(app);
            }
        });
    });

    let active_idx = live_studio::active_scene(app);
    let scene_names: Vec<String> = app
        .settings
        .live_scenes
        .iter()
        .map(|s| s.name.clone())
        .collect();
    for (idx, name) in scene_names.into_iter().enumerate() {
        let selected = idx == active_idx;
        if ui
            .add_sized(
                vec2(ui.available_width(), 22.0),
                egui::Button::selectable(selected, name),
            )
            .clicked()
        {
            live_studio::select_scene(app, idx);
        }
    }
}

fn tray_section(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .small()
            .strong()
            .color(theme::text_dim()),
    );
    ui.add_space(2.0);
}

fn tray_cmd_button(ui: &mut Ui, app: &ConsLabApp, cmd: Cmd) -> bool {
    let enabled = cmd.enabled(app);
    let label = cmd.label(app);
    ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized(
            vec2(ui.available_width(), 24.0),
            egui::Button::new(label),
        )
        .clicked()
    })
    .inner
}

pub(crate) fn mode_to_t(mode: WorkspaceMode) -> f32 {
    match mode {
        WorkspaceMode::VideoEdit => 0.0,
        WorkspaceMode::LiveStream => 1.0,
    }
}

pub(crate) fn t_to_mode(t: f32) -> WorkspaceMode {
    if t >= 0.5 {
        WorkspaceMode::LiveStream
    } else {
        WorkspaceMode::VideoEdit
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_mode_defaults_to_video_edit() {
        assert_eq!(WorkspaceMode::default(), WorkspaceMode::VideoEdit);
    }

    #[test]
    fn swipe_threshold_maps_around_midpoint() {
        assert_eq!(t_to_mode(0.0), WorkspaceMode::VideoEdit);
        assert_eq!(t_to_mode(0.49), WorkspaceMode::VideoEdit);
        assert_eq!(t_to_mode(0.5), WorkspaceMode::LiveStream);
        assert_eq!(t_to_mode(1.0), WorkspaceMode::LiveStream);
    }

    #[test]
    fn session_deserializes_without_workspace_mode() {
        let json = r#"{"dock":null,"timeline_top":false}"#;
        let s: crate::settings::Session = serde_json::from_str(json).expect("session");
        assert_eq!(s.workspace_mode, WorkspaceMode::VideoEdit);
    }

    #[test]
    fn session_round_trips_live_stream_mode() {
        let s = crate::settings::Session {
            workspace_mode: WorkspaceMode::LiveStream,
            ..Default::default()
        };
        let json = serde_json::to_string(&s).expect("serialize");
        let back: crate::settings::Session = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.workspace_mode, WorkspaceMode::LiveStream);
    }

    #[test]
    fn cmd_switches_workspace_mode_and_renders_frames() {
        let ctx = egui::Context::default();
        let mut app = ConsLabApp::new(ctx.clone());
        app.welcome_for_review("closed");

        let render_frame = |app: &mut ConsLabApp| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.frame(ui));
            out.textures_delta.clear();
        };

        assert_eq!(app.workspace.mode, WorkspaceMode::VideoEdit);
        assert_eq!(Cmd::WorkspaceMode(WorkspaceMode::VideoEdit).checked(&app), Some(true));
        assert_eq!(Cmd::WorkspaceMode(WorkspaceMode::LiveStream).checked(&app), Some(false));
        render_frame(&mut app);

        Cmd::ToggleWorkspaceTray.run(&mut app);
        assert!(app.workspace.tray_open);
        render_frame(&mut app);

        Cmd::WorkspaceMode(WorkspaceMode::LiveStream).run(&mut app);
        assert_eq!(app.workspace.mode, WorkspaceMode::LiveStream);
        assert_eq!(Cmd::WorkspaceMode(WorkspaceMode::LiveStream).checked(&app), Some(true));
        render_frame(&mut app);

        Cmd::ToggleWorkspaceTray.run(&mut app);
        assert!(!app.workspace.tray_open);
        Cmd::WorkspaceMode(WorkspaceMode::VideoEdit).run(&mut app);
        assert_eq!(app.workspace.mode, WorkspaceMode::VideoEdit);
        render_frame(&mut app);
    }
}
