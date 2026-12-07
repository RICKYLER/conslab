//! In-App AI Video Copilot coordinator: persistent provider settings,
//! separate user credentials storage, non-blocking background worker for LLM
//! tool-calling & Whisper transcription, and staged Preview-Before-Apply state.

pub(crate) mod providers;
pub(crate) mod transcribe;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use bv_core::Tick;
use bv_engine::{MediaSenseReport, SilenceOptions, analyze_media_sync};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::agents::plan_stage::{
    PendingEditPlan, StagedSession, format_duration_short,
};
use crate::agents::tools;
use crate::agents::tools::sense::{clip_silence_to_timeline, plan_silence_cuts_for_clip};
use crate::app::ConsLabApp;
use crate::egui;
use providers::{AiProvider, ChatImage, LlmTurnOutput, ToolCallRequest, ToolResultMsg, TurnMessage};
use transcribe::{WhisperConfig, build_caption_calls, transcribe_media};

const MAX_TOOL_ROUNDS: usize = 12;

/// Persistent AI Copilot preferences (safe to store in `interface.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AiCopilotSettings {
    #[serde(default)]
    pub provider: AiProvider,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub endpoint_override: String,
    #[serde(default)]
    pub remember_key: bool,
    #[serde(default)]
    pub silence_threshold_db: f32,
    #[serde(default = "default_min_silence_ms")]
    pub min_silence_ms: u32,
    #[serde(default = "default_pad_ms")]
    pub pad_ms: u32,
    #[serde(default = "default_true")]
    pub ripple_cuts: bool,
    #[serde(default)]
    pub whisper_cli_path: String,
    #[serde(default)]
    pub whisper_model_path: String,
    #[serde(default)]
    pub whisper_api_url: String,
    #[serde(default)]
    pub whisper_api_model: String,
    #[serde(default)]
    pub whisper_language: String,
}

fn default_min_silence_ms() -> u32 {
    450
}
fn default_pad_ms() -> u32 {
    80
}
fn default_true() -> bool {
    true
}

impl Default for AiCopilotSettings {
    fn default() -> Self {
        Self {
            provider: AiProvider::Ollama,
            model: AiProvider::Ollama.default_model().into(),
            endpoint_override: String::new(),
            remember_key: false,
            silence_threshold_db: -38.0,
            min_silence_ms: 450,
            pad_ms: 80,
            ripple_cuts: true,
            whisper_cli_path: String::new(),
            whisper_model_path: String::new(),
            whisper_api_url: String::new(),
            whisper_api_model: "whisper-1".into(),
            whisper_language: "auto".into(),
        }
    }
}

impl AiCopilotSettings {
    pub(crate) fn silence_options(&self) -> SilenceOptions {
        SilenceOptions {
            threshold_db: self.silence_threshold_db.clamp(-70.0, -10.0),
            min_silence_ms: self.min_silence_ms.clamp(150, 5000),
            pad_ms: self.pad_ms.clamp(0, 500),
            hop_ms: 20,
        }
    }
}

/// Separate credentials file stored beside `interface.json` (`ai-credentials.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct AiCredentials {
    #[serde(default)]
    pub gemini_key: String,
    #[serde(default)]
    pub openai_key: String,
    #[serde(default)]
    pub anthropic_key: String,
    #[serde(default)]
    pub whisper_key: String,
}

impl AiCredentials {
    pub fn key_for(&self, provider: AiProvider) -> &str {
        match provider {
            AiProvider::Ollama => "",
            AiProvider::Gemini => &self.gemini_key,
            AiProvider::OpenAiCompatible => &self.openai_key,
            AiProvider::Anthropic => &self.anthropic_key,
        }
    }

    pub fn key_for_mut(&mut self, provider: AiProvider) -> Option<&mut String> {
        match provider {
            AiProvider::Ollama => None,
            AiProvider::Gemini => Some(&mut self.gemini_key),
            AiProvider::OpenAiCompatible => Some(&mut self.openai_key),
            AiProvider::Anthropic => Some(&mut self.anthropic_key),
        }
    }
}

fn credentials_path() -> Option<PathBuf> {
    Some(
        bv_platform::config_dir()?
            .join("ConsLab")
            .join("ai-credentials.json"),
    )
}

