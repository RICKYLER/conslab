//! OBS-style Live Studio workspace (View › Window › Live Studio).
//!
//! Combines Phase 1 (Scenes, layered Sources, 16:9 Live Program Canvas with
//! drag/resize, Audio Mixer, and Record-to-Timeline) and Phase 2 (Facebook
//! Live, TikTok Live, YouTube Live, Twitch, and Custom RTMP / RTMPS streaming
//! via Server URL + pasted Stream Key / Token).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use bv_engine::{
    Capture, CaptureDefaults, CaptureSource, Captured, LiveStreamer, StreamConfig, StreamPlatform,
    StreamQuality, StreamRateMode, StreamStatus, audio_sources, camera_sources, display_sources,
    window_sources,
};
use serde::{Deserialize, Serialize};

use crate::app::ConsLabApp;
use crate::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};
use crate::i18n::tr;
use crate::icons::Icon;
use crate::theme;

const MAX_SCENES: usize = 32;
const MAX_SOURCES_PER_SCENE: usize = 32;

/// What kind of visual or audio layer a scene source holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum LiveSourceKind {
    Capture(CaptureSource),
    ColorMatte([u8; 3]),
    TextBanner(String),
}

impl LiveSourceKind {
    pub fn is_visual(&self) -> bool {
        match self {
            Self::Capture(s) => s.kind.is_video(),
            Self::ColorMatte(_) | Self::TextBanner(_) => true,
        }
    }

    pub fn is_audio(&self) -> bool {
        matches!(self, Self::Capture(s) if !s.kind.is_video())
    }
}

fn default_true() -> bool {
    true
}

/// One layer in a Live Studio scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneSource {
    pub id: u64,
    pub label: String,
    pub kind: LiveSourceKind,
    /// Normalized `[x, y, w, h]` inside the 16:9 canvas (`0.0..=1.0`).
    pub rect: [f32; 4],
    pub visible: bool,
    pub muted: bool,
    pub opacity: f32,
    /// Route audio to the live stream (Track 1).
    #[serde(default = "default_true")]
    pub to_stream: bool,
    /// Route audio to the local VOD recording (Track 2).
    #[serde(default = "default_true")]
    pub to_vod: bool,
}

/// A named scene holding ordered layers (bottom to top).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveScene {
    pub id: u64,
    pub name: String,
    pub sources: Vec<SceneSource>,
}

/// Saved RTMP / RTMPS target and Stream Key / Token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamProfile {
    pub platform: StreamPlatform,
    pub server_url: String,
    pub stream_key: String,
    pub quality: StreamQuality,
    #[serde(default)]
    pub rate_mode: StreamRateMode,
}

