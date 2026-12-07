//! Local Media Sense & Smart Editing tools exposed to both the In-App AI
//! Copilot and external MCP/CLI agents: audio silence/beat inspection,
//! deterministic silence-cut plan builder, and batched keyframe vision grabs.

use bv_core::Tick;
use bv_engine::{SilenceOptions, analyze_media_sync};
use bv_timeline::{ClipId, Project};
use serde_json::{Map, Value, json};

use super::{Args, Kind, Tool, arg, clip_of, media_of, secs};
use crate::agents::plan_stage::PlannedToolCall;
use crate::agents::{Outcome, Output, base64};
use crate::app::ConsLabApp;
use crate::i18n::tr;

fn done(v: Value) -> Outcome {
    Ok(Output::value(v))
}

fn silence_opts_from_args(a: &Args<'_>) -> Result<SilenceOptions, String> {
    let mut opts = SilenceOptions::default();
    if let Some(t) = a.opt_f64("threshold_db")? {
        opts.threshold_db = t.clamp(-80.0, -5.0) as f32;
    }
    if let Some(m) = a.opt_u64("min_silence_ms")? {
        opts.min_silence_ms = m.clamp(100, 10_000) as u32;
    }
    if let Some(p) = a.opt_u64("pad_ms")? {
        opts.pad_ms = p.clamp(0, 1_000) as u32;
    }
    Ok(opts)
}

/// Maps a media-local timestamp (in seconds) onto timeline time for clip `c`.
fn media_to_timeline_secs(c: &bv_timeline::Clip, media_secs: f64) -> Option<f64> {
    let rate = c.rate.max(1e-6);
    let src_in = c.source_in.as_seconds_f64();
    let clip_len = c.duration.as_seconds_f64();
    let tl_offset = (media_secs - src_in) / rate;
    if tl_offset >= 0.0 && tl_offset <= clip_len {
        Some(c.start.as_seconds_f64() + tl_offset)
    } else {
        None
    }
}

/// Maps a media silence gap `[m_start..m_end]` clipped inside `c`'s active window
/// to timeline `[tl_start, tl_end]`.
pub(crate) fn clip_silence_to_timeline(
    c: &bv_timeline::Clip,
    m_start: f64,
    m_end: f64,
) -> Option<(f64, f64)> {
    let rate = c.rate.max(1e-6);
    let src_in = c.source_in.as_seconds_f64();
    let src_end = src_in + c.duration.as_seconds_f64() * rate;
    let lo = m_start.max(src_in);
    let hi = m_end.min(src_end);
    if hi <= lo + 0.04 {
        return None;
    }
    let tl_s = c.start.as_seconds_f64() + (lo - src_in) / rate;
    let tl_e = c.start.as_seconds_f64() + (hi - src_in) / rate;
    Some((tl_s, tl_e))
}

