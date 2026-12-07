//! Optional local (`whisper-cli`) and cloud Whisper (`/v1/audio/transcriptions`)
//! transcription + timeline caption builder using ConsLab's built-in
//! `org.bananav.TitlesText` generator.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use bv_core::{Tick, TimeRange};
use bv_engine::{TranscriptSegment, TranscriptWord, extract_mono_16k_wav};
use bv_timeline::{MediaInfo, Project};
use serde_json::{Map, Value, json};

use crate::agents::plan_stage::PlannedToolCall;

const TITLES_GENERATOR_ID: &str = "org.bananav.TitlesText";

/// Configuration for optional speech-to-text transcription.
#[derive(Clone, Debug)]
pub(crate) struct WhisperConfig {
    pub cli_path: String,
    pub model_path: String,
    pub api_url: String,
    pub api_model: String,
    pub api_key: String,
    pub language: String,
}

/// Transcribes `range` (or whole `info`) to timestamped segments.
pub(crate) fn transcribe_media(
    info: &MediaInfo,
    range: Option<TimeRange>,
    cfg: &WhisperConfig,
) -> Result<Vec<TranscriptSegment>, String> {
    if info.audio_stream(0).is_none() {
        return Err("Selected clip/media has no audio stream.".into());
    }
    let tmp_dir = std::env::temp_dir().join(format!("conslab-whisper-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("could not create temp transcription dir: {e}"))?;
    let wav_path = tmp_dir.join("speech_16k.wav");
    let json_prefix = tmp_dir.join("whisper_out");
    let json_path = tmp_dir.join("whisper_out.json");

    let extract_res = extract_mono_16k_wav(info, 0, range, &wav_path);
    let result = match extract_res {
        Err(e) => Err(e),
        Ok(0) => Err("Extracted audio contained 0 frames.".into()),
        Ok(_) => {
            if !cfg.cli_path.trim().is_empty() && !cfg.model_path.trim().is_empty() {
                run_whisper_cli(cfg, &wav_path, &json_prefix, &json_path)
            } else if !cfg.api_url.trim().is_empty() && !cfg.api_key.trim().is_empty() {
                run_whisper_api(cfg, &wav_path)
            } else {
                Err("Configure either a local `whisper-cli` + GGML model path OR a Whisper API URL & key in Copilot Settings.".into())
            }
        }
    };
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

fn run_whisper_cli(
    cfg: &WhisperConfig,
    wav_path: &Path,
    out_prefix: &Path,
    json_path: &Path,
) -> Result<Vec<TranscriptSegment>, String> {
    let mut cmd = std::process::Command::new(cfg.cli_path.trim());
    cmd.args(["-m", cfg.model_path.trim(), "-f"])
        .arg(wav_path)
        .args(["-oj", "-of"])
        .arg(out_prefix);
    if !cfg.language.trim().is_empty() && cfg.language.trim() != "auto" {
        cmd.args(["-l", cfg.language.trim()]);
    }
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not start `{}`: {e}", cfg.cli_path.trim()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("whisper-cli failed: {}", stderr.trim()));
    }
    let raw = std::fs::read_to_string(json_path)
        .map_err(|e| format!("whisper JSON not produced at {}: {e}", json_path.display()))?;
    parse_whisper_cpp_json(&raw)
}

fn run_whisper_api(cfg: &WhisperConfig, wav_path: &Path) -> Result<Vec<TranscriptSegment>, String> {
    let base = cfg.api_url.trim().trim_end_matches('/');
    let url = if base.ends_with("/audio/transcriptions") {
        base.to_string()
    } else {
        format!("{base}/audio/transcriptions")
    };
    let model = if cfg.api_model.trim().is_empty() {
        "whisper-1"
    } else {
        cfg.api_model.trim()
    };
    let mut cmd = crate::updates::curl();
    cmd.args(["-sS", "--max-time", "120", "-X", "POST", &url])
        .arg("-H")
        .arg(format!("Authorization: Bearer {}", cfg.api_key.trim()))
        .arg("-F")
        .arg(format!("file=@{}", wav_path.display()))
        .arg("-F")
        .arg(format!("model={model}"))
        .arg("-F")
        .arg("response_format=verbose_json")
        .arg("-F")
        .arg("timestamp_granularities[]=segment")
        .arg("-F")
        .arg("timestamp_granularities[]=word");
    if !cfg.language.trim().is_empty() && cfg.language.trim() != "auto" {
        cmd.arg("-F").arg(format!("language={}", cfg.language.trim()));
    }
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("curl failed running Whisper API: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Whisper API curl error: {}", err.trim()));
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_whisper_api_json(&raw)
}

/// Parses `whisper.cpp -oj` output (`transcription[].offsets` / `tokens`).
pub(crate) fn parse_whisper_cpp_json(raw: &str) -> Result<Vec<TranscriptSegment>, String> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid whisper.cpp JSON: {e}"))?;
    let items = val["transcription"]
        .as_array()
        .ok_or_else(|| "whisper.cpp JSON missing `transcription` array".to_string())?;
    let mut out = Vec::new();
    for item in items {
        let text = item["text"].as_str().unwrap_or_default().trim().to_string();
        if text.is_empty() {
            continue;
        }
        let s_ms = item["offsets"]["from"].as_u64().unwrap_or(0) as f64 / 1000.0;
        let e_ms = item["offsets"]["to"].as_u64().unwrap_or(0) as f64 / 1000.0;
        let start = Tick::from_seconds_f64(s_ms);
        let end = Tick::from_seconds_f64(e_ms.max(s_ms + 0.1));
        let mut words = Vec::new();
        if let Some(tokens) = item["tokens"].as_array() {
            for tok in tokens {
                let t = tok["text"].as_str().unwrap_or_default().trim();
                if t.is_empty() || t.starts_with('[') {
                    continue;
                }
                let ws = tok["offsets"]["from"].as_u64().unwrap_or(0) as f64 / 1000.0;
                let we = tok["offsets"]["to"].as_u64().unwrap_or(0) as f64 / 1000.0;
                words.push(TranscriptWord {
                    start: Tick::from_seconds_f64(ws),
                    end: Tick::from_seconds_f64(we.max(ws + 0.05)),
                    text: t.to_string(),
                });
            }
        }
        out.push(TranscriptSegment {
            start,
            end,
            text,
            words,
        });
    }
    Ok(out)
}