impl Default for StreamProfile {
    fn default() -> Self {
        Self {
            platform: StreamPlatform::Facebook,
            server_url: StreamPlatform::Facebook.default_server_url().to_string(),
            stream_key: String::new(),
            quality: StreamQuality::Hd1080p30,
            rate_mode: StreamRateMode::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddTab {
    Screen,
    Window,
    Camera,
    Audio,
    Overlay,
}

struct AddDialog {
    tab: AddTab,
    found: Vec<CaptureSource>,
    matte_rgb: [u8; 3],
    banner_text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DragMode {
    Move(Pos2),
    Resize,
}

/// Runtime state for the Live Studio dock window.
pub(crate) struct LiveStudioState {
    active_scene: usize,
    selected_source: Option<usize>,
    drag: Option<(usize, DragMode)>,
    capture: Option<Capture>,
    textures: HashMap<u64, ((bool, u64), egui::TextureHandle)>,
    streamer: Option<LiveStreamer>,
    show_stream_key: bool,
    show_stream_settings: bool,
    stream_error: Option<String>,
    last_stream_push: Instant,
    next_id: u64,
    add_dialog: Option<AddDialog>,
    recorded: Vec<Captured>,
    vod_ready_notice: bool,
}

impl std::fmt::Debug for LiveStudioState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveStudioState")
            .field("active_scene", &self.active_scene)
            .field("streaming", &self.streamer.is_some())
            .finish()
    }
}

impl Default for LiveStudioState {
    fn default() -> Self {
        Self {
            active_scene: 0,
            selected_source: None,
            drag: None,
            capture: None,
            textures: HashMap::new(),
            streamer: None,
            show_stream_key: false,
            show_stream_settings: true,
            stream_error: None,
            last_stream_push: Instant::now(),
            next_id: 100,
            add_dialog: None,
            recorded: Vec::new(),
            vod_ready_notice: false,
        }
    }
}

impl LiveStudioState {
    fn alloc_id(&mut self, scenes: &[LiveScene]) -> u64 {
        let max_existing = scenes
            .iter()
            .flat_map(|sc| std::iter::once(sc.id).chain(sc.sources.iter().map(|s| s.id)))
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(max_existing + 1);
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

pub(crate) fn default_scenes() -> Vec<LiveScene> {
    vec![LiveScene {
        id: 1,
        name: "Scene 1".to_string(),
        sources: vec![],
    }]
}

/// Clamps a normalized `[x, y, w, h]` rect inside `0.0..=1.0`.
pub(crate) fn clamp_rect(rect: [f32; 4]) -> [f32; 4] {
    let w = rect[2].clamp(0.08, 1.0);
    let h = rect[3].clamp(0.08, 1.0);
    let x = rect[0].clamp(0.0, (1.0 - w).max(0.0));
    let y = rect[1].clamp(0.0, (1.0 - h).max(0.0));
    [x, y, w, h]
}

fn ensure_scenes(app: &mut ConsLabApp) {
    if app.settings.live_scenes.is_empty() {
        app.settings.live_scenes = default_scenes();
    }
    let len = app.settings.live_scenes.len();
    if app.live_studio.active_scene >= len {
        app.live_studio.active_scene = len - 1;
    }
}

fn sync_capture_sources(app: &mut ConsLabApp) {
    let scene_idx = app.live_studio.active_scene;
    let Some(scene) = app.settings.live_scenes.get(scene_idx) else {
        return;
    };
    let desired: Vec<CaptureSource> = scene
        .sources
        .iter()
        .filter_map(|s| match &s.kind {
            LiveSourceKind::Capture(cs) => {
                let mut cs = cs.clone();
                // VOD recording only captures unmuted audio sources routed to VOD.
                cs.muted = s.muted || (s.kind.is_audio() && !s.to_vod);
                Some(cs)
            }
            _ => None,
        })
        .collect();

    let streaming = app.live_studio.streamer.is_some();
    let preview_live = streaming
        || app.workspace.mode == crate::workspace::WorkspaceMode::LiveStream
        || app.is_tab_open(crate::dock::Tab::LiveStudio);
    let cap = app.live_studio.capture.get_or_insert_with(Capture::new);
    cap.set_live_audio(streaming);
    cap.set_live_video(preview_live);
    if !cap.is_recording() && cap.sources() != desired.as_slice() {
        cap.set_sources(desired);
    }
}

/// Whether a live stream session is currently active or connecting.
pub(crate) fn is_live(app: &ConsLabApp) -> bool {
    app.live_studio.streamer.is_some()
}

/// Whether Live Studio is currently recording a local VOD file.
pub(crate) fn is_recording(app: &ConsLabApp) -> bool {
    app.live_studio
        .capture
        .as_ref()
        .is_some_and(Capture::is_recording)
}

/// Elapsed seconds of the active Live Studio recording, if any.
pub(crate) fn recording_secs(app: &ConsLabApp) -> u64 {
    app.live_studio
        .capture
        .as_ref()
        .and_then(Capture::recording_time)
        .map_or(0, |d| d.as_secs())
}

/// Latest stats snapshot from the active streamer.
pub(crate) fn stream_stats(app: &ConsLabApp) -> Option<bv_engine::StreamStats> {
    app.live_studio.streamer.as_ref().map(LiveStreamer::stats)
}

/// Starts or stops the live stream.
pub(crate) fn toggle_stream(app: &mut ConsLabApp) {
    ensure_scenes(app);
    sync_capture_sources(app);
    if let Some(s) = app.live_studio.streamer.take() {
        s.stop();
    } else {
        start_stream(app);
    }
}

/// Starts or stops local VOD recording (adding recorded clips to the timeline).
pub(crate) fn toggle_record(app: &mut ConsLabApp) {
    ensure_scenes(app);
    sync_capture_sources(app);
    if is_recording(app) {
        if let Some(cap) = app.live_studio.capture.as_mut() {
            let (files, errs) = cap.stop();
            if let Some(first) = errs.first() {
                app.live_studio.stream_error = Some(first.clone());
            }
            if !files.is_empty() {
                app.add_captured_files(&files);
                app.live_studio.recorded = files;
                app.live_studio.vod_ready_notice = true;
            }
        }
    } else {
        let folder = crate::screen_capture::capture_folder(&app.settings.capture);
        if let Some(cap) = app.live_studio.capture.as_mut()
            && let Err(e) = cap.start(&folder)
        {
            app.live_studio.stream_error = Some(e);
        }
    }
}

/// Appends a new scene and makes it active.
pub(crate) fn add_new_scene(app: &mut ConsLabApp) {
    ensure_scenes(app);
    if app.settings.live_scenes.len() >= MAX_SCENES {
        return;
    }
    let id = app.live_studio.alloc_id(&app.settings.live_scenes);
    let num = app.settings.live_scenes.len() + 1;
    app.settings.live_scenes.push(LiveScene {
        id,
        name: format!("Scene {num}"),
        sources: vec![],
    });
    app.live_studio.active_scene = app.settings.live_scenes.len() - 1;
    app.live_studio.selected_source = None;
    let _ = app.settings.save();
}

/// Opens the Add Live Source modal on `tab`.
pub(crate) fn open_add_source(app: &mut ConsLabApp, tab: AddTab) {
    ensure_scenes(app);
    sync_capture_sources(app);
    open_add_modal(app, tab);
}

/// Index of the active Live Studio scene.
pub(crate) fn active_scene(app: &ConsLabApp) -> usize {
    app.live_studio.active_scene
}

/// Whether the Stream Key & Platform settings bar is visible.
pub(crate) fn stream_settings_visible(app: &ConsLabApp) -> bool {
    app.live_studio.show_stream_settings
}

/// Toggles the Stream Key & Platform settings bar.
pub(crate) fn toggle_stream_settings(app: &mut ConsLabApp) {
    app.live_studio.show_stream_settings = !app.live_studio.show_stream_settings;
}

/// Selects scene `idx` as the active scene.
pub(crate) fn select_scene(app: &mut ConsLabApp, idx: usize) {
    if idx < app.settings.live_scenes.len() && app.live_studio.active_scene != idx {
        app.live_studio.active_scene = idx;
        app.live_studio.selected_source = None;
    }
}

/// Polls stream health and pushes live audio/video frames while streaming or capturing.
pub(crate) fn background_tick(
    ctx: &egui::Context,
    app: &mut ConsLabApp,
) -> Option<bv_engine::StreamStats> {
    ensure_scenes(app);
    sync_capture_sources(app);

    let mut stats = stream_stats(app);
    if let Some(st) = &stats
        && st.status == StreamStatus::Error
    {
        app.live_studio.stream_error = st.error.clone();
        app.live_studio.streamer = None;
        stats = None;
    }

    if app.live_studio.streamer.is_some() {
        push_live_audio(app);
        let (_, _, fps, _) = app.settings.stream_profile.quality.params();
        let interval = Duration::from_secs_f64(1.0 / f64::from(fps.max(1)));
        if app.live_studio.last_stream_push.elapsed() >= interval {
            app.live_studio.last_stream_push = Instant::now();
            push_composited_frame(app);
        }
        ctx.request_repaint_after(Duration::from_millis(16));
    } else if app
        .live_studio
        .capture
        .as_ref()
        .is_some_and(|c| !c.sources().is_empty())
    {
        let preview_live = app.workspace.mode == crate::workspace::WorkspaceMode::LiveStream
            || app.is_tab_open(crate::dock::Tab::LiveStudio);
        let delay = if preview_live { 33 } else { 80 };
        ctx.request_repaint_after(Duration::from_millis(delay));
    }
    stats
}

/// Renders the Live Studio dock window.
pub(crate) fn ui(ui: &mut egui::Ui, app: &mut ConsLabApp) {
    let stream_stats = background_tick(ui.ctx(), app);
    ui_body(ui, app, stream_stats.as_ref(), false);
}

/// Renders the dedicated full-screen Live Stream workspace.
pub(crate) fn ui_workspace(ui: &mut egui::Ui, app: &mut ConsLabApp) {
    let stream_stats = background_tick(ui.ctx(), app);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui_body(ui, app, stream_stats.as_ref(), true);
        });
}

fn ui_body(
    ui: &mut egui::Ui,
    app: &mut ConsLabApp,
    stream_stats: Option<&bv_engine::StreamStats>,
    workspace_mode: bool,
) {
    top_bar(ui, app, stream_stats);
    ui.separator();

    if app.live_studio.show_stream_settings {
        stream_settings_bar(ui, app);
        ui.separator();
    }

    if workspace_mode && app.live_studio.vod_ready_notice {
        egui::Frame::new()
            .fill(theme::panel_dark())
            .stroke(Stroke::new(1.0, theme::accent()))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr("Recording added to timeline."))
                            .color(theme::text_strong()),
                    );
                    if ui.button(tr("Edit Video")).clicked() {
                        app.live_studio.vod_ready_notice = false;
                        app.set_workspace_mode(crate::workspace::WorkspaceMode::VideoEdit);
                    }
                    if ui.small_button(tr("Dismiss")).clicked() {
                        app.live_studio.vod_ready_notice = false;
                    }
                });
            });
        ui.add_space(4.0);
    }

    if let Some(err) = app.live_studio.stream_error.clone() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(err).color(theme::error()));
            if ui.small_button(tr("Dismiss")).clicked() {
                app.live_studio.stream_error = None;
            }
        });
        ui.separator();
    }

    let total_h = ui.available_height().max(260.0);
    let bottom_h = if workspace_mode {
        (total_h * 0.30).clamp(165.0, 250.0)
    } else {
        (total_h * 0.34).clamp(150.0, 230.0)
    };
    let preview_h = (total_h - bottom_h - 10.0).max(140.0);

    ui.allocate_ui(vec2(ui.available_width(), preview_h), |ui| {
        program_canvas(ui, app);
    });
    ui.separator();
    bottom_dock(ui, app, bottom_h);

    add_source_modal(ui.ctx(), app);
}

