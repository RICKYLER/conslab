//! Local "Media Sense" audio intelligence: pure-Rust DSP silence detection,
//! beat/tempo analysis (reusing [`bv_mixer::beats::LowFlux`]), RMS/peak
//! loudness summary, and 16 kHz mono WAV extraction for optional Whisper
//! transcription. Zero cloud calls or extra dependencies required.

use std::io::BufWriter;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bv_core::{Tick, TimeRange};
use bv_mixer::beats::LowFlux;
use bv_timeline::{MediaId, MediaInfo};
use bv_wav::{SampleFormat, WavWriter};
use serde::{Deserialize, Serialize};

use crate::resample::LinearResampler;
use crate::{LockExt, RepaintFn};

/// Media samples read per chunk during analysis.
const BLOCK: usize = 1 << 16;
const CANCELED: &str = "canceled";
/// Target sample rate for Whisper-compatible speech WAV export.
pub const WHISPER_SAMPLE_RATE: u32 = 16_000;

/// Parameters controlling pure-Rust audio silence detection.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SilenceOptions {
    /// Regions whose RMS sits below this dBFS level count as silence.
    pub threshold_db: f32,
    /// Minimum contiguous silent length before splitting/cutting (milliseconds).
    pub min_silence_ms: u32,
    /// Breathing margin kept before and after spoken audio (milliseconds).
    pub pad_ms: u32,
    /// Analysis window step size (milliseconds).
    pub hop_ms: u32,
}

impl Default for SilenceOptions {
    fn default() -> SilenceOptions {
        SilenceOptions {
            threshold_db: -38.0,
            min_silence_ms: 450,
            pad_ms: 80,
            hop_ms: 20,
        }
    }
}

/// One detected silent gap in media time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SilenceGap {
    pub start: Tick,
    pub end: Tick,
    pub avg_db: f32,
}

impl SilenceGap {
    /// Duration of this silent gap in seconds.
    pub fn duration_secs(self) -> f64 {
        (self.end - self.start).as_seconds_f64().max(0.0)
    }
}

/// One contiguous audible / speech region remaining around [`SilenceGap`]s.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeechSpan {
    pub start: Tick,
    pub end: Tick,
    pub avg_db: f32,
}

/// Serializable beat peak detected in low-end spectral flux.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeatPeak {
    pub time_secs: f64,
    pub strength: f32,
}

/// One word with timestamps from Whisper or compatible speech-to-text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptWord {
    pub start: Tick,
    pub end: Tick,
    pub text: String,
}

/// One spoken segment / caption block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub start: Tick,
    pub end: Tick,
    pub text: String,
    #[serde(default)]
    pub words: Vec<TranscriptWord>,
}

/// Complete local Media Sense report for one project media item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaSenseReport {
    pub media: MediaId,
    pub duration: Tick,
    pub silences: Vec<SilenceGap>,
    pub speech_spans: Vec<SpeechSpan>,
    pub total_silence_secs: f64,
    pub beats: Vec<BeatPeak>,
    pub tempo_bpm: Option<f64>,
    pub loudness_rms_db: f32,
    pub peak_db: f32,
}

/// Progress of a background Media Sense scan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSenseProgress {
    pub media: Option<MediaId>,
    pub done: f64,
    pub total: f64,
    pub finished: bool,
    pub report: Option<MediaSenseReport>,
    pub error: Option<String>,
}