/// Parses OpenAI / Groq `verbose_json` `/audio/transcriptions` output.
pub(crate) fn parse_whisper_api_json(raw: &str) -> Result<Vec<TranscriptSegment>, String> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid Whisper API JSON: {e}"))?;
    if let Some(err) = val.get("error")
        && !err.is_null()
    {
        return Err(format!("Whisper API error: {err}"));
    }
    let words_all: Vec<TranscriptWord> = val["words"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|w| {
                    let text = w["word"].as_str()?.trim().to_string();
                    let s = w["start"].as_f64()?;
                    let e = w["end"].as_f64().unwrap_or(s + 0.1).max(s + 0.05);
                    Some(TranscriptWord {
                        start: Tick::from_seconds_f64(s),
                        end: Tick::from_seconds_f64(e),
                        text,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let mut out = Vec::new();
    if let Some(segs) = val["segments"].as_array() {
        for seg in segs {
            let text = seg["text"].as_str().unwrap_or_default().trim().to_string();
            if text.is_empty() {
                continue;
            }
            let s = seg["start"].as_f64().unwrap_or(0.0);
            let e = seg["end"].as_f64().unwrap_or(s + 0.5).max(s + 0.1);
            let start = Tick::from_seconds_f64(s);
            let end = Tick::from_seconds_f64(e);
            let words = words_all
                .iter()
                .filter(|w| w.start >= start && w.start <= end)
                .cloned()
                .collect();
            out.push(TranscriptSegment {
                start,
                end,
                text,
                words,
            });
        }
    } else if !words_all.is_empty() {
        // Fallback: group words in ~3.5s caption chunks when API omits `segments`.
        for chunk in words_all.chunks(7) {
            let start = chunk.first().map_or(Tick::ZERO, |w| w.start);
            let end = chunk.last().map_or(start, |w| w.end);
            let text = chunk
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            out.push(TranscriptSegment {
                start,
                end,
                text,
                words: chunk.to_vec(),
            });
        }
    }
    Ok(out)
}

/// Converts transcript segments into previewable `PlannedToolCall`s placing
/// `org.bananav.TitlesText` events on a new top video track when available,
/// falling back cleanly to named timeline markers if TitlesText isn't loaded.
pub(crate) fn build_caption_calls(
    project: &Project,
    segments: &[TranscriptSegment],
    timeline_offset_secs: f64,
    use_titles: bool,
) -> Vec<PlannedToolCall> {
    let mut calls = Vec::new();
    if segments.is_empty() {
        return calls;
    }
    if use_titles && bv_ofx::registry().info(TITLES_GENERATOR_ID).is_some() {
        let mut add_track = Map::new();
        add_track.insert("kind".into(), Value::String("video".into()));
        add_track.insert("name".into(), Value::String("AI Captions".into()));
        let new_track_idx = project.tracks.len() as u64;
        calls.push(PlannedToolCall {
            tool_name: "add_track".into(),
            args: add_track,
            summary: "Create AI Captions video track".into(),
        });
        for seg in segments {
            let at = (timeline_offset_secs + seg.start.as_seconds_f64()).max(0.0);
            let len = (seg.end - seg.start).as_seconds_f64().max(0.25);
            let mut args = Map::new();
            args.insert("generator".into(), Value::String(TITLES_GENERATOR_ID.into()));
            args.insert("track".into(), Value::from(new_track_idx));
            args.insert("at".into(), Value::from(at));
            args.insert("length".into(), Value::from(len));
            args.insert("values".into(), json!({"text": seg.text}));
            calls.push(PlannedToolCall {
                tool_name: "add_generated_media".into(),
                args,
                summary: format!("Caption \"{}\" at {at:.1}s", seg.text),
            });
        }
    } else {
        for seg in segments {
            let at = (timeline_offset_secs + seg.start.as_seconds_f64()).max(0.0);
            let mut args = Map::new();
            args.insert("at".into(), Value::from(at));
            args.insert("name".into(), Value::String(seg.text.clone()));
            calls.push(PlannedToolCall {
                tool_name: "add_marker".into(),
                args,
                summary: format!("Marker \"{}\" at {at:.1}s", seg.text),
            });
        }
    }
    calls
}

/// Auto-discovers `whisper-cli` on PATH when the user has not set a path yet.
pub(crate) fn discover_whisper_cli() -> Option<PathBuf> {
    let candidate = if cfg!(windows) {
        "whisper-cli.exe"
    } else {
        "whisper-cli"
    };
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let p = dir.join(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_whisper_cpp_and_api_json_outputs() {
        let cpp = r#"{
            "transcription": [
                {
                    "offsets": {"from": 1200, "to": 3400},
                    "text": " Hello world ",
                    "tokens": [
                        {"text": "Hello", "offsets": {"from": 1200, "to": 1900}},
                        {"text": "world", "offsets": {"from": 2000, "to": 3400}}
                    ]
                }
            ]
        }"#;
        let segs = parse_whisper_cpp_json(cpp).unwrap();
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "Hello world");
        assert_eq!(segs[0].words.len(), 2);

        let api = r#"{
            "segments": [{"start": 0.5, "end": 2.0, "text": " Crisp stream! "}],
            "words": [
                {"word": "Crisp", "start": 0.5, "end": 1.1},
                {"word": "stream!", "start": 1.2, "end": 2.0}
            ]
        }"#;
        let segs_api = parse_whisper_api_json(api).unwrap();
        assert_eq!(segs_api.len(), 1);
        assert_eq!(segs_api[0].text, "Crisp stream!");
        assert_eq!(segs_api[0].words.len(), 2);
    }
}