fn top_bar(
    ui: &mut egui::Ui,
    app: &mut ConsLabApp,
    stats: Option<&bv_engine::StreamStats>,
) {
    let is_streaming = app.live_studio.streamer.is_some();
    let is_recording = app
        .live_studio
        .capture
        .as_ref()
        .is_some_and(Capture::is_recording);

    ui.horizontal_wrapped(|ui| {
        // Live status pill.
        let connecting = matches!(stats.map(|s| s.status), Some(StreamStatus::Connecting));
        let (badge_text, badge_color) = match stats {
            Some(st) if st.status == StreamStatus::Live => {
                let h = st.elapsed_secs / 3600;
                let m = (st.elapsed_secs % 3600) / 60;
                let s = st.elapsed_secs % 60;
                (
                    format!("LIVE {h:02}:{m:02}:{s:02} · {} kbps", st.kbps),
                    Color32::from_rgb(0xDC, 0x26, 0x26),
                )
            }
            Some(_) if connecting => {
                (tr("Connecting…").to_string(), theme::accent())
            }
            _ => (tr("Offline").to_string(), theme::panel_dark()),
        };
        let fg = if connecting {
            Color32::from_rgb(0x11, 0x13, 0x17)
        } else {
            Color32::WHITE
        };
        egui::Frame::new()
            .fill(badge_color)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.label(RichText::new(badge_text).small().strong().color(fg));
            });

        ui.add_space(6.0);

        // Go Live / Stop Stream.
        if is_streaming {
            if ui
                .button(RichText::new(tr("Stop Stream")).color(theme::error()))
                .clicked()
            {
                toggle_stream(app);
            }
        } else if ui.button(RichText::new(tr("Go Live")).strong()).clicked() {
            toggle_stream(app);
        }

        // Local Record / Stop & Add to Timeline.
        if is_recording {
            let rec_t = recording_secs(app);
            let label = format!("{} ({rec_t}s)", tr("Stop & Add to Timeline"));
            if ui
                .button(RichText::new(label).color(theme::error()))
                .clicked()
            {
                toggle_record(app);
            }
        } else if ui.button(tr("Record")).clicked() {
            toggle_record(app);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if app.live_studio.show_stream_settings {
                tr("Hide Stream Key")
            } else {
                tr("Stream Key & Platform")
            };
            if ui
                .selectable_label(app.live_studio.show_stream_settings, label)
                .clicked()
            {
                app.live_studio.show_stream_settings = !app.live_studio.show_stream_settings;
            }
        });
    });
}