/// Deterministically computes back-to-front split/delete tool calls to remove
/// silent intervals `gaps` (each `(timeline_start_secs, timeline_end_secs)`) from
/// `clip_id`, keeping linked/grouped tracks aligned.
pub(crate) fn plan_silence_cuts_for_clip(
    p: &Project,
    clip_id: ClipId,
    gaps: &[(f64, f64)],
    ripple: bool,
) -> Vec<PlannedToolCall> {
    let Some(c) = p.clip(clip_id) else {
        return Vec::new();
    };
    let clip_s = c.start.as_seconds_f64();
    let clip_e = c.end().as_seconds_f64();
    let eps = (1.0 / f64::from(p.settings.frame_rate.num.max(1)) * f64::from(p.settings.frame_rate.den.max(1)))
        .max(0.035);

    let mut sorted: Vec<(f64, f64)> = gaps
        .iter()
        .copied()
        .filter_map(|(s, e)| {
            let cs = s.max(clip_s);
            let ce = e.min(clip_e);
            (ce - cs >= 0.08).then_some((cs, ce))
        })
        .collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut out = Vec::new();
    // Iterate back-to-front so earlier timestamps on `clip_id` never shift while splitting.
    for (s, e) in sorted.into_iter().rev() {
        let touches_start = s <= clip_s + eps;
        let touches_end = e >= clip_e - eps;
        if touches_start && touches_end {
            continue;
        }
        if touches_start {
            // Trim start cleanly (keep right portion).
            let mut trim = Map::new();
            trim.insert("event".into(), Value::from(clip_id.0));
            trim.insert("start".into(), Value::from(e));
            out.push(PlannedToolCall {
                tool_name: "trim_event".into(),
                args: trim,
                summary: format!("Trim leading silence [{s:.2}s..{e:.2}s]"),
            });
        } else if touches_end {
            let mut trim = Map::new();
            trim.insert("event".into(), Value::from(clip_id.0));
            trim.insert("end".into(), Value::from(s));
            out.push(PlannedToolCall {
                tool_name: "trim_event".into(),
                args: trim,
                summary: format!("Trim trailing silence [{s:.2}s..{e:.2}s]"),
            });
        } else {
            // Middle gap [s..e]:
            // 1. Split all tracks (when ripple) or event at `e` first so right tail detaches.
            let mut split_right = Map::new();
            split_right.insert("event".into(), Value::from(clip_id.0));
            split_right.insert("at".into(), Value::from(e));
            out.push(PlannedToolCall {
                tool_name: "split_event".into(),
                args: split_right,
                summary: format!("Cut out silence [{s:.2}s..{e:.2}s]"),
            });

            // 2. Split original clip at `s` -> the new right half is the silent middle clip,
            //    but its exact ClipId is assigned when `split_event` runs. We use our dedicated
            //    `cut_timeline_range` tool OR compute via staged execution.
            // Wait: `cut_timeline_range` does step (1)+(2)+(delete middle) atomically in one tool!
            out.pop();
            let mut cut = Map::new();
            cut.insert("event".into(), Value::from(clip_id.0));
            cut.insert("start".into(), Value::from(s));
            cut.insert("end".into(), Value::from(e));
            cut.insert("ripple".into(), Value::from(ripple));
            out.push(PlannedToolCall {
                tool_name: "cut_timeline_range".into(),
                args: cut,
                summary: format!("Remove silent gap {s:.2}s–{e:.2}s"),
            });
        }
    }
    out
}

fn analyze_clip_audio(app: &mut ConsLabApp, a: &Args<'_>) -> Outcome {
    let opts = silence_opts_from_args(a)?;
    let (clip_opt, info) = if let Some(eid) = a.opt_u64("event")? {
        let clip = clip_of(app.project(), eid)?.clone();
        let info = media_of(app.project(), clip.media.0)?.clone();
        (Some(clip), info)
    } else if let Some(mid) = a.opt_u64("media")? {
        let info = media_of(app.project(), mid)?.clone();
        (None, info)
    } else {
        return Err(tr("Give \"event\" or \"media\".").into());
    };

    if info.audio_stream(0).is_none() {
        return Err(tr("That media has no audio stream.").into());
    }

    let report = analyze_media_sync(&info, 0, opts)?;
    let silences: Vec<Value> = report
        .silences
        .iter()
        .filter_map(|g| {
            let ms = g.start.as_seconds_f64();
            let me = g.end.as_seconds_f64();
            if let Some(c) = &clip_opt {
                let (ts, te) = clip_silence_to_timeline(c, ms, me)?;
                Some(json!({
                    "timeline_start": secs(Tick::from_seconds_f64(ts)),
                    "timeline_end": secs(Tick::from_seconds_f64(te)),
                    "media_start": secs(g.start),
                    "media_end": secs(g.end),
                    "duration": (te - ts),
                    "avg_db": g.avg_db,
                }))
            } else {
                Some(json!({
                    "media_start": secs(g.start),
                    "media_end": secs(g.end),
                    "duration": g.duration_secs(),
                    "avg_db": g.avg_db,
                }))
            }
        })
        .collect();

    let beats: Vec<Value> = report
        .beats
        .iter()
        .take(256)
        .filter_map(|b| {
            if let Some(c) = &clip_opt {
                media_to_timeline_secs(c, b.time_secs).map(|t| {
                    json!({
                        "timeline_at": t,
                        "media_at": b.time_secs,
                        "strength": b.strength,
                    })
                })
            } else {
                Some(json!({"media_at": b.time_secs, "strength": b.strength}))
            }
        })
        .collect();

    done(json!({
        "media": report.media.0,
        "duration": secs(report.duration),
        "threshold_db": opts.threshold_db,
        "silence_count": silences.len(),
        "total_silence_secs": report.total_silence_secs,
        "silences": silences,
        "tempo_bpm": report.tempo_bpm,
        "beats_count": report.beats.len(),
        "beats": beats,
        "loudness_rms_db": report.loudness_rms_db,
        "peak_db": report.peak_db,
    }))
}

