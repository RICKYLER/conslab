//! Staged AI edit plans ("Preview Plan Before Apply"): multi-step tool calls
//! run in a dry-run sandbox over a cloned `Project` so the live timeline stays
//! untouched until the user clicks Apply (which commits everything as 1 undo
//! step) or Discard.

use std::collections::BTreeSet;

use bv_timeline::{History, Project};
use serde_json::{Map, Value};

use super::{Outcome, tools};
use crate::app::ConsLabApp;
use crate::i18n::tr;

/// Lifecycle of a proposed AI edit plan shown in the AI Copilot panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanStatus {
    Pending,
    Applied,
    Undone,
    Discarded,
}

/// One tool invocation recorded inside a [`PendingEditPlan`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlannedToolCall {
    pub tool_name: String,
    pub args: Map<String, Value>,
    pub summary: String,
}

/// Staged edit plan with human-readable diff summary and 1-click Apply/Undo.
#[derive(Clone, Debug)]
pub(crate) struct PendingEditPlan {
    pub id: u64,
    pub headline: String,
    pub details: Vec<String>,
    pub time_saved_secs: f64,
    pub calls: Vec<PlannedToolCall>,
    pub after_project: Project,
    pub status: PlanStatus,
}

/// Sandbox runner that accumulates mutating tool calls on a staged `Project`
/// snapshot without touching `app`'s live undo history.
pub(crate) struct StagedSession {
    pub before_project: Project,
    pub current_project: Project,
    pub calls: Vec<PlannedToolCall>,
}

impl StagedSession {
    pub(crate) fn new(app: &ConsLabApp) -> Self {
        let proj = app.project().clone();
        Self {
            before_project: proj.clone(),
            current_project: proj,
            calls: Vec::new(),
        }
    }

    /// Runs `tool_name` with `args` against `self.current_project`. Mutating
    /// tools (`Edit` / `Remove`) are recorded into `self.calls`. Read/Window
    /// tools run against the staged project without recording mutations.
    /// Dangerous `Write` / `Replace` tools are refused during planning.
    pub(crate) fn call(&mut self, app: &mut ConsLabApp, tool_name: &str, args: &Map<String, Value>) -> Outcome {
        if !tools::exists(tool_name, true) {
            return Err(trf!("Unknown tool: {}", tool_name));
        }
        if tools::requires_confirmation(tool_name) {
            return Err(tr("Save, open, and render actions cannot be auto-applied inside an AI plan; ask the user to run them explicitly.").to_string());
        }
        let mutating = tools::is_mutating(tool_name);
        let outcome = with_sandbox_project(app, &mut self.current_project, |sandbox_app| {
            tools::call(sandbox_app, tool_name, args, true)
        });
        if outcome.is_ok() && mutating {
            self.calls.push(PlannedToolCall {
                tool_name: tool_name.to_string(),
                args: args.clone(),
                summary: summarize_call(tool_name, args),
            });
        }
        outcome
    }

    /// Converts accumulated calls into a reviewable [`PendingEditPlan`].
    pub(crate) fn into_plan(self, id: u64, headline: Option<String>) -> PendingEditPlan {
        let diff = summarize_diff(&self.before_project, &self.current_project, &self.calls);
        PendingEditPlan {
            id,
            headline: headline.unwrap_or(diff.headline),
            details: diff.details,
            time_saved_secs: diff.time_saved_secs,
            calls: self.calls,
            after_project: self.current_project,
            status: PlanStatus::Pending,
        }
    }
}

/// Runs `f` while temporarily swapping `app.history` and `app.selection` with a
/// fresh sandbox `History` holding `*staged`, then restores `app`'s live state.
fn with_sandbox_project<R>(
    app: &mut ConsLabApp,
    staged: &mut Project,
    f: impl FnOnce(&mut ConsLabApp) -> R,
) -> R {
    let live_history = std::mem::replace(&mut app.history, History::new(staged.clone()));
    let live_selection = std::mem::take(&mut app.selection);
    let out = f(app);
    *staged = app.history.current().clone();
    app.history = live_history;
    app.selection = live_selection;
    out
}