pub(crate) fn load_credentials() -> AiCredentials {
    let Some(path) = credentials_path() else {
        return AiCredentials::default();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return AiCredentials::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub(crate) fn save_credentials(creds: &AiCredentials, remember: bool) {
    let Some(path) = credentials_path() else {
        return;
    };
    if !remember {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(creds) {
        let _ = crate::safe_file::write(&path, json.as_bytes());
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ChatAuthor {
    User,
    Assistant,
    System,
}

#[derive(Clone, Debug)]
pub(crate) struct ChatEntry {
    pub author: ChatAuthor,
    pub text: String,
    pub tool_trace: Vec<String>,
    pub plan_id: Option<u64>,
}

enum WorkerEvent {
    ToolBatch {
        calls: Vec<ToolCallRequest>,
    },
    LlmDone {
        text: String,
        trace: Vec<String>,
    },
    LocalPlanReady {
        message: String,
        calls: Vec<crate::agents::plan_stage::PlannedToolCall>,
        headline: String,
    },
    OllamaModels(Result<Vec<String>, String>),
    Error(String),
}

struct ActiveJob {
    rx: mpsc::Receiver<WorkerEvent>,
    tool_tx: Option<mpsc::Sender<Vec<ToolResultMsg>>>,
    cancel: Arc<AtomicBool>,
    _handle: JoinHandle<()>,
    status_label: String,
}

/// Live UI + worker state for the AI Copilot dock panel on [`ConsLabApp`].
pub struct AiCopilotState {
    pub(crate) entries: Vec<ChatEntry>,
    pub(crate) plans: Vec<PendingEditPlan>,
    pub(crate) prompt_input: String,
    pub(crate) include_vision_frame: bool,
    pub(crate) settings_open: bool,
    pub(crate) creds: AiCredentials,
    creds_loaded: bool,
    pub(crate) ollama_models: Vec<String>,
    pub(crate) ollama_status: Option<String>,
    next_plan_id: u64,
    active_job: Option<ActiveJob>,
    staged_session: Option<StagedSession>,
}

impl std::fmt::Debug for AiCopilotState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiCopilotState")
            .field("entries", &self.entries.len())
            .field("plans", &self.plans.len())
            .field("busy", &self.active_job.is_some())
            .finish()
    }
}

impl Default for AiCopilotState {
    fn default() -> Self {
        Self {
            entries: vec![ChatEntry {
                author: ChatAuthor::System,
                text: "AI Copilot is ready. Try one-click Silence Cut or Beat Markers locally for free, or connect Ollama / Gemini / OpenAI / Claude in Settings.".into(),
                tool_trace: Vec::new(),
                plan_id: None,
            }],
            plans: Vec::new(),
            prompt_input: String::new(),
            include_vision_frame: true,
            settings_open: false,
            creds: AiCredentials::default(),
            creds_loaded: false,
            ollama_models: Vec::new(),
            ollama_status: None,
            next_plan_id: 1,
            active_job: None,
            staged_session: None,
        }
    }
}

impl AiCopilotState {
    pub(crate) fn ensure_creds_loaded(&mut self) {
        if !self.creds_loaded {
            self.creds = load_credentials();
            self.creds_loaded = true;
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.active_job.is_some()
    }

    pub(crate) fn busy_label(&self) -> Option<&str> {
        self.active_job.as_ref().map(|j| j.status_label.as_str())
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(job) = self.active_job.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.staged_session = None;
    }

    pub(crate) fn alloc_plan_id(&mut self) -> u64 {
        let id = self.next_plan_id;
        self.next_plan_id = self.next_plan_id.saturating_add(1);
        id
    }
}

/// Builds a concise prompt context summarizing current tracks, clips, cursor, and selection.
fn build_timeline_context(app: &ConsLabApp) -> String {
    let p = app.project();
    let mut tracks_summary = Vec::new();
    for (idx, t) in p.tracks.iter().enumerate() {
        tracks_summary.push(json!({
            "index": idx,
            "kind": format!("{:?}", t.kind),
            "name": t.name,
            "events": t.clips.iter().take(24).map(|c| json!({
                "id": c.id.0,
                "media": c.media.0,
                "name": p.media(c.media).map(|m| m.name.as_str()).unwrap_or(""),
                "start": (c.start.as_seconds_f64() * 100.0).round() / 100.0,
                "end": (c.end().as_seconds_f64() * 100.0).round() / 100.0,
            })).collect::<Vec<_>>(),
        }));
    }
    json!({
        "cursor_secs": (app.cursor.as_seconds_f64() * 100.0).round() / 100.0,
        "selected_event_ids": app.selection.iter().map(|c| c.0).collect::<Vec<_>>(),
        "fps": format!("{}/{}", p.settings.frame_rate.num, p.settings.frame_rate.den),
        "tracks": tracks_summary,
    })
    .to_string()
}

fn system_prompt(context_json: &str) -> String {
    format!(
        "You are ConsLab's AI Video Editing Copilot. Use the provided tools to inspect the timeline, analyze audio (silence/beats with `analyze_clip_audio`), grab keyframes (`grab_timeline_keyframes`), and perform timeline edits (`split_event`, `cut_timeline_range`, `delete_events`, `trim_event`, `set_event`, `add_effect`, `set_transition`, `add_marker`, `add_generated_media`).\n\nRules:\n1) Inspect first (`analyze_clip_audio` / `list_events`) instead of guessing timestamps.\n2) All timeline edits you make run in a safe staged preview first — summarize clearly what you changed.\n3) Keep responses concise.\n\nCurrent timeline snapshot:\n{context_json}"
    )
}

impl ConsLabApp {
    /// Launches an AI Copilot prompt turn in the background with optional keyframe vision.
    pub(crate) fn copilot_send_prompt(&mut self, ctx: &egui::Context, prompt: String) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.copilot.is_busy() {
            return;
        }
        self.copilot.ensure_creds_loaded();
        self.copilot.entries.push(ChatEntry {
            author: ChatAuthor::User,
            text: prompt.clone(),
            tool_trace: Vec::new(),
            plan_id: None,
        });

        let mut images = Vec::new();
        if self.copilot.include_vision_frame {
            let mut args = Map::new();
            args.insert("width".into(), Value::from(640));
            if let Ok(out) = tools::call(self, "preview_frame", &args, true)
                && let Some(png) = out.image
            {
                images.push(ChatImage {
                    mime_type: "image/png".into(),
                    base64_data: crate::agents::base64(&png),
                });
            }
        }

        let cfg = &self.settings.ai_copilot;
        let provider = cfg.provider;
        let endpoint = cfg.endpoint_override.clone();
        let model = cfg.model.clone();
        let api_key = self.copilot.creds.key_for(provider).to_string();
        let sys = system_prompt(&build_timeline_context(self));
        let tool_defs = tools::list(true);

        self.copilot.staged_session = Some(StagedSession::new(self));

        let (ev_tx, ev_rx) = mpsc::channel();
        let (res_tx, res_rx) = mpsc::channel::<Vec<ToolResultMsg>>();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();
        let egui_ctx = ctx.clone();

        let handle = std::thread::Builder::new()
            .name("bv-ai-copilot".into())
            .spawn(move || {
                let mut messages = vec![TurnMessage::User {
                    text: prompt,
                    images,
                }];
                let mut trace = Vec::new();
                for _round in 0..MAX_TOOL_ROUNDS {
                    if cancel_bg.load(Ordering::Relaxed) {
                        return;
                    }
                    let turn: LlmTurnOutput = match providers::run_turn(
                        provider, &endpoint, &model, &api_key, &sys, &messages, &tool_defs,
                    ) {
                        Ok(t) => t,
                        Err(e) => {
                            let _ = ev_tx.send(WorkerEvent::Error(e));
                            egui_ctx.request_repaint();
                            return;
                        }
                    };
                    if turn.tool_calls.is_empty() {
                        let _ = ev_tx.send(WorkerEvent::LlmDone {
                            text: turn.assistant_text,
                            trace,
                        });
                        egui_ctx.request_repaint();
                        return;
                    }
                    for tc in &turn.tool_calls {
                        trace.push(tc.name.clone());
                    }
                    messages.push(TurnMessage::Assistant {
                        text: turn.assistant_text,
                        tool_calls: turn.tool_calls.clone(),
                    });
                    if ev_tx
                        .send(WorkerEvent::ToolBatch {
                            calls: turn.tool_calls,
                        })
                        .is_err()
                    {
                        return;
                    }
                    egui_ctx.request_repaint();
                    let Ok(results) = res_rx.recv() else {
                        return;
                    };
                    messages.push(TurnMessage::ToolResults(results));
                }
                let _ = ev_tx.send(WorkerEvent::LlmDone {
                    text: "Reached the maximum tool-call steps for this prompt.".into(),
                    trace,
                });
                egui_ctx.request_repaint();
            });

        match handle {
            Ok(h) => {
                self.copilot.active_job = Some(ActiveJob {
                    rx: ev_rx,
                    tool_tx: Some(res_tx),
                    cancel,
                    _handle: h,
                    status_label: format!("Thinking ({})...", provider.label()),
                });
            }
            Err(e) => {
                self.copilot.staged_session = None;
                self.copilot.entries.push(ChatEntry {
                    author: ChatAuthor::System,
                    text: format!("Could not start Copilot worker: {e}"),
                    tool_trace: Vec::new(),
                    plan_id: None,
                });
            }
        }
    }

    /// One-click local pure-Rust action: finds silence gaps on selected/all audio clips
    /// and opens a Preview Plan card (zero API cost).
    pub(crate) fn copilot_run_silence_cut(&mut self, ctx: &egui::Context) {
        if self.copilot.is_busy() {
            return;
        }
        let targets = collect_audio_clip_targets(self);
        if targets.is_empty() {
            self.copilot.entries.push(ChatEntry {
                author: ChatAuthor::System,
                text: "No unlocked clips with audio found on the timeline.".into(),
                tool_trace: Vec::new(),
                plan_id: None,
            });
            return;
        }
        let opts = self.settings.ai_copilot.silence_options();
        let ripple = self.settings.ai_copilot.ripple_cuts;
        let project_snap = self.project().clone();
        self.copilot.staged_session = Some(StagedSession::new(self));

        let (ev_tx, ev_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();
        let egui_ctx = ctx.clone();

        let Ok(handle) = std::thread::Builder::new()
            .name("bv-copilot-silence".into())
            .spawn(move || {
                let mut calls = Vec::new();
                let mut gap_count = 0usize;
                let mut saved_secs = 0.0f64;
                for cid in targets {
                    if cancel_bg.load(Ordering::Relaxed) {
                        return;
                    }
                    let Some(clip) = project_snap.clip(cid) else {
                        continue;
                    };
                    let Some(info) = project_snap.media(clip.media) else {
                        continue;
                    };
                    let Ok(report) = analyze_media_sync(info, 0, opts) else {
                        continue;
                    };
                    let tl_gaps: Vec<(f64, f64)> = report
                        .silences
                        .iter()
                        .filter_map(|g| {
                            clip_silence_to_timeline(
                                clip,
                                g.start.as_seconds_f64(),
                                g.end.as_seconds_f64(),
                            )
                        })
                        .collect();
                    for (s, e) in &tl_gaps {
                        saved_secs += (e - s).max(0.0);
                    }
                    gap_count += tl_gaps.len();
                    calls.extend(plan_silence_cuts_for_clip(&project_snap, cid, &tl_gaps, ripple));
                }
                if calls.is_empty() {
                    let _ = ev_tx.send(WorkerEvent::LocalPlanReady {
                        message: format!(
                            "Scanned audio locally at {:.0} dBFS threshold — no silent gaps >= {} ms found.",
                            opts.threshold_db, opts.min_silence_ms
                        ),
                        calls,
                        headline: "No silent gaps found".into(),
                    });
                } else {
                    let dur_label = format_duration_short(saved_secs);
                    let headline = format!(
                        "Found {gap_count} silent gap(s) (saving {dur_label})"
                    );
                    let _ = ev_tx.send(WorkerEvent::LocalPlanReady {
                        message: format!("{headline}. Review and click Apply to cut them as 1 undo step."),
                        calls,
                        headline,
                    });
                }
                egui_ctx.request_repaint();
            }) else {
            self.copilot.staged_session = None;
            return;
        };

        self.copilot.active_job = Some(ActiveJob {
            rx: ev_rx,
            tool_tx: None,
            cancel,
            _handle: handle,
            status_label: "Scanning audio for silence (local DSP)...".into(),
        });
    }

    /// One-click local pure-Rust beat marker generator using `MediaSense` + `LowFlux`.
    pub(crate) fn copilot_run_beat_markers(&mut self, ctx: &egui::Context) {
        if self.copilot.is_busy() {
            return;
        }
        let Some(cid) = collect_audio_clip_targets(self).into_iter().next() else {
            self.copilot.entries.push(ChatEntry {
                author: ChatAuthor::System,
                text: "Select or place an audio/video clip with audio first.".into(),
                tool_trace: Vec::new(),
                plan_id: None,
            });
            return;
        };
        let opts = self.settings.ai_copilot.silence_options();
        let project_snap = self.project().clone();
        self.copilot.staged_session = Some(StagedSession::new(self));

        let (ev_tx, ev_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let egui_ctx = ctx.clone();

        let Ok(handle) = std::thread::Builder::new()
            .name("bv-copilot-beats".into())
            .spawn(move || {
                let Some(clip) = project_snap.clip(cid) else {
                    let _ = ev_tx.send(WorkerEvent::Error("Clip missing.".into()));
                    egui_ctx.request_repaint();
                    return;
                };
                let Some(info) = project_snap.media(clip.media) else {
                    let _ = ev_tx.send(WorkerEvent::Error("Media missing.".into()));
                    egui_ctx.request_repaint();
                    return;
                };
                let report: MediaSenseReport = match analyze_media_sync(info, 0, opts) {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = ev_tx.send(WorkerEvent::Error(e));
                        egui_ctx.request_repaint();
                        return;
                    }
                };
                let rate = clip.rate.max(1e-6);
                let src_in = clip.source_in.as_seconds_f64();
                let src_end = src_in + clip.duration.as_seconds_f64() * rate;
                let mut calls = Vec::new();
                for (idx, b) in report.beats.iter().enumerate() {
                    if b.time_secs >= src_in && b.time_secs <= src_end {
                        let at = clip.start.as_seconds_f64() + (b.time_secs - src_in) / rate;
                        let mut args = Map::new();
                        args.insert("at".into(), Value::from(at));
                        args.insert("name".into(), Value::String(format!("Beat {}", idx + 1)));
                        calls.push(crate::agents::plan_stage::PlannedToolCall {
                            tool_name: "add_marker".into(),
                            args,
                            summary: format!("Beat {} at {at:.2}s", idx + 1),
                        });
                    }
                }
                let tempo = report
                    .tempo_bpm
                    .map(|t| format!(" (~{t:.0} BPM)"))
                    .unwrap_or_default();
                let headline = format!("Add {} beat marker(s){tempo}", calls.len());
                let _ = ev_tx.send(WorkerEvent::LocalPlanReady {
                    message: format!("{headline}."),
                    calls,
                    headline,
                });
                egui_ctx.request_repaint();
            }) else {
            self.copilot.staged_session = None;
            return;
        };

        self.copilot.active_job = Some(ActiveJob {
            rx: ev_rx,
            tool_tx: None,
            cancel,
            _handle: handle,
            status_label: "Detecting beats locally...".into(),
        });
    }

    /// Runs optional Whisper transcription and builds editable subtitle clips.
    pub(crate) fn copilot_run_auto_captions(&mut self, ctx: &egui::Context) {
        if self.copilot.is_busy() {
            return;
        }
        self.copilot.ensure_creds_loaded();
        let Some(cid) = collect_audio_clip_targets(self).into_iter().next() else {
            self.copilot.entries.push(ChatEntry {
                author: ChatAuthor::System,
                text: "Select or place an audio/video clip with speech first.".into(),
                tool_trace: Vec::new(),
                plan_id: None,
            });
            return;
        };
        let cfg = &self.settings.ai_copilot;
        let wcfg = WhisperConfig {
            cli_path: cfg.whisper_cli_path.clone(),
            model_path: cfg.whisper_model_path.clone(),
            api_url: cfg.whisper_api_url.clone(),
            api_model: cfg.whisper_api_model.clone(),
            api_key: if self.copilot.creds.whisper_key.is_empty() {
                self.copilot.creds.openai_key.clone()
            } else {
                self.copilot.creds.whisper_key.clone()
            },
            language: cfg.whisper_language.clone(),
        };
        let project_snap = self.project().clone();
        self.copilot.staged_session = Some(StagedSession::new(self));

        let (ev_tx, ev_rx) = mpsc::channel();
        let egui_ctx = ctx.clone();

        let Ok(handle) = std::thread::Builder::new()
            .name("bv-copilot-whisper".into())
            .spawn(move || {
                let Some(clip) = project_snap.clip(cid) else {
                    let _ = ev_tx.send(WorkerEvent::Error("Clip missing.".into()));
                    egui_ctx.request_repaint();
                    return;
                };
                let Some(info) = project_snap.media(clip.media) else {
                    let _ = ev_tx.send(WorkerEvent::Error("Media missing.".into()));
                    egui_ctx.request_repaint();
                    return;
                };
                let range = bv_core::TimeRange {
                    start: clip.source_in,
                    duration: Tick::from_seconds_f64(
                        (clip.duration.as_seconds_f64() * clip.rate.max(1e-6)).max(0.05),
                    ),
                };
                match transcribe_media(info, Some(range), &wcfg) {
                    Ok(segs) => {
                        let calls = build_caption_calls(
                            &project_snap,
                            &segs,
                            clip.start.as_seconds_f64(),
                            true,
                        );
                        let headline = format!("Generated {} timed caption(s)", segs.len());
                        let _ = ev_tx.send(WorkerEvent::LocalPlanReady {
                            message: format!("{headline}. Preview & click Apply to insert captions."),
                            calls,
                            headline,
                        });
                    }
                    Err(e) => {
                        let _ = ev_tx.send(WorkerEvent::Error(e));
                    }
                }
                egui_ctx.request_repaint();
            }) else {
            self.copilot.staged_session = None;
            return;
        };

        self.copilot.active_job = Some(ActiveJob {
            rx: ev_rx,
            tool_tx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            _handle: handle,
            status_label: "Transcribing speech with Whisper...".into(),
        });
    }

    pub(crate) fn copilot_refresh_ollama_models(&mut self, ctx: &egui::Context) {
        if self.copilot.is_busy() {
            return;
        }
        let endpoint = self.settings.ai_copilot.endpoint_override.clone();
        let (ev_tx, ev_rx) = mpsc::channel();
        let egui_ctx = ctx.clone();
        if let Ok(h) = std::thread::Builder::new()
            .name("bv-ollama-tags".into())
            .spawn(move || {
                let res = providers::fetch_ollama_models(&endpoint);
                let _ = ev_tx.send(WorkerEvent::OllamaModels(res));
                egui_ctx.request_repaint();
            })
        {
            self.copilot.active_job = Some(ActiveJob {
                rx: ev_rx,
                tool_tx: None,
                cancel: Arc::new(AtomicBool::new(false)),
                _handle: h,
                status_label: "Checking local Ollama models...".into(),
            });
        }
    }

    /// Pumps background worker messages on every UI frame; runs staged tool calls
    /// synchronously against `StagedSession` without touching the live timeline.
    pub(crate) fn copilot_tick(&mut self) {
        let mut finish = false;
        let mut pending_batches: Vec<Vec<ToolCallRequest>> = Vec::new();
        let mut done_llm: Option<(String, Vec<String>)> = None;
        let mut done_local: Option<(String, Vec<crate::agents::plan_stage::PlannedToolCall>, String)> =
            None;
        let mut ollama_res: Option<Result<Vec<String>, String>> = None;
        let mut err_msg: Option<String> = None;

        if let Some(job) = &self.copilot.active_job {
            while let Ok(ev) = job.rx.try_recv() {
                match ev {
                    WorkerEvent::ToolBatch { calls } => pending_batches.push(calls),
                    WorkerEvent::LlmDone { text, trace } => {
                        done_llm = Some((text, trace));
                        finish = true;
                    }
                    WorkerEvent::LocalPlanReady {
                        message,
                        calls,
                        headline,
                    } => {
                        done_local = Some((message, calls, headline));
                        finish = true;
                    }
                    WorkerEvent::OllamaModels(res) => {
                        ollama_res = Some(res);
                        finish = true;
                    }
                    WorkerEvent::Error(e) => {
                        err_msg = Some(e);
                        finish = true;
                    }
                }
            }
        }

        for calls in pending_batches {
            let mut results = Vec::with_capacity(calls.len());
            if let Some(mut session) = self.copilot.staged_session.take() {
                for tc in calls {
                    let out = session.call(self, &tc.name, &tc.args);
                    let msg = match out {
                        Ok(o) => ToolResultMsg {
                            call_id: tc.id,
                            name: tc.name,
                            output_json: o.value.to_string(),
                            is_error: false,
                            image: o.image.map(|png| ChatImage {
                                mime_type: "image/png".into(),
                                base64_data: crate::agents::base64(&png),
                            }),
                        },
                        Err(e) => ToolResultMsg {
                            call_id: tc.id,
                            name: tc.name,
                            output_json: json!({"error": e}).to_string(),
                            is_error: true,
                            image: None,
                        },
                    };
                    results.push(msg);
                }
                self.copilot.staged_session = Some(session);
            }
            if let Some(tx) = self
                .copilot
                .active_job
                .as_ref()
                .and_then(|j| j.tool_tx.as_ref())
            {
                let _ = tx.send(results);
            }
        }

        if let Some((text, trace)) = done_llm {
            let plan_id = if let Some(session) = self.copilot.staged_session.take()
                && !session.calls.is_empty()
            {
                let id = self.copilot.alloc_plan_id();
                let plan = session.into_plan(id, None);
                self.copilot.plans.push(plan);
                Some(id)
            } else {
                self.copilot.staged_session = None;
                None
            };
            self.copilot.entries.push(ChatEntry {
                author: ChatAuthor::Assistant,
                text,
                tool_trace: trace,
                plan_id,
            });
        }

        if let Some((message, calls, headline)) = done_local {
            let plan_id = if !calls.is_empty()
                && let Some(mut session) = self.copilot.staged_session.take()
            {
                for c in &calls {
                    let _ = session.call(self, &c.tool_name, &c.args);
                }
                let id = self.copilot.alloc_plan_id();
                let plan = session.into_plan(id, Some(headline));
                self.copilot.plans.push(plan);
                Some(id)
            } else {
                self.copilot.staged_session = None;
                None
            };
            self.copilot.entries.push(ChatEntry {
                author: ChatAuthor::Assistant,
                text: message,
                tool_trace: Vec::new(),
                plan_id,
            });
        }

        if let Some(res) = ollama_res {
            match res {
                Ok(list) => {
                    self.copilot.ollama_status =
                        Some(format!("Connected ({} local model(s))", list.len()));
                    self.copilot.ollama_models = list;
                }
                Err(e) => {
                    self.copilot.ollama_status = Some(e);
                }
            }
        }

        if let Some(e) = err_msg {
            self.copilot.staged_session = None;
            self.copilot.entries.push(ChatEntry {
                author: ChatAuthor::System,
                text: format!("Error: {e}"),
                tool_trace: Vec::new(),
                plan_id: None,
            });
        }

        if finish {
            self.copilot.active_job = None;
        }
    }
}

/// Returns selected unlocked audio/capable clips, or falls back to all unlocked
/// timeline clips whose media has an audio stream.
fn collect_audio_clip_targets(app: &ConsLabApp) -> Vec<bv_timeline::ClipId> {
    let p = app.project();
    let has_audio = |cid: bv_timeline::ClipId| -> bool {
        p.clip(cid).is_some_and(|c| {
            !c.locked
                && p.media(c.media)
                    .is_some_and(|m| m.audio_stream(0).is_some())
        })
    };
    let selected: Vec<_> = app
        .selection
        .iter()
        .copied()
        .filter(|&cid| has_audio(cid))
        .collect();
    if !selected.is_empty() {
        return selected;
    }
    p.clips()
        .filter(|(_, c)| has_audio(c.id))
        .map(|(_, c)| c.id)
        .collect()
}