fn cut_timeline_range(app: &mut ConsLabApp, a: &Args<'_>) -> Outcome {
    let cid = clip_of(app.project(), a.u64("event")?)?.id;
    let start = app.project().settings.frame_rate.snap_nearest(a.time("start")?);
    let end = app.project().settings.frame_rate.snap_nearest(a.time("end")?);
    let ripple = a.bool_or("ripple", true)?;
    if end <= start {
        return Err(tr("The end must come after the start.").into());
    }
    let grouped = app.settings.prefs.group_edits;
    app.agent_edit(|p| -> Result<(), bv_timeline::EditError> {
        let clip = p.clip(cid).ok_or(bv_timeline::EditError::UnknownClip(cid))?;
        let clip_s = clip.start;
        let clip_e = clip.end();
        if end <= clip_s || start >= clip_e {
            return Err(bv_timeline::EditError::NotInsideClip);
        }
        if start <= clip_s && end >= clip_e {
            p.delete_events(&[cid], ripple, grouped)?;
            return Ok(());
        }
        if start <= clip_s {
            p.trim_start(cid, end)?;
            return Ok(());
        }
        if end >= clip_e {
            p.trim_end(cid, start)?;
            return Ok(());
        }
        // Cut out interior [start..end] without leaving gaps when `ripple` is set:
        // 1) split off tail at `end`
        let _right = p.split(cid, end)?;
        // 2) split `cid` at `start` -> returned IDs are the exact silent middle clip(s)
        let middle = p.split(cid, start)?;
        // 3) delete those middle clip(s)
        p.delete_events(&middle, ripple, grouped)?;
        Ok(())
    })?;
    app.prune_selection();
    done(json!({
        "cut_start": secs(start),
        "cut_end": secs(end),
        "ripple": ripple,
    }))
}