/// Commits `plan` onto `app` as ONE atomic undo step.
pub(crate) fn apply_plan(app: &mut ConsLabApp, plan: &mut PendingEditPlan) -> Result<(), String> {
    if plan.status == PlanStatus::Applied {
        return Ok(());
    }
    if plan.calls.is_empty() && *app.project() == plan.after_project {
        plan.status = PlanStatus::Applied;
        return Ok(());
    }
    // Replay onto the current live project when it still matches or when the
    // user made compatible changes; fall back cleanly on first tool error.
    let mut staged = app.project().clone();
    with_sandbox_project(app, &mut staged, |sandbox_app| -> Result<(), String> {
        for c in &plan.calls {
            tools::call(sandbox_app, &c.tool_name, &c.args, true)?;
        }
        Ok(())
    })?;
    staged
        .check_invariants()
        .map_err(|e| format!("staged plan invariant failed: {e}"))?;
    app.agent_modify(|p| *p = staged);
    app.prune_selection();
    plan.status = PlanStatus::Applied;
    Ok(())
}

/// Undoes an applied plan when it is still undoable.
pub(crate) fn undo_plan(app: &mut ConsLabApp, plan: &mut PendingEditPlan) -> Result<(), String> {
    if plan.status != PlanStatus::Applied {
        return Err(tr("This plan is not currently applied.").to_string());
    }
    if !app.history.can_undo() {
        return Err(tr("There is nothing to undo.").to_string());
    }
    app.undo();
    plan.status = PlanStatus::Undone;
    Ok(())
}

struct DiffSummary {
    headline: String,
    details: Vec<String>,
    time_saved_secs: f64,
}

fn total_clip_duration_secs(p: &Project) -> f64 {
    p.tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .map(|c| c.duration.as_seconds_f64().max(0.0))
        .sum()
}

fn summarize_diff(before: &Project, after: &Project, calls: &[PlannedToolCall]) -> DiffSummary {
    let before_ids: BTreeSet<_> = before.clips().map(|(_, c)| c.id).collect();
    let after_ids: BTreeSet<_> = after.clips().map(|(_, c)| c.id).collect();
    let added = after_ids.difference(&before_ids).count();
    let removed = before_ids.difference(&after_ids).count();
    let tracks_delta = after.tracks.len() as isize - before.tracks.len() as isize;
    let markers_delta = after.markers.len() as isize - before.markers.len() as isize;

    let before_fx: usize = before
        .clips()
        .map(|(_, c)| c.effects.len())
        .sum::<usize>()
        + before.tracks.iter().map(|t| t.effects.len()).sum::<usize>();
    let after_fx: usize = after
        .clips()
        .map(|(_, c)| c.effects.len())
        .sum::<usize>()
        + after.tracks.iter().map(|t| t.effects.len()).sum::<usize>();
    let fx_added = after_fx.saturating_sub(before_fx);

    let before_span = before.duration().as_seconds_f64();
    let after_span = after.duration().as_seconds_f64();
    let span_saved = (before_span - after_span).max(0.0);
    let clip_saved = (total_clip_duration_secs(before) - total_clip_duration_secs(after)).max(0.0);
    let time_saved_secs = if span_saved > 0.05 { span_saved } else { clip_saved };

    let mut parts = Vec::new();
    let delete_calls = calls.iter().filter(|c| c.tool_name == "delete_events").count();
    let split_calls = calls.iter().filter(|c| c.tool_name == "split_event").count();
    let trans_calls = calls.iter().filter(|c| c.tool_name == "set_transition").count();

    if delete_calls > 0 || removed > 0 {
        parts.push(format!(
            "removed {} segment(s){}",
            delete_calls.max(removed),
            if time_saved_secs >= 0.1 {
                format!(" (saving {})", format_duration_short(time_saved_secs))
            } else {
                String::new()
            }
        ));
    }
    if split_calls > 0 && delete_calls == 0 {
        parts.push(format!("made {split_calls} split(s)"));
    } else if added > 0 && delete_calls == 0 {
        parts.push(format!("added {added} clip(s)"));
    }
    if trans_calls > 0 {
        parts.push(format!("updated {trans_calls} transition(s)"));
    }
    if fx_added > 0 {
        parts.push(format!("added {fx_added} effect(s)"));
    }
    if tracks_delta > 0 {
        parts.push(format!("added {tracks_delta} track(s)"));
    }
    if markers_delta > 0 {
        parts.push(format!("added {markers_delta} marker(s)"));
    }

    let headline = if parts.is_empty() {
        format!("Prepared {} timeline edit(s)", calls.len())
    } else {
        let joined = parts.join(", ");
        let mut chars = joined.chars();
        match chars.next() {
            Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
            None => joined,
        }
    };

    let details = calls.iter().map(|c| c.summary.clone()).collect();
    DiffSummary {
        headline,
        details,
        time_saved_secs,
    }
}