fn stream_settings_bar(ui: &mut egui::Ui, app: &mut ConsLabApp) {
    let is_streaming = app.live_studio.streamer.is_some();
    let mut changed = false;

    egui::Frame::new()
        .fill(theme::panel_dark())
        .inner_margin(egui::Margin::same(8))
        .corner_radius(4.0)
        .show(ui, |ui| {
            ui.add_enabled_ui(!is_streaming, |ui| {
                egui::Grid::new("live-studio-stream-settings")
                    .num_columns(4)
                    .spacing(vec2(8.0, 6.0))
                    .show(ui, |ui| {
                        let prof = &mut app.settings.stream_profile;

                        ui.label(tr("Platform:"));
                        egui::ComboBox::from_id_salt("live-platform")
                            .width(160.0)
                            .selected_text(prof.platform.label())
                            .show_ui(ui, |ui| {
                                for p in StreamPlatform::ALL {
                                    if ui
                                        .selectable_label(prof.platform == p, p.label())
                                        .clicked()
                                        && prof.platform != p
                                    {
                                        prof.platform = p;
                                        if p != StreamPlatform::Custom {
                                            prof.server_url = p.default_server_url().to_string();
                                        }
                                        changed = true;
                                    }
                                }
                            });

                        ui.label(tr("Quality:"));
                        egui::ComboBox::from_id_salt("live-quality")
                            .width(235.0)
                            .selected_text(prof.quality.label())
                            .show_ui(ui, |ui| {
                                for q in StreamQuality::ALL {
                                    if ui
                                        .selectable_label(prof.quality == q, q.label())
                                        .clicked()
                                        && prof.quality != q
                                    {
                                        prof.quality = q;
                                        changed = true;
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label(tr("Server URL:"));
                        let url_resp = ui.add(
                            egui::TextEdit::singleline(&mut prof.server_url)
                                .desired_width(240.0)
                                .hint_text("rtmp://, rtmps://, or srt://"),
                        );
                        changed |= url_resp.changed();

                        ui.label(tr("Stream Key / Token:"));
                        ui.horizontal(|ui| {
                            let key_resp = ui.add(
                                egui::TextEdit::singleline(&mut prof.stream_key)
                                    .password(!app.live_studio.show_stream_key)
                                    .desired_width(210.0)
                                    .hint_text(tr("Paste stream key or token")),
                            );
                            changed |= key_resp.changed();
                            let eye_label = if app.live_studio.show_stream_key {
                                tr("Hide")
                            } else {
                                tr("Show")
                            };
                            if ui.small_button(eye_label).clicked() {
                                app.live_studio.show_stream_key =
                                    !app.live_studio.show_stream_key;
                            }
                        });
                        ui.end_row();

                        ui.label(tr("Rate Control:"))
                            .on_hover_text(tr(
                                "Smart VBR gives sharper text & detail; use CBR if a platform requires constant bitrate.",
                            ));
                        egui::ComboBox::from_id_salt("live-rate-mode")
                            .width(160.0)
                            .selected_text(rate_mode_label(prof.rate_mode))
                            .show_ui(ui, |ui| {
                                for m in StreamRateMode::ALL {
                                    if ui
                                        .selectable_label(prof.rate_mode == m, rate_mode_label(m))
                                        .clicked()
                                        && prof.rate_mode != m
                                    {
                                        prof.rate_mode = m;
                                        changed = true;
                                    }
                                }
                            });
                        ui.label("");
                        ui.label("");
                        ui.end_row();
                    });
            });
        });

    if changed {
        let _ = app.settings.save();
    }
}

fn rate_mode_label(mode: StreamRateMode) -> &'static str {
    match mode {
        StreamRateMode::SmartVbr => tr("Smart VBR (Sharp)"),
        StreamRateMode::Cbr => tr("CBR (Constant)"),
    }
}

fn start_stream(app: &mut ConsLabApp) {
    app.live_studio.stream_error = None;
    let prof = &app.settings.stream_profile;
    let (width, height, fps, video_bitrate_kbps) = prof.quality.params();
    let cfg = StreamConfig {
        server_url: prof.server_url.clone(),
        stream_key: prof.stream_key.clone(),
        width,
        height,
        fps,
        video_bitrate_kbps,
        audio_bitrate_kbps: 160,
        rate_mode: prof.rate_mode,
    };
    match LiveStreamer::start(cfg) {
        Ok(s) => {
            app.live_studio.streamer = Some(s);
            app.live_studio.last_stream_push = Instant::now();
        }
        Err(err) => {
            app.live_studio.stream_error = Some(err);
        }
    }
}

fn program_canvas(ui: &mut egui::Ui, app: &mut ConsLabApp) {
    let avail = ui.available_size();
    let (cw, ch) = if avail.x / 16.0 < avail.y / 9.0 {
        (avail.x.max(160.0), (avail.x.max(160.0) * 9.0 / 16.0))
    } else {
        ((avail.y.max(90.0) * 16.0 / 9.0), avail.y.max(90.0))
    };

    let ppp = ui.ctx().pixels_per_point().max(1.0);
    let snap_px = |v: f32| (v * ppp).round() / ppp;
    let snap_rect = |r: Rect| {
        Rect::from_min_max(
            pos2(snap_px(r.left()), snap_px(r.top())),
            pos2(snap_px(r.right()), snap_px(r.bottom())),
        )
    };

    let mut canvas_rect = Rect::NOTHING;
    ui.centered_and_justified(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(cw, ch), Sense::hover());
        canvas_rect = snap_rect(r);
    });

    let painter = ui.painter();
    painter.rect_filled(canvas_rect, 2.0, Color32::BLACK);
    painter.rect_stroke(
        canvas_rect,
        2.0,
        Stroke::new(1.0, theme::separator()),
        StrokeKind::Outside,
    );

    let scene_idx = app.live_studio.active_scene;
    let Some(scene) = app.settings.live_scenes.get(scene_idx).cloned() else {
        return;
    };
    app.live_studio
        .textures
        .retain(|id, _| scene.sources.iter().any(|s| s.id == *id));

    // Prefer native full-resolution frames; fall back to `SourceLive.picture` until ready.
    let mut cap_idx = 0usize;
    let mut cap_frames: HashMap<u64, (bool, u64, u32, u32, std::sync::Arc<Vec<u8>>)> =
        HashMap::new();
    for src in &scene.sources {
        if matches!(src.kind, LiveSourceKind::Capture(_)) {
            if src.visible
                && src.kind.is_visual()
                && let Some(cap) = app.live_studio.capture.as_ref()
            {
                let frame = cap
                    .live_full_frame_serial(cap_idx)
                    .map(|(serial, pw, ph, px)| (true, serial, pw, ph, px))
                    .or_else(|| {
                        let live = cap.live(cap_idx);
                        live.picture.map(|(pw, ph, px)| (false, live.serial, pw, ph, px))
                    });
                if let Some(f) = frame {
                    cap_frames.insert(src.id, f);
                }
            }
            cap_idx += 1;
        }
    }

    let mut has_visual = false;
    for src in &scene.sources {
        if !src.visible || !src.kind.is_visual() {
            continue;
        }
        has_visual = true;
        let nr = clamp_rect(src.rect);
        let layer_rect = snap_rect(Rect::from_min_max(
            pos2(
                canvas_rect.left() + nr[0] * canvas_rect.width(),
                canvas_rect.top() + nr[1] * canvas_rect.height(),
            ),
            pos2(
                canvas_rect.left() + (nr[0] + nr[2]) * canvas_rect.width(),
                canvas_rect.top() + (nr[1] + nr[3]) * canvas_rect.height(),
            ),
        ));

        match &src.kind {
            LiveSourceKind::ColorMatte([r, g, b]) => {
                let alpha = (src.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                painter.rect_filled(
                    layer_rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(*r, *g, *b, alpha),
                );
            }
            LiveSourceKind::TextBanner(text) => {
                painter.rect_filled(
                    layer_rect,
                    6.0,
                    Color32::from_rgba_unmultiplied(17, 19, 23, 210),
                );
                painter.text(
                    layer_rect.center(),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::proportional((layer_rect.height() * 0.42).clamp(12.0, 34.0)),
                    Color32::WHITE,
                );
            }
            LiveSourceKind::Capture(_) => {
                if let Some((is_full, serial, pw, ph, px)) = cap_frames.get(&src.id) {
                    let key = (*is_full, *serial);
                    let needs_upload = app
                        .live_studio
                        .textures
                        .get(&src.id)
                        .is_none_or(|(k, _)| *k != key);
                    if needs_upload && let Some(img) = bgra_to_color_image(*pw, *ph, px) {
                        if let Some((stored_key, tex)) = app.live_studio.textures.get_mut(&src.id) {
                            tex.set(img, egui::TextureOptions::LINEAR);
                            *stored_key = key;
                        } else {
                            let tex = ui.ctx().load_texture(
                                format!("live-src-{}", src.id),
                                img,
                                egui::TextureOptions::LINEAR,
                            );
                            app.live_studio.textures.insert(src.id, (key, tex));
                        }
                    }
                    if let Some((_, tex)) = app.live_studio.textures.get(&src.id) {
                        let alpha = (src.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                        painter.image(
                            tex.id(),
                            layer_rect,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::from_white_alpha(alpha),
                        );
                    }
                } else {
                    painter.rect_filled(layer_rect, 2.0, Color32::from_gray(28));
                    painter.text(
                        layer_rect.center(),
                        Align2::CENTER_CENTER,
                        &src.label,
                        FontId::proportional(13.0),
                        theme::text_dim(),
                    );
                }
            }
        }
    }

    if !has_visual {
        painter.text(
            canvas_rect.center(),
            Align2::CENTER_CENTER,
            tr("Add a source below to compose your live scene."),
            FontId::proportional(14.0),
            theme::text_dim(),
        );
    }

    // Selection outline & drag/resize interaction.
    let mut changed = false;
    if let Some(sel) = app.live_studio.selected_source
        && let Some(src) = app
            .settings
            .live_scenes
            .get(scene_idx)
            .and_then(|sc| sc.sources.get(sel))
        && src.visible
        && src.kind.is_visual()
    {
        let nr = clamp_rect(src.rect);
        let sel_rect = Rect::from_min_max(
            pos2(
                canvas_rect.left() + nr[0] * canvas_rect.width(),
                canvas_rect.top() + nr[1] * canvas_rect.height(),
            ),
            pos2(
                canvas_rect.left() + (nr[0] + nr[2]) * canvas_rect.width(),
                canvas_rect.top() + (nr[1] + nr[3]) * canvas_rect.height(),
            ),
        );
        painter.rect_stroke(
            sel_rect,
            0.0,
            Stroke::new(2.0, theme::accent()),
            StrokeKind::Inside,
        );
        let handle = Rect::from_center_size(sel_rect.right_bottom(), vec2(12.0, 12.0));
        painter.rect_filled(handle, 2.0, theme::accent());
    }

    let resp = ui.interact(
        canvas_rect,
        ui.id().with("live-canvas-drag"),
        Sense::click_and_drag(),
    );
    if resp.drag_started()
        && let Some(pos) = resp.interact_pointer_pos()
        && let Some(sc) = app.settings.live_scenes.get(scene_idx)
    {
        // Check resize handle of selected source first.
        let mut started = None;
        if let Some(sel) = app.live_studio.selected_source
            && let Some(src) = sc.sources.get(sel)
        {
            let nr = clamp_rect(src.rect);
            let br = pos2(
                canvas_rect.left() + (nr[0] + nr[2]) * canvas_rect.width(),
                canvas_rect.top() + (nr[1] + nr[3]) * canvas_rect.height(),
            );
            if Rect::from_center_size(br, vec2(18.0, 18.0)).contains(pos) {
                started = Some((sel, DragMode::Resize));
            }
        }
        if started.is_none() {
            for (idx, src) in sc.sources.iter().enumerate().rev() {
                if !src.visible || !src.kind.is_visual() {
                    continue;
                }
                let nr = clamp_rect(src.rect);
                let lr = Rect::from_min_max(
                    pos2(
                        canvas_rect.left() + nr[0] * canvas_rect.width(),
                        canvas_rect.top() + nr[1] * canvas_rect.height(),
                    ),
                    pos2(
                        canvas_rect.left() + (nr[0] + nr[2]) * canvas_rect.width(),
                        canvas_rect.top() + (nr[1] + nr[3]) * canvas_rect.height(),
                    ),
                );
                if lr.contains(pos) {
                    app.live_studio.selected_source = Some(idx);
                    started = Some((idx, DragMode::Move(pos)));
                    break;
                }
            }
        }
        app.live_studio.drag = started;
    }

    if resp.dragged()
        && let Some((idx, mode)) = app.live_studio.drag
        && let Some(pos) = ui.ctx().pointer_latest_pos()
        && let Some(src) = app
            .settings
            .live_scenes
            .get_mut(scene_idx)
            .and_then(|sc| sc.sources.get_mut(idx))
    {
        let cw = canvas_rect.width().max(1.0);
        let ch = canvas_rect.height().max(1.0);
        match mode {
            DragMode::Move(prev) => {
                let dx = (pos.x - prev.x) / cw;
                let dy = (pos.y - prev.y) / ch;
                src.rect = clamp_rect([src.rect[0] + dx, src.rect[1] + dy, src.rect[2], src.rect[3]]);
                app.live_studio.drag = Some((idx, DragMode::Move(pos)));
                changed = true;
            }
            DragMode::Resize => {
                let nw = ((pos.x - canvas_rect.left()) / cw - src.rect[0]).clamp(0.08, 1.0);
                let nh = ((pos.y - canvas_rect.top()) / ch - src.rect[1]).clamp(0.08, 1.0);
                src.rect = clamp_rect([src.rect[0], src.rect[1], nw, nh]);
                changed = true;
            }
        }
    }

    if resp.drag_stopped() {
        app.live_studio.drag = None;
    }

    if changed {
        let _ = app.settings.save();
    }
}

fn bottom_dock(ui: &mut egui::Ui, app: &mut ConsLabApp, height: f32) {
    let col_w = ((ui.available_width() - 24.0) / 3.0).max(150.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui(vec2(col_w, height), |ui| scenes_panel(ui, app));
        ui.separator();
        ui.allocate_ui(vec2(col_w, height), |ui| sources_panel(ui, app));
        ui.separator();
        ui.allocate_ui(vec2(col_w, height), |ui| audio_mixer_panel(ui, app));
    });
}

fn scenes_panel(ui: &mut egui::Ui, app: &mut ConsLabApp) {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Scenes")).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can_del = app.settings.live_scenes.len() > 1;
            if ui
                .add_enabled(can_del, egui::Button::new("−").small())
                .clicked()
            {
                app.settings.live_scenes.remove(app.live_studio.active_scene);
                app.live_studio.active_scene = app
                    .live_studio
                    .active_scene
                    .min(app.settings.live_scenes.len().saturating_sub(1));
                app.live_studio.selected_source = None;
                changed = true;
            }
            if ui
                .add_enabled(
                    app.settings.live_scenes.len() < MAX_SCENES,
                    egui::Button::new("+").small(),
                )
                .clicked()
            {
                add_new_scene(app);
            }
        });
    });

    egui::ScrollArea::vertical()
        .id_salt("live-scenes-scroll")
        .show(ui, |ui| {
            for idx in 0..app.settings.live_scenes.len() {
                let selected = idx == app.live_studio.active_scene;
                let name = app.settings.live_scenes[idx].name.clone();
                if ui.selectable_label(selected, name).clicked() && !selected {
                    app.live_studio.active_scene = idx;
                    app.live_studio.selected_source = None;
                }
            }
        });

    if changed {
        let _ = app.settings.save();
    }
}