fn grab_timeline_keyframes(app: &mut ConsLabApp, a: &Args<'_>) -> Outcome {
    let width = a
        .opt_u64("width")?
        .map_or(512, |w| w.clamp(64, 1280) as u32);
    let times: Vec<Tick> = match a.get("times") {
        Some(Value::Array(arr)) if !arr.is_empty() => arr
            .iter()
            .filter_map(|v| v.as_f64())
            .filter(|s| s.is_finite() && *s >= 0.0)
            .take(4)
            .map(Tick::from_seconds_f64)
            .collect(),
        _ => vec![app.cursor],
    };

    app.agent_sync_engine();
    let mut frames = Vec::new();
    for at in times {
        if let Some((w, h, rgba)) = app.engine.snapshot(at, [0.0, 0.0, 0.0, 1.0]) {
            let (nw, nh, shrunk) = super::output::shrink_rgba(w, h, &rgba, width);
            let png = bv_png::encode_rgba8(nw, nh, &shrunk, 6);
            frames.push(json!({
                "at": secs(at),
                "width": nw,
                "height": nh,
                "mime_type": "image/png",
                "base64": base64(&png),
            }));
        }
    }
    done(json!({"frames": frames}))
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "analyze_clip_audio",
            title: "Analyze Clip Audio",
            description: "Runs local pure-Rust audio intelligence on a clip or media item: returns detected silence gaps, speech spans, beat timestamps, tempo BPM, and RMS/peak dBFS.",
            properties: || {
                json!({
                    "event": arg("integer", "Timeline event ID to map timestamps onto timeline time."),
                    "media": arg("integer", "Media ID (used when no event ID is given)."),
                    "threshold_db": arg("number", "Silence threshold in dBFS (default -38.0)."),
                    "min_silence_ms": arg("integer", "Minimum silent duration in ms (default 450)."),
                    "pad_ms": arg("integer", "Padding in ms kept around speech (default 80)."),
                })
            },
            required: &[],
            kind: Kind::Read,
            run: analyze_clip_audio,
        },
        Tool {
            name: "cut_timeline_range",
            title: "Cut Timeline Range",
            description: "Removes a [start..end] time range inside an event cleanly (splitting both sides if interior, trimming if on an edge) and optionally ripples trailing clips.",
            properties: || {
                json!({
                    "event": arg("integer", "Event ID containing the range to remove."),
                    "start": arg("number", "Range start in timeline seconds."),
                    "end": arg("number", "Range end in timeline seconds."),
                    "ripple": arg("boolean", "Shift later clips earlier to close the gap (default true)."),
                })
            },
            required: &["event", "start", "end"],
            kind: Kind::Remove,
            run: cut_timeline_range,
        },
        Tool {
            name: "grab_timeline_keyframes",
            title: "Grab Timeline Keyframes",
            description: "Captures up to 4 rendered PNG frames from the timeline (defaults to current cursor) for visual inspection or color-grading analysis.",
            properties: || {
                json!({
                    "times": {
                        "type": "array",
                        "items": {"type": "number"},
                        "description": "Up to 4 timeline timestamps in seconds.",
                    },
                    "width": arg("integer", "Target width in pixels (default 512, max 1280)."),
                })
            },
            required: &[],
            kind: Kind::Read,
            run: grab_timeline_keyframes,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::Headless;
    use crate::agents::plan_stage::{StagedSession, apply_plan, undo_plan};
    use bv_core::FrameRate;
    use bv_timeline::{Generator, MediaInfo, TrackKind};

    #[test]
    fn back_to_front_silence_cuts_remove_interior_gaps_and_ripple() {
        let mut h = Headless::new();
        let (t, mid) = h.app.modify(|p| {
            p.settings.frame_rate = FrameRate::FPS_30;
            let info = MediaInfo::generated(Generator::ColorBars, &p.settings);
            let mid = p.add_media(info);
            let t = p.add_track(TrackKind::Video);
            (t, mid)
        });
        h.app.place_media_streams(
            mid,
            Tick::ZERO,
            Some(bv_core::TimeRange::new(Tick::ZERO, Tick::from_seconds_f64(10.0))),
            Some(t),
            true,
            false,
        );
        let cid = h.app.project().clips().next().unwrap().1.id;
        let calls = plan_silence_cuts_for_clip(h.app.project(), cid, &[(2.0, 3.0), (6.0, 7.5)], true);
        assert_eq!(calls.len(), 2);

        let mut session = StagedSession::new(&h.app);
        for c in &calls {
            session.call(&mut h.app, &c.tool_name, &c.args).unwrap();
        }
        let mut plan = session.into_plan(42, None);
        assert!(plan.time_saved_secs > 2.3, "expected >=2.4s saved, got {}", plan.time_saved_secs);

        apply_plan(&mut h.app, &mut plan).unwrap();
        let total_dur: f64 = h
            .app
            .project()
            .clips()
            .map(|(_, c)| c.duration.as_seconds_f64())
            .sum();
        assert!((total_dur - 7.5).abs() < 0.1, "got total {total_dur}");

        undo_plan(&mut h.app, &mut plan).unwrap();
        let restored: f64 = h
            .app
            .project()
            .clips()
            .map(|(_, c)| c.duration.as_seconds_f64())
            .sum();
        assert!((restored - 10.0).abs() < 0.05);
    }
}