pub(crate) fn format_duration_short(secs: f64) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let total_secs = total_ms / 1000;
    let mins = total_secs / 60;
    let rem_secs = total_secs % 60;
    if mins > 0 {
        format!("{mins}m {rem_secs:02}s")
    } else {
        format!("{secs:.1}s")
    }
}

fn summarize_call(tool_name: &str, args: &Map<String, Value>) -> String {
    match tool_name {
        "split_event" => {
            let at = args.get("at").and_then(Value::as_f64).unwrap_or(0.0);
            format!("Split event at {at:.2}s")
        }
        "delete_events" => {
            let count = args
                .get("events")
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            let ripple = args.get("ripple").and_then(Value::as_bool).unwrap_or(false);
            if ripple {
                format!("Delete {count} event(s) with ripple")
            } else {
                format!("Delete {count} event(s)")
            }
        }
        "add_marker" => {
            let at = args.get("at").and_then(Value::as_f64).unwrap_or(0.0);
            let name = args.get("name").and_then(Value::as_str).unwrap_or("Marker");
            format!("Add marker \"{name}\" at {at:.2}s")
        }
        "add_effect" => {
            let fx = args.get("effect").and_then(Value::as_str).unwrap_or("FX");
            format!("Add effect \"{fx}\"")
        }
        "set_transition" => {
            let tr_name = args
                .get("transition")
                .and_then(Value::as_str)
                .unwrap_or("Transition");
            format!("Set transition \"{tr_name}\"")
        }
        other => format!("{other}({} args)", args.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::Headless;
    use bv_core::FrameRate;
    use bv_timeline::{Generator, MediaInfo, TrackKind};

    #[test]
    fn staged_plan_does_not_touch_live_until_applied_and_undoes_as_one_step() {
        let mut h = Headless::new();
        // Put one generated video clip on the timeline (0..5s).
        let (t, media_id) = h.app.modify(|p| {
            p.settings.frame_rate = FrameRate::FPS_30;
            let info = MediaInfo::generated(Generator::ColorBars, &p.settings);
            let media_id = p.add_media(info);
            let t = p.add_track(TrackKind::Video);
            (t, media_id)
        });
        let len = bv_core::Tick::from_seconds_f64(5.0);
        h.app.place_media_streams(
            media_id,
            bv_core::Tick::ZERO,
            Some(bv_core::TimeRange::new(bv_core::Tick::ZERO, len)),
            Some(t),
            true,
            false,
        );
        let before_undo = h.app.history.edits();
        let clip_id = h.app.project().clips().next().expect("clip").1.id.0;

        let mut session = StagedSession::new(&h.app);
        let mut split_args = Map::new();
        split_args.insert("event".into(), Value::from(clip_id));
        split_args.insert("at".into(), Value::from(2.0));
        let res = session.call(&mut h.app, "split_event", &split_args).unwrap();
        let right_id = res.value["new_events"][0]["id"].as_u64().unwrap();

        let mut del_args = Map::new();
        del_args.insert("events".into(), Value::from(vec![right_id]));
        del_args.insert("ripple".into(), Value::from(true));
        session.call(&mut h.app, "delete_events", &del_args).unwrap();

        let mut plan = session.into_plan(1, None);
        // Live timeline MUST still be untouched before [Apply]!
        assert_eq!(h.app.project().clips().count(), 1);
        assert_eq!(h.app.history.edits(), before_undo);
        assert_eq!(plan.status, PlanStatus::Pending);
        assert_eq!(plan.calls.len(), 2);

        // Apply commits as ONE atomic undo step.
        apply_plan(&mut h.app, &mut plan).unwrap();
        assert_eq!(plan.status, PlanStatus::Applied);
        assert_eq!(h.app.history.edits(), before_undo + 1);
        let clip = h.app.project().clips().next().unwrap().1;
        assert!((clip.duration.as_seconds_f64() - 2.0).abs() < 0.05);

        // Undo reverts both split + delete cleanly.
        undo_plan(&mut h.app, &mut plan).unwrap();
        assert_eq!(plan.status, PlanStatus::Undone);
        let restored = h.app.project().clips().next().unwrap().1;
        assert!((restored.duration.as_seconds_f64() - 5.0).abs() < 0.05);
    }
}