fn sources_panel(ui: &mut egui::Ui, app: &mut ConsLabApp) {
    let mut changed = false;
    let scene_idx = app.live_studio.active_scene;

    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Sources")).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let count = app
                .settings
                .live_scenes
                .get(scene_idx)
                .map_or(0, |s| s.sources.len());
            if ui
                .add_enabled(
                    count < MAX_SOURCES_PER_SCENE,
                    egui::Button::new("+").small(),
                )
                .on_hover_text(tr("Add Source"))
                .clicked()
            {
                open_add_modal(app, AddTab::Screen);
            }
            if let Some(sel) = app.live_studio.selected_source
                && sel < count
            {
                if ui.small_button("×").clicked() {
                    app.settings.live_scenes[scene_idx].sources.remove(sel);
                    app.live_studio.selected_source = None;
                    changed = true;
                } else if sel + 1 < count && ui.small_button("↑").clicked() {
                    app.settings.live_scenes[scene_idx]
                        .sources
                        .swap(sel, sel + 1);
                    app.live_studio.selected_source = Some(sel + 1);
                    changed = true;
                } else if sel > 0 && ui.small_button("↓").clicked() {
                    app.settings.live_scenes[scene_idx]
                        .sources
                        .swap(sel, sel - 1);
                    app.live_studio.selected_source = Some(sel - 1);
                    changed = true;
                }
            }
        });
    });

    egui::ScrollArea::vertical()
        .id_salt("live-sources-scroll")
        .show(ui, |ui| {
            let Some(sc) = app.settings.live_scenes.get_mut(scene_idx) else {
                return;
            };
            // Topmost layer listed first (OBS convention).
            for idx in (0..sc.sources.len()).rev() {
                let selected = app.live_studio.selected_source == Some(idx);
                ui.horizontal(|ui| {
                    let vis_txt = if sc.sources[idx].visible { "●" } else { "○" };
                    if ui.small_button(vis_txt).clicked() {
                        sc.sources[idx].visible = !sc.sources[idx].visible;
                        changed = true;
                    }
                    if ui
                        .selectable_label(selected, &sc.sources[idx].label)
                        .clicked()
                    {
                        app.live_studio.selected_source = Some(idx);
                    }
                });
            }
        });

    if changed {
        let _ = app.settings.save();
    }
}