/// Background Media Sense analyzer job.
pub(crate) struct MediaSenseJob {
    progress: Arc<Mutex<MediaSenseProgress>>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl MediaSenseJob {
    /// Starts analyzing stream `stream` of `info` in the background.
    pub(crate) fn start(
        info: MediaInfo,
        stream: u16,
        opts: SilenceOptions,
        repaint: RepaintFn,
    ) -> Result<MediaSenseJob, String> {
        let progress = Arc::new(Mutex::new(MediaSenseProgress {
            media: Some(info.id),
            total: info.duration.as_seconds_f64().max(1e-3),
            ..MediaSenseProgress::default()
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let thread = {
            let progress = progress.clone();
            let cancel = cancel.clone();
            std::thread::Builder::new()
                .name("bv-media-sense".into())
                .spawn(move || {
                    let mut last = Instant::now();
                    let mut tick = |seconds: f64| {
                        progress.locked().done += seconds;
                        if last.elapsed() > Duration::from_millis(100) {
                            last = Instant::now();
                            repaint();
                        }
                        !cancel.load(Ordering::Relaxed)
                    };
                    let result = analyze_reader(&info, stream, opts, &mut tick);
                    let mut p = progress.locked();
                    p.finished = true;
                    p.done = p.total;
                    match result {
                        Ok(report) => p.report = Some(report),
                        Err(e) => p.error = Some(e),
                    }
                    drop(p);
                    repaint();
                })
                .map_err(|e| format!("could not start media sense thread: {e}"))?
        };
        Ok(MediaSenseJob {
            progress,
            cancel,
            thread: Some(thread),
        })
    }

    pub(crate) fn progress(&self) -> MediaSenseProgress {
        crate::settled(
            &self.progress,
            self.thread.as_ref(),
            |p| p.finished,
            |p| {
                p.finished = true;
                p.error = Some(crate::STOPPED.into());
            },
        )
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for MediaSenseJob {
    fn drop(&mut self) {
        self.cancel();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn amp_to_db(amp: f64) -> f32 {
    (20.0 * amp.max(1e-6).log10()) as f32
}

struct HopAccumulator {
    hop_samples: usize,
    cur_sq_sum: f64,
    cur_count: usize,
    total_sq_sum: f64,
    total_samples: u64,
    peak_abs: f32,
    hop_dbs: Vec<f32>,
}

impl HopAccumulator {
    fn new(rate: u32, hop_ms: u32) -> Self {
        let rate = rate.max(1);
        let hop_ms = hop_ms.clamp(5, 200);
        let hop_samples = ((u64::from(rate) * u64::from(hop_ms)) / 1000).max(1) as usize;
        Self {
            hop_samples,
            cur_sq_sum: 0.0,
            cur_count: 0,
            total_sq_sum: 0.0,
            total_samples: 0,
            peak_abs: 0.0,
            hop_dbs: Vec::new(),
        }
    }

    fn push(&mut self, mono: &[f32]) {
        for &s in mono {
            let s_f = if s.is_finite() { s } else { 0.0 };
            let abs = s_f.abs();
            if abs > self.peak_abs {
                self.peak_abs = abs;
            }
            let sq = f64::from(s_f) * f64::from(s_f);
            self.cur_sq_sum += sq;
            self.cur_count += 1;
            self.total_sq_sum += sq;
            self.total_samples = self.total_samples.saturating_add(1);
            if self.cur_count >= self.hop_samples {
                let rms = (self.cur_sq_sum / self.cur_count as f64).sqrt();
                self.hop_dbs.push(amp_to_db(rms));
                self.cur_sq_sum = 0.0;
                self.cur_count = 0;
            }
        }
    }

    fn finish_hops(&mut self) {
        if self.cur_count > 0 {
            let rms = (self.cur_sq_sum / self.cur_count as f64).sqrt();
            self.hop_dbs.push(amp_to_db(rms));
            self.cur_sq_sum = 0.0;
            self.cur_count = 0;
        }
    }
}

/// Analyzes an in-memory mono f32 buffer into silence gaps, speech spans,
/// beat peaks, tempo, and overall loudness.
pub fn analyze_samples(
    media: MediaId,
    sample_rate: u32,
    samples: &[f32],
    opts: SilenceOptions,
) -> MediaSenseReport {
    let rate = sample_rate.max(1);
    let duration = Tick::from_seconds_f64(samples.len() as f64 / f64::from(rate));
    let mut flux = LowFlux::new(rate);
    let mut acc = HopAccumulator::new(rate, opts.hop_ms);
    for chunk in samples.chunks(BLOCK) {
        flux.push(chunk);
        acc.push(chunk);
    }
    build_report(media, duration, rate, acc, flux, opts)
}

/// Synchronously runs Media Sense on `info` (stream 0).
pub fn analyze_media_sync(
    info: &MediaInfo,
    stream: u16,
    opts: SilenceOptions,
) -> Result<MediaSenseReport, String> {
    analyze_reader(info, stream, opts, &mut |_| true)
}

fn analyze_reader(
    info: &MediaInfo,
    stream: u16,
    opts: SilenceOptions,
    tick: &mut dyn FnMut(f64) -> bool,
) -> Result<MediaSenseReport, String> {
    let mut reader = bv_media::open_audio_stream(info, stream).map_err(|e| e.to_string())?;
    let rate = reader.sample_rate().0.max(1);
    let total = (info.duration.as_seconds_f64() * f64::from(rate)).ceil() as i64;
    let mut flux = LowFlux::new(rate);
    let mut acc = HopAccumulator::new(rate, opts.hop_ms);
    let mut pos = 0i64;
    while pos < total {
        let n = ((total - pos) as usize).min(BLOCK);
        let buf = reader.read(pos, n).map_err(|e| e.to_string())?;
        let mono = crate::audio_sync::mono(&buf);
        flux.push(&mono);
        acc.push(&mono);
        pos += n as i64;
        if !tick(n as f64 / f64::from(rate)) {
            return Err(CANCELED.into());
        }
    }
    Ok(build_report(info.id, info.duration, rate, acc, flux, opts))
}

fn build_report(
    media: MediaId,
    duration: Tick,
    rate: u32,
    mut acc: HopAccumulator,
    flux: LowFlux,
    opts: SilenceOptions,
) -> MediaSenseReport {
    acc.finish_hops();
    let hop_secs = acc.hop_samples as f64 / f64::from(rate.max(1));
    let min_silence_secs = f64::from(opts.min_silence_ms) / 1000.0;
    let pad_secs = f64::from(opts.pad_ms) / 1000.0;
    let total_secs = duration.as_seconds_f64().max(0.0);

    let (silences, speech_spans) = extract_silences_and_speech(
        &acc.hop_dbs,
        hop_secs,
        total_secs,
        opts.threshold_db,
        min_silence_secs,
        pad_secs,
    );
    let total_silence_secs: f64 = silences.iter().map(|g| g.duration_secs()).sum();

    let found = flux.finish();
    let beats = crate::beats_kept(&found.beats(), 0.35)
        .into_iter()
        .map(|b| BeatPeak {
            time_secs: b.time,
            strength: b.strength,
        })
        .collect();
    let tempo_bpm = found.tempo();
    let loudness_rms_db = if acc.total_samples > 0 {
        amp_to_db((acc.total_sq_sum / acc.total_samples as f64).sqrt())
    } else {
        -120.0
    };
    let peak_db = if acc.peak_abs > 0.0 {
        amp_to_db(f64::from(acc.peak_abs))
    } else {
        -120.0
    };

    MediaSenseReport {
        media,
        duration,
        silences,
        speech_spans,
        total_silence_secs,
        beats,
        tempo_bpm,
        loudness_rms_db,
        peak_db,
    }
}

fn extract_silences_and_speech(
    hop_dbs: &[f32],
    hop_secs: f64,
    total_secs: f64,
    threshold_db: f32,
    min_silence_secs: f64,
    pad_secs: f64,
) -> (Vec<SilenceGap>, Vec<SpeechSpan>) {
    let mut raw_silences: Vec<(f64, f64, f32)> = Vec::new();
    let mut run_start: Option<usize> = None;
    let mut db_sum = 0.0f64;

    for (i, &db) in hop_dbs.iter().enumerate() {
        if db < threshold_db {
            if run_start.is_none() {
                run_start = Some(i);
                db_sum = 0.0;
            }
            db_sum += f64::from(db);
        } else if let Some(s) = run_start.take() {
            push_if_long_enough(
                s,
                i,
                db_sum,
                hop_secs,
                total_secs,
                min_silence_secs,
                pad_secs,
                &mut raw_silences,
            );
        }
    }
    if let Some(s) = run_start {
        push_if_long_enough(
            s,
            hop_dbs.len(),
            db_sum,
            hop_secs,
            total_secs,
            min_silence_secs,
            pad_secs,
            &mut raw_silences,
        );
    }

    let silences: Vec<SilenceGap> = raw_silences
        .iter()
        .map(|&(s, e, avg_db)| SilenceGap {
            start: Tick::from_seconds_f64(s),
            end: Tick::from_seconds_f64(e),
            avg_db,
        })
        .collect();

    // Compute complementary speech spans across [0, total_secs].
    let mut speech_spans = Vec::new();
    let mut cursor = 0.0f64;
    for &(s, e, _) in &raw_silences {
        if s > cursor + 0.01 {
            let avg_db = avg_db_in_range(hop_dbs, hop_secs, cursor, s);
            speech_spans.push(SpeechSpan {
                start: Tick::from_seconds_f64(cursor),
                end: Tick::from_seconds_f64(s),
                avg_db,
            });
        }
        cursor = cursor.max(e);
    }
    if total_secs > cursor + 0.01 {
        let avg_db = avg_db_in_range(hop_dbs, hop_secs, cursor, total_secs);
        speech_spans.push(SpeechSpan {
            start: Tick::from_seconds_f64(cursor),
            end: Tick::from_seconds_f64(total_secs),
            avg_db,
        });
    }

    (silences, speech_spans)
}

#[allow(clippy::too_many_arguments)]
fn push_if_long_enough(
    start_hop: usize,
    end_hop: usize,
    db_sum: f64,
    hop_secs: f64,
    total_secs: f64,
    min_silence_secs: f64,
    pad_secs: f64,
    out: &mut Vec<(f64, f64, f32)>,
) {
    let raw_s = (start_hop as f64 * hop_secs).min(total_secs);
    let raw_e = (end_hop as f64 * hop_secs).min(total_secs);
    if raw_e - raw_s < min_silence_secs {
        return;
    }
    // Keep pre/post speech breathing room; edge silences only pad the speech side.
    let pad_l = if start_hop == 0 { 0.0 } else { pad_secs };
    let pad_r = if raw_e >= total_secs - 1e-4 { 0.0 } else { pad_secs };
    let s = (raw_s + pad_l).min(total_secs);
    let e = (raw_e - pad_r).max(s);
    if e - s >= 0.05 {
        let count = end_hop.saturating_sub(start_hop).max(1) as f64;
        out.push((s, e, (db_sum / count) as f32));
    }
}

fn avg_db_in_range(hop_dbs: &[f32], hop_secs: f64, start: f64, end: f64) -> f32 {
    if hop_dbs.is_empty() || hop_secs <= 0.0 {
        return -120.0;
    }
    let a = ((start / hop_secs).floor() as usize).min(hop_dbs.len());
    let b = ((end / hop_secs).ceil() as usize).min(hop_dbs.len());
    if b <= a {
        return -120.0;
    }
    let sum: f64 = hop_dbs[a..b].iter().map(|&v| f64::from(v)).sum();
    (sum / (b - a) as f64) as f32
}

/// Extracts `range` (or whole `info`) from audio stream `stream` into a 16 kHz
/// mono 16-bit PCM WAV file for local `whisper-cli` or API transcription.
/// Returns the number of written frames.
pub fn extract_mono_16k_wav(
    info: &MediaInfo,
    stream: u16,
    range: Option<TimeRange>,
    out_wav: &Path,
) -> Result<u64, String> {
    let mut reader = bv_media::open_audio_stream(info, stream).map_err(|e| e.to_string())?;
    let in_rate = reader.sample_rate().0.max(1);
    let (start_secs, end_secs) = match range {
        Some(r) => (
            r.start.as_seconds_f64().max(0.0),
            r.end().as_seconds_f64().max(0.0),
        ),
        None => (0.0, info.duration.as_seconds_f64().max(0.0)),
    };
    let start_sample = (start_secs * f64::from(in_rate)).floor() as i64;
    let end_sample = (end_secs * f64::from(in_rate)).ceil() as i64;
    if end_sample <= start_sample {
        return Err("audio range has zero duration".into());
    }

    let file = std::fs::File::create(out_wav)
        .map_err(|e| format!("could not create wav {}: {e}", out_wav.display()))?;
    let mut writer = WavWriter::new(
        BufWriter::new(file),
        WHISPER_SAMPLE_RATE,
        1,
        SampleFormat::Int(16),
    )
    .map_err(|e| e.to_string())?;

    let mut resampler =
        LinearResampler::with_step(f64::from(in_rate) / f64::from(WHISPER_SAMPLE_RATE), 1);
    let mut pos = start_sample;
    let mut written = 0u64;
    while pos < end_sample {
        let n = ((end_sample - pos) as usize).min(BLOCK);
        let buf = reader.read(pos, n).map_err(|e| e.to_string())?;
        let mono = crate::audio_sync::mono(&buf);
        let resampled = if in_rate == WHISPER_SAMPLE_RATE {
            vec![mono]
        } else {
            resampler.process(&[mono])
        };
        if let Some(ch) = resampled.first()
            && !ch.is_empty()
        {
            written = written.saturating_add(ch.len() as u64);
            writer.write_planar(&resampled).map_err(|e| e.to_string())?;
        }
        pos += n as i64;
    }
    writer.finish().map_err(|e| e.to_string())?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_silence_gaps_and_preserves_speech_padding() {
        let rate = 16_000u32;
        let total_secs = 4.0f64;
        let n = (rate as f64 * total_secs) as usize;
        let mut samples = vec![0.0f32; n];

        // Speech-like 220 Hz burst at [0.2s .. 1.2s] and [2.4s .. 3.6s].
        // Silence gap is cleanly [1.2s .. 2.4s] (1.2s long), plus [0.0..0.2] and [3.6..4.0].
        for (i, s) in samples.iter_mut().enumerate() {
            let t = i as f64 / f64::from(rate);
            if (0.2..1.2).contains(&t) || (2.4..3.6).contains(&t) {
                *s = 0.25 * (std::f64::consts::TAU * 220.0 * t).sin() as f32;
            }
        }

        let opts = SilenceOptions {
            threshold_db: -35.0,
            min_silence_ms: 400,
            pad_ms: 80,
            hop_ms: 20,
        };
        let report = analyze_samples(MediaId(1), rate, &samples, opts);

        // Expect 1 major middle silence around [1.28s .. 2.32s] (padded by 80ms),
        // edge [3.60..4.00] near threshold/duration check, and 2 speech spans.
        assert!(
            report.silences.iter().any(|g| {
                let s = g.start.as_seconds_f64();
                let e = g.end.as_seconds_f64();
                (s - 1.28).abs() < 0.05 && (e - 2.32).abs() < 0.05
            }),
            "expected middle silence near [1.28, 2.32], got {:?}",
            report.silences
        );
        assert!(report.speech_spans.len() >= 2);
        assert!(report.total_silence_secs > 0.9);
        assert!(report.loudness_rms_db > -30.0);
        assert!(report.peak_db > -15.0);
    }

    #[test]
    fn handles_empty_and_zero_rate_samples_without_panicking() {
        let report = analyze_samples(MediaId(9), 0, &[], SilenceOptions::default());
        assert!(report.silences.is_empty());
        assert!(report.speech_spans.is_empty());
        assert_eq!(report.total_silence_secs, 0.0);
    }
}