fn audio_mixer_panel(ui: &mut egui::Ui, app: &mut ConsLabApp) {
    ui.label(RichText::new(tr("Audio Mixer")).strong());
    let scene_idx = app.live_studio.active_scene;
    let mut changed = false;

    egui::ScrollArea::vertical()
        .id_salt("live-mixer-scroll")
        .show(ui, |ui| {
            let Some(sc) = app.settings.live_scenes.get_mut(scene_idx) else {
                return;
            };
            let mut cap_i = 0usize;
            let mut any_audio = false;
            for src in &mut sc.sources {
                let is_cap = matches!(src.kind, LiveSourceKind::Capture(_));
                let live_levels = if is_cap {
                    let lv = app
                        .live_studio
                        .capture
                        .as_ref()
                        .map(|c| c.live(cap_i).levels)
                        .unwrap_or_default();
                    cap_i += 1;
                    lv
                } else {
                    Vec::new()
                };
                if !src.kind.is_audio() {
                    continue;
                }
                any_audio = true;
                ui.horizontal(|ui| {
                    let icon = if src.muted {
                        Icon::MuteAudio
                    } else {
                        Icon::Speaker
                    };
                    if crate::widgets::icon_button_ex(ui, icon, tr("Mute"), src.muted, true)
                        .clicked()
                    {
                        src.muted = !src.muted;
                        changed = true;
                    }
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(&src.label);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .selectable_label(src.to_vod, RichText::new("VOD").small())
                                        .on_hover_text(tr("Include in VOD Recording"))
                                        .clicked()
                                    {
                                        src.to_vod = !src.to_vod;
                                        changed = true;
                                    }
                                    if ui
                                        .selectable_label(
                                            src.to_stream,
                                            RichText::new("STRM").small(),
                                        )
                                        .on_hover_text(tr("Include in Live Stream"))
                                        .clicked()
                                    {
                                        src.to_stream = !src.to_stream;
                                        changed = true;
                                    }
                                },
                            );
                        });
                        let peak = live_levels.into_iter().fold(0.0f32, f32::max);
                        let (r, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                        ui.painter().rect_filled(r, 2.0, Color32::from_gray(25));
                        let w = r.width() * peak.clamp(0.0, 1.0);
                        if w > 0.5 {
                            let fill = Rect::from_min_size(r.min, vec2(w, r.height()));
                            ui.painter()
                                .rect_filled(fill, 2.0, Color32::from_rgb(40, 185, 70));
                        }
                    });
                });
            }
            if !any_audio {
                ui.label(
                    RichText::new(tr("No audio sources in this scene."))
                        .small()
                        .color(theme::text_disabled()),
                );
            }
        });

    if changed {
        let _ = app.settings.save();
    }
}

fn open_add_modal(app: &mut ConsLabApp, tab: AddTab) {
    let found = discover_sources(&app.settings.capture.defaults, tab);
    app.live_studio.add_dialog = Some(AddDialog {
        tab,
        found,
        matte_rgb: [24, 28, 38],
        banner_text: "ConsLab Live".to_string(),
    });
}

fn discover_sources(defaults: &CaptureDefaults, tab: AddTab) -> Vec<CaptureSource> {
    match tab {
        AddTab::Screen => display_sources(defaults, &|n| trf!("Screen {}", n)),
        AddTab::Window => window_sources(defaults),
        AddTab::Camera => camera_sources(defaults),
        AddTab::Audio => audio_sources(defaults, tr("Computer sound")),
        AddTab::Overlay => Vec::new(),
    }
}

fn add_source_modal(ctx: &egui::Context, app: &mut ConsLabApp) {
    let Some(current_tab) = app.live_studio.add_dialog.as_ref().map(|d| d.tab) else {
        return;
    };
    let mut open = true;
    let mut switch_tab = None;
    let mut add_capture: Option<CaptureSource> = None;
    let mut add_overlay: Option<(String, LiveSourceKind)> = None;

    crate::floating::Window::new(tr("Add Live Source"))
        .id(egui::Id::new("live-studio-add-source"))
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                for (t, name) in [
                    (AddTab::Screen, tr("Screen")),
                    (AddTab::Window, tr("Window")),
                    (AddTab::Camera, tr("Camera")),
                    (AddTab::Audio, tr("Audio")),
                    (AddTab::Overlay, tr("Overlay")),
                ] {
                    if crate::widgets::tab_button(ui, name, t == current_tab, true, 76.0).clicked()
                        && t != current_tab
                    {
                        switch_tab = Some(t);
                    }
                }
            });
            ui.separator();

            let Some(dlg) = app.live_studio.add_dialog.as_mut() else {
                return;
            };
            if dlg.tab == AddTab::Overlay {
                ui.horizontal(|ui| {
                    ui.label(tr("Text Banner:"));
                    ui.text_edit_singleline(&mut dlg.banner_text);
                });
                if ui.button(tr("Add Text Banner")).clicked() && !dlg.banner_text.trim().is_empty()
                {
                    add_overlay = Some((
                        dlg.banner_text.trim().to_string(),
                        LiveSourceKind::TextBanner(dlg.banner_text.trim().to_string()),
                    ));
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(tr("Background Color:"));
                    ui.color_edit_button_srgb(&mut dlg.matte_rgb);
                    if ui.button(tr("Add Color Background")).clicked() {
                        add_overlay = Some((
                            tr("Background").to_string(),
                            LiveSourceKind::ColorMatte(dlg.matte_rgb),
                        ));
                    }
                });
            } else if dlg.found.is_empty() {
                ui.label(RichText::new(tr("None found.")).color(theme::text_disabled()));
            } else {
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for src in &dlg.found {
                            if ui.button(&src.name).clicked() {
                                add_capture = Some(src.clone());
                            }
                        }
                    });
            }
        });

    if let Some(tab) = switch_tab {
        open_add_modal(app, tab);
    }
    if let Some(cs) = add_capture {
        let is_cam = matches!(cs.kind, bv_engine::SourceKind::Camera { .. });
        let rect = if is_cam {
            [0.70, 0.66, 0.27, 0.29]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
        let label = cs.name.clone();
        push_scene_source(app, label, LiveSourceKind::Capture(cs), rect);
        open = false;
    }
    if let Some((label, kind)) = add_overlay {
        let rect = if matches!(kind, LiveSourceKind::TextBanner(_)) {
            [0.05, 0.82, 0.90, 0.12]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
        push_scene_source(app, label, kind, rect);
        open = false;
    }
    if !open {
        app.live_studio.add_dialog = None;
    }
}

fn push_scene_source(
    app: &mut ConsLabApp,
    label: String,
    kind: LiveSourceKind,
    rect: [f32; 4],
) {
    let scene_idx = app.live_studio.active_scene;
    let id = app.live_studio.alloc_id(&app.settings.live_scenes);
    if let Some(sc) = app.settings.live_scenes.get_mut(scene_idx) {
        sc.sources.push(SceneSource {
            id,
            label,
            kind,
            rect: clamp_rect(rect),
            visible: true,
            muted: false,
            opacity: 1.0,
            to_stream: true,
            to_vod: true,
        });
        app.live_studio.selected_source = Some(sc.sources.len() - 1);
        let _ = app.settings.save();
    }
}

/// Drains live PCM from all unmuted audio sources routed to Stream (`to_stream`),
/// mixes them, and sends the stereo 48 kHz block to `LiveStreamer`.
fn push_live_audio(app: &mut ConsLabApp) {
    let Some(streamer) = app.live_studio.streamer.as_ref() else {
        return;
    };
    let Some(cap) = app.live_studio.capture.as_ref() else {
        return;
    };
    let Some(scene) = app.settings.live_scenes.get(app.live_studio.active_scene) else {
        return;
    };

    let mut blocks: Vec<Vec<f32>> = Vec::new();
    let mut cap_i = 0usize;
    for src in &scene.sources {
        if matches!(src.kind, LiveSourceKind::Capture(_)) {
            let pcm = cap.drain_audio(cap_i);
            if src.kind.is_audio() && !src.muted && src.to_stream && !pcm.is_empty() {
                blocks.push(pcm);
            }
            cap_i += 1;
        }
    }
    if !blocks.is_empty() {
        let mixed = mix_audio_blocks(&blocks);
        if !mixed.is_empty() {
            streamer.push_audio(&mixed);
        }
    }
}

/// Mixes multiple interleaved stereo f32 blocks by summing and clamping to `[-1.0, 1.0]`.
pub(crate) fn mix_audio_blocks(blocks: &[Vec<f32>]) -> Vec<f32> {
    let max_len = blocks.iter().map(Vec::len).max().unwrap_or(0);
    if max_len == 0 {
        return Vec::new();
    }
    let mut out = vec![0.0f32; max_len];
    for block in blocks {
        for (dst, &src) in out.iter_mut().zip(block.iter()) {
            *dst += src;
        }
    }
    for sample in &mut out {
        *sample = sample.clamp(-1.0, 1.0);
    }
    out
}

/// Composites the active scene's visible layers into RGBA8 and feeds `LiveStreamer`.
fn push_composited_frame(app: &mut ConsLabApp) {
    let Some(streamer) = app.live_studio.streamer.as_ref() else {
        return;
    };
    let scene_idx = app.live_studio.active_scene;
    let Some(scene) = app.settings.live_scenes.get(scene_idx) else {
        return;
    };
    let (w, h, _, _) = app.settings.stream_profile.quality.params();

    let mut pictures: HashMap<u64, (u32, u32, std::sync::Arc<Vec<u8>>)> = HashMap::new();
    let mut cap_i = 0usize;
    for src in &scene.sources {
        if matches!(src.kind, LiveSourceKind::Capture(_)) {
            if src.visible
                && let Some(cap) = app.live_studio.capture.as_ref()
                && let Some(pic) = cap.live_full_frame(cap_i).or_else(|| cap.live(cap_i).picture)
            {
                pictures.insert(src.id, pic);
            }
            cap_i += 1;
        }
    }

    let rgba = compose_scene_rgba(w, h, scene, &pictures);
    streamer.push_video_rgba(w, h, &rgba);
}

/// Software-composites visible scene layers into an RGBA8 buffer of `w × h`.
pub(crate) fn compose_scene_rgba(
    w: u32,
    h: u32,
    scene: &LiveScene,
    bgra_pictures: &HashMap<u64, (u32, u32, std::sync::Arc<Vec<u8>>)>,
) -> Vec<u8> {
    let mut frame = vec![0u8; (w * h * 4) as usize];
    for px in frame.chunks_exact_mut(4) {
        px[3] = 255;
    }

    for src in &scene.sources {
        if !src.visible || !src.kind.is_visual() {
            continue;
        }
        let nr = clamp_rect(src.rect);
        let x0 = (nr[0] * w as f32).round().max(0.0) as u32;
        let y0 = (nr[1] * h as f32).round().max(0.0) as u32;
        let x1 = ((nr[0] + nr[2]) * w as f32).round().min(w as f32) as u32;
        let y1 = ((nr[1] + nr[3]) * h as f32).round().min(h as f32) as u32;
        let rw = x1.saturating_sub(x0).max(1);
        let rh = y1.saturating_sub(y0).max(1);
        let alpha = src.opacity.clamp(0.0, 1.0);

        match &src.kind {
            LiveSourceKind::ColorMatte([r, g, b]) => {
                for y in y0..y1 {
                    for x in x0..x1 {
                        let idx = ((y * w + x) * 4) as usize;
                        blend_pixel(&mut frame[idx..idx + 4], *r, *g, *b, alpha);
                    }
                }
            }
            LiveSourceKind::TextBanner(_) => {
                for y in y0..y1 {
                    for x in x0..x1 {
                        let idx = ((y * w + x) * 4) as usize;
                        blend_pixel(&mut frame[idx..idx + 4], 17, 19, 23, 0.82 * alpha);
                    }
                }
            }
            LiveSourceKind::Capture(_) => {
                if let Some((pw, ph, bgra)) = bgra_pictures.get(&src.id)
                    && *pw > 0
                    && *ph > 0
                {
                    let needed = (*pw as usize).saturating_mul(*ph as usize).saturating_mul(4);
                    if bgra.len() < needed {
                        continue;
                    }
                    if x0 == 0
                        && y0 == 0
                        && x1 == w
                        && y1 == h
                        && *pw == w
                        && *ph == h
                        && alpha >= 0.999
                    {
                        for (dst, src_px) in frame.chunks_exact_mut(4).zip(bgra.chunks_exact(4)) {
                            dst[0] = src_px[2];
                            dst[1] = src_px[1];
                            dst[2] = src_px[0];
                            dst[3] = 255;
                        }
                    } else if *pw == rw && *ph == rh {
                        for y in y0..y1 {
                            let sy = y - y0;
                            for x in x0..x1 {
                                let sx = x - x0;
                                let si = ((sy * *pw + sx) * 4) as usize;
                                let di = ((y * w + x) * 4) as usize;
                                blend_pixel(
                                    &mut frame[di..di + 4],
                                    bgra[si + 2],
                                    bgra[si + 1],
                                    bgra[si],
                                    alpha,
                                );
                            }
                        }
                    } else {
                        let downscaling = *pw > rw || *ph > rh;
                        let opaque = alpha >= 0.999;
                        for y in y0..y1 {
                            let dy = y - y0;
                            for x in x0..x1 {
                                let dx = x - x0;
                                let [r, g, b] = if downscaling {
                                    sample_area_box(bgra, (*pw, *ph), (dx, dy), (rw, rh))
                                } else {
                                    sample_bilinear(bgra, (*pw, *ph), (dx, dy), (rw, rh))
                                };
                                let di = ((y * w + x) * 4) as usize;
                                if opaque {
                                    frame[di] = r;
                                    frame[di + 1] = g;
                                    frame[di + 2] = b;
                                    frame[di + 3] = 255;
                                } else {
                                    blend_pixel(&mut frame[di..di + 4], r, g, b, alpha);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    frame
}

fn sample_area_box(bgra: &[u8], src: (u32, u32), xy: (u32, u32), dst: (u32, u32)) -> [u8; 3] {
    let ((pw, ph), (dx, dy), (rw, rh)) = (src, xy, dst);
    let x0 = (dx * pw / rw).min(pw - 1);
    let y0 = (dy * ph / rh).min(ph - 1);
    let x1 = ((dx + 1) * pw).div_ceil(rw).clamp(x0 + 1, pw);
    let y1 = ((dy + 1) * ph).div_ceil(rh).clamp(y0 + 1, ph);
    // Cap per-axis footprint samples so extreme downscales stay bounded.
    let step_x = ((x1 - x0) / 8).max(1);
    let step_y = ((y1 - y0) / 8).max(1);
    let (mut sr, mut sg, mut sb, mut count) = (0u32, 0u32, 0u32, 0u32);
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let i = ((y * pw + x) * 4) as usize;
            if i + 2 < bgra.len() {
                sr += u32::from(bgra[i + 2]);
                sg += u32::from(bgra[i + 1]);
                sb += u32::from(bgra[i]);
                count += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    if count == 0 {
        return [0, 0, 0];
    }
    [(sr / count) as u8, (sg / count) as u8, (sb / count) as u8]
}

fn sample_bilinear(bgra: &[u8], src: (u32, u32), xy: (u32, u32), dst: (u32, u32)) -> [u8; 3] {
    let ((pw, ph), (dx, dy), (rw, rh)) = (src, xy, dst);
    let fx = (((dx as f32 + 0.5) * pw as f32 / rw as f32) - 0.5).clamp(0.0, (pw - 1) as f32);
    let fy = (((dy as f32 + 0.5) * ph as f32 / rh as f32) - 0.5).clamp(0.0, (ph - 1) as f32);
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(pw - 1);
    let y1 = (y0 + 1).min(ph - 1);
    let wx = fx - x0 as f32;
    let wy = fy - y0 as f32;
    let w00 = (1.0 - wx) * (1.0 - wy);
    let w10 = wx * (1.0 - wy);
    let w01 = (1.0 - wx) * wy;
    let w11 = wx * wy;
    let i00 = ((y0 * pw + x0) * 4) as usize;
    let i10 = ((y0 * pw + x1) * 4) as usize;
    let i01 = ((y1 * pw + x0) * 4) as usize;
    let i11 = ((y1 * pw + x1) * 4) as usize;
    let r = f32::from(bgra[i00 + 2]) * w00
        + f32::from(bgra[i10 + 2]) * w10
        + f32::from(bgra[i01 + 2]) * w01
        + f32::from(bgra[i11 + 2]) * w11;
    let g = f32::from(bgra[i00 + 1]) * w00
        + f32::from(bgra[i10 + 1]) * w10
        + f32::from(bgra[i01 + 1]) * w01
        + f32::from(bgra[i11 + 1]) * w11;
    let b = f32::from(bgra[i00]) * w00
        + f32::from(bgra[i10]) * w10
        + f32::from(bgra[i01]) * w01
        + f32::from(bgra[i11]) * w11;
    [r.round() as u8, g.round() as u8, b.round() as u8]
}

fn blend_pixel(dst: &mut [u8], r: u8, g: u8, b: u8, alpha: f32) {
    if alpha >= 0.999 {
        dst[0] = r;
        dst[1] = g;
        dst[2] = b;
        dst[3] = 255;
        return;
    }
    let inv = 1.0 - alpha;
    dst[0] = (f32::from(r) * alpha + f32::from(dst[0]) * inv).round() as u8;
    dst[1] = (f32::from(g) * alpha + f32::from(dst[1]) * inv).round() as u8;
    dst[2] = (f32::from(b) * alpha + f32::from(dst[2]) * inv).round() as u8;
    dst[3] = 255;
}

fn bgra_to_color_image(w: u32, h: u32, bgra: &[u8]) -> Option<egui::ColorImage> {
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if w == 0 || h == 0 || bgra.len() < expected {
        return None;
    }
    let mut rgba = vec![0u8; expected];
    for (dst, src) in rgba
        .chunks_exact_mut(4)
        .zip(bgra[..expected].chunks_exact(4))
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        &rgba,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_bgra_to_opaque_rgba_and_rejects_short_buffers() {
        assert!(bgra_to_color_image(0, 1, &[0, 0, 0, 0]).is_none());
        assert!(bgra_to_color_image(2, 2, &[0, 0, 0, 0]).is_none());
        let img = bgra_to_color_image(2, 1, &[10, 20, 30, 0, 40, 50, 60, 128]).expect("image");
        assert_eq!(img.size, [2, 1]);
        assert_eq!(img.pixels[0], Color32::from_rgba_unmultiplied(30, 20, 10, 255));
        assert_eq!(img.pixels[1], Color32::from_rgba_unmultiplied(60, 50, 40, 255));
    }

    #[test]
    fn downscales_bgra_layer_with_area_averaging() {
        // 4x2 alternating BGRA pattern downscaled into 2x2 RGBA -> averaged mid-gray pixels.
        let mut bgra = Vec::with_capacity(4 * 2 * 4);
        for _y in 0..2 {
            bgra.extend_from_slice(&[0, 0, 0, 255, 200, 100, 50, 255, 0, 0, 0, 255, 200, 100, 50, 255]);
        }
        let scene = LiveScene {
            id: 1,
            name: "Main".into(),
            sources: vec![SceneSource {
                id: 10,
                label: "Cap".into(),
                kind: LiveSourceKind::Capture(CaptureSource {
                    kind: bv_engine::SourceKind::Display {
                        name: "Cap".into(),
                    },
                    name: "Cap".into(),
                    muted: false,
                    width: 4,
                    height: 2,
                    rate: bv_core::FrameRate::FPS_30,
                    video_codec: bv_engine::CaptureVideoCodec::Avc,
                    video_quality: bv_engine::CaptureQuality::Medium,
                    channels: 2,
                    sample_rate: 48_000,
                    audio_codec: bv_engine::CaptureAudioCodec::Aac,
                    audio_quality: bv_engine::CaptureQuality::Medium,
                }),
                rect: [0.0, 0.0, 1.0, 1.0],
                visible: true,
                muted: false,
                opacity: 1.0,
                to_stream: true,
                to_vod: true,
            }],
        };
        let mut pics = HashMap::new();
        pics.insert(10, (4, 2, std::sync::Arc::new(bgra)));
        let out = compose_scene_rgba(2, 2, &scene, &pics);
        // R average: (0 + 50)/2 = 25, G: (0 + 100)/2 = 50, B: (0 + 200)/2 = 100.
        assert_eq!(&out[0..4], &[25, 50, 100, 255]);
        assert_eq!(&out[4..8], &[25, 50, 100, 255]);
    }

    #[test]
    fn clamps_normalized_rects_inside_canvas() {
        assert_eq!(clamp_rect([-0.5, 0.9, 0.5, 0.5]), [0.0, 0.5, 0.5, 0.5]);
        assert_eq!(clamp_rect([0.2, 0.2, 0.01, 2.0]), [0.2, 0.0, 0.08, 1.0]);
    }

    #[test]
    fn composes_color_matte_and_capture_layers() {
        let scene = LiveScene {
            id: 1,
            name: "Main".into(),
            sources: vec![SceneSource {
                id: 10,
                label: "Bg".into(),
                kind: LiveSourceKind::ColorMatte([10, 20, 30]),
                rect: [0.0, 0.0, 1.0, 1.0],
                visible: true,
                muted: false,
                opacity: 1.0,
                to_stream: true,
                to_vod: true,
            }],
        };
        let out = compose_scene_rgba(4, 4, &scene, &HashMap::new());
        assert_eq!(&out[0..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn mixes_and_clamps_audio_blocks() {
        let mixed = mix_audio_blocks(&[vec![0.6, -0.7, 0.2], vec![0.7, -0.6]]);
        assert!((mixed[0] - 1.0).abs() < 1e-6);
        assert!((mixed[1] + 1.0).abs() < 1e-6);
        assert!((mixed[2] - 0.2).abs() < 1e-6);
    }
}
