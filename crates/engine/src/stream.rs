//! Live RTMP / RTMPS / SRT streaming output for ConsLab Live Studio.
//!
//! Uses `bv_mf`'s hardware/software H.264 and AAC encoders (`VideoEncoder`,
//! `AudioEncoder`) and frames packets into FLV/RTMP:
//! - Both `rtmp://` (TikTok Live, YouTube Live, Twitch) and TLS `rtmps://`
//!   (Facebook Live, Kick) connect natively over `TcpStream` (+ OS-native
//!   TLS via `native-tls`) with no external `ffmpeg` binary required.
//! - `srt://` pipes MPEG-TS to system `ffmpeg` (with libsrt) on PATH.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bv_core::{FieldOrder, FrameRate};
use bv_mf::{
    AudioEncoder, AudioEncoderSettings, Codec, RateControl, Vendor, VideoEncoder,
    VideoEncoderSettings, encoders,
};
use serde::{Deserialize, Serialize};

const DEFAULT_RTMP_PORT: u16 = 1935;
const DEFAULT_RTMPS_PORT: u16 = 443;
const RTMP_CHUNK_SIZE: usize = 4096;
const VIDEO_QUEUE_CAP: usize = 4;
const AUDIO_QUEUE_CAP: usize = 32;

/// Target streaming platform preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamPlatform {
    #[default]
    Facebook,
    TikTok,
    YouTube,
    Twitch,
    Kick,
    Custom,
}

impl StreamPlatform {
    pub const ALL: [StreamPlatform; 6] = [
        StreamPlatform::Facebook,
        StreamPlatform::TikTok,
        StreamPlatform::YouTube,
        StreamPlatform::Twitch,
        StreamPlatform::Kick,
        StreamPlatform::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StreamPlatform::Facebook => "Facebook Live",
            StreamPlatform::TikTok => "TikTok Live",
            StreamPlatform::YouTube => "YouTube Live",
            StreamPlatform::Twitch => "Twitch",
            StreamPlatform::Kick => "Kick",
            StreamPlatform::Custom => "Custom RTMP / RTMPS / SRT",
        }
    }

    pub fn default_server_url(self) -> &'static str {
        match self {
            StreamPlatform::Facebook => "rtmps://live-api-s.facebook.com:443/rtmp/",
            StreamPlatform::TikTok => "rtmp://push.tiktokv.com/live/",
            StreamPlatform::YouTube => "rtmp://a.rtmp.youtube.com/live2",
            StreamPlatform::Twitch => "rtmp://live.twitch.tv/app",
            StreamPlatform::Kick => "rtmps://fa723fc1b171.global-contribute.live-video.net/app/",
            StreamPlatform::Custom => "",
        }
    }
}

/// Output resolution and bitrate preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamQuality {
    Hd1440p30,
    Hd1080p60High,
    Hd1080p60,
    #[default]
    Hd1080p30,
    Screen1080p15,
    Hd720p30,
}

impl StreamQuality {
    pub const ALL: [StreamQuality; 6] = [
        StreamQuality::Hd1440p30,
        StreamQuality::Hd1080p60High,
        StreamQuality::Hd1080p60,
        StreamQuality::Hd1080p30,
        StreamQuality::Screen1080p15,
        StreamQuality::Hd720p30,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StreamQuality::Hd1440p30 => "1440p 30 fps (8000 kbps)",
            StreamQuality::Hd1080p60High => "1080p 60 fps High (8000 kbps)",
            StreamQuality::Hd1080p60 => "1080p 60 fps (6000 kbps)",
            StreamQuality::Hd1080p30 => "1080p 30 fps (4500 kbps)",
            StreamQuality::Screen1080p15 => "1080p 15 fps Sharp Text (3000 kbps)",
            StreamQuality::Hd720p30 => "720p 30 fps (3000 kbps)",
        }
    }

    pub fn params(self) -> (u32, u32, u32, u32) {
        match self {
            StreamQuality::Hd1440p30 => (2560, 1440, 30, 8000),
            StreamQuality::Hd1080p60High => (1920, 1080, 60, 8000),
            StreamQuality::Hd1080p60 => (1920, 1080, 60, 6000),
            StreamQuality::Hd1080p30 => (1920, 1080, 30, 4500),
            StreamQuality::Screen1080p15 => (1920, 1080, 15, 3000),
            StreamQuality::Hd720p30 => (1280, 720, 30, 3000),
        }
    }
}

/// Bitrate allocation strategy for the live H.264 encoder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamRateMode {
    /// Peak-constrained VBR (+50% peak headroom) for sharper text and fine detail.
    #[default]
    SmartVbr,
    /// Strict Constant Bitrate (required by some RTMP servers).
    Cbr,
}

impl StreamRateMode {
    pub const ALL: [StreamRateMode; 2] = [StreamRateMode::SmartVbr, StreamRateMode::Cbr];

    /// Maps the target average `bitrate_bps` to `(RateControl, max_bitrate_bps)`.
    pub fn encoder_params(self, bitrate_bps: u32) -> (RateControl, u32) {
        match self {
            StreamRateMode::SmartVbr => (
                RateControl::Vbr,
                bitrate_bps.saturating_mul(3) / 2,
            ),
            StreamRateMode::Cbr => (RateControl::Cbr, bitrate_bps),
        }
    }
}

/// Configuration for a live stream session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamConfig {
    pub server_url: String,
    pub stream_key: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_kbps: u32,
    pub rate_mode: StreamRateMode,
}

impl Default for StreamConfig {
    fn default() -> Self {
        let (width, height, fps, video_bitrate_kbps) = StreamQuality::default().params();
        Self {
            server_url: StreamPlatform::Facebook.default_server_url().to_string(),
            stream_key: String::new(),
            width,
            height,
            fps,
            video_bitrate_kbps,
            audio_bitrate_kbps: 160,
            rate_mode: StreamRateMode::default(),
        }
    }
}

/// Parsed RTMP / RTMPS endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtmpTarget {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
    pub tc_url: String,
    pub stream_key: String,
}

impl RtmpTarget {
    /// Full publish URL (`<server_url>/<stream_key>`).
    pub fn full_url(&self) -> String {
        let base = self.tc_url.trim_end_matches('/');
        format!("{base}/{}", self.stream_key)
    }
}

/// Parsed streaming endpoint (`rtmp://`, `rtmps://`, or `srt://`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamTarget {
    Rtmp(RtmpTarget),
    Srt { url: String },
}

/// Parses and validates a pasted Server URL + Stream Key / Token (`rtmp://`,
/// `rtmps://`, or `srt://`).
pub fn parse_stream_target(server_url: &str, stream_key: &str) -> Result<StreamTarget, String> {
    let raw = server_url.trim();
    if let Some(rest) = raw.strip_prefix("srt://") {
        let authority = rest.split(['/', '?']).next().unwrap_or("");
        if authority.is_empty() || raw.chars().any(char::is_whitespace) {
            return Err("SRT URL must be in the form srt://host:port.".into());
        }
        let key = stream_key.trim();
        if key.chars().any(char::is_whitespace) {
            return Err("Stream Key / streamid cannot contain spaces.".into());
        }
        let url = if !key.is_empty() && !raw.contains("streamid=") {
            let sep = if raw.contains('?') { '&' } else { '?' };
            format!("{raw}{sep}streamid={key}")
        } else {
            raw.to_string()
        };
        return Ok(StreamTarget::Srt { url });
    }
    parse_rtmp_url(server_url, stream_key).map(StreamTarget::Rtmp)
}

/// Parses and validates a pasted Server URL + Stream Key / Token.
pub fn parse_rtmp_url(server_url: &str, stream_key: &str) -> Result<RtmpTarget, String> {
    let key = stream_key.trim();
    if key.is_empty() {
        return Err("Please paste your Stream Key / Token first.".into());
    }
    if key.chars().any(char::is_whitespace) {
        return Err("Stream Key cannot contain spaces or line breaks.".into());
    }

    let raw = server_url.trim();
    let (tls, rest) = if let Some(r) = raw.strip_prefix("rtmps://") {
        (true, r)
    } else if let Some(r) = raw.strip_prefix("rtmp://") {
        (false, r)
    } else {
        return Err("Server URL must start with rtmp://, rtmps://, or srt://.".into());
    };

    let (authority, app_raw) = match rest.split_once('/') {
        Some((a, p)) => (a, p),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err("Server URL is missing a hostname.".into());
    }

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let parsed_port = p
            .parse::<u16>()
            .map_err(|_| format!("Invalid port in Server URL: {p}"))?;
        if h.is_empty() {
            return Err("Server URL is missing a hostname.".into());
        }
        (h.to_string(), parsed_port)
    } else {
        let default_port = if tls {
            DEFAULT_RTMPS_PORT
        } else {
            DEFAULT_RTMP_PORT
        };
        (authority.to_string(), default_port)
    };

    let app = app_raw.trim_matches('/').to_string();
    let scheme = if tls { "rtmps" } else { "rtmp" };
    let tc_url = if app.is_empty() {
        format!("{scheme}://{authority}")
    } else {
        format!("{scheme}://{authority}/{app}")
    };

    Ok(RtmpTarget {
        tls,
        host,
        port,
        app,
        tc_url,
        stream_key: key.to_string(),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StreamStatus {
    #[default]
    Offline,
    Connecting,
    Live,
    Error,
}

#[derive(Clone, Debug, Default)]
pub struct StreamStats {
    pub status: StreamStatus,
    pub elapsed_secs: u64,
    pub kbps: u32,
    pub frames_sent: u64,
    pub frames_dropped: u64,
    pub error: Option<String>,
}

enum MediaChunk {
    VideoRgba {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    AudioStereo(Vec<f32>),
}

/// Active background live stream session.
#[derive(Debug)]
pub struct LiveStreamer {
    tx_video: SyncSender<MediaChunk>,
    tx_audio: SyncSender<MediaChunk>,
    stop: Arc<AtomicBool>,
    stats: Arc<Mutex<StreamStats>>,
    thread: Option<JoinHandle<()>>,
}

impl LiveStreamer {
    /// Starts encoding and publishing to `config`'s RTMP / RTMPS / SRT server.
    pub fn start(config: StreamConfig) -> Result<Self, String> {
        let target = parse_stream_target(&config.server_url, &config.stream_key)?;
        let (tx_video, rx_video) = mpsc::sync_channel(VIDEO_QUEUE_CAP);
        let (tx_audio, rx_audio) = mpsc::sync_channel(AUDIO_QUEUE_CAP);
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Mutex::new(StreamStats {
            status: StreamStatus::Connecting,
            ..StreamStats::default()
        }));

        let stop_bg = Arc::clone(&stop);
        let stats_bg = Arc::clone(&stats);
        let thread = std::thread::Builder::new()
            .name("bv-live-stream".into())
            .spawn(move || {
                stream_worker(target, config, rx_video, rx_audio, &stop_bg, &stats_bg);
            })
            .map_err(|e| format!("Could not start streaming thread: {e}"))?;

        Ok(Self {
            tx_video,
            tx_audio,
            stop,
            stats,
            thread: Some(thread),
        })
    }

    /// Queues a composited RGBA frame (non-blocking; drops if upload is behind).
    pub fn push_video_rgba(&self, width: u32, height: u32, rgba: &[u8]) {
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        let msg = MediaChunk::VideoRgba {
            width,
            height,
            rgba: rgba.to_vec(),
        };
        if self.tx_video.try_send(msg).is_err()
            && let Ok(mut s) = self.stats.lock()
        {
            s.frames_dropped += 1;
        }
    }

    /// Queues interleaved stereo 48 kHz f32 audio samples.
    pub fn push_audio(&self, samples: &[f32]) {
        if self.stop.load(Ordering::Relaxed) || samples.is_empty() {
            return;
        }
        let _ = self
            .tx_audio
            .try_send(MediaChunk::AudioStereo(samples.to_vec()));
    }

    pub fn stats(&self) -> StreamStats {
        self.stats
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// Stops streaming and waits cleanly for the worker thread.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for LiveStreamer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn set_stats_error(stats: &Mutex<StreamStats>, msg: String) {
    if let Ok(mut s) = stats.lock() {
        s.status = StreamStatus::Error;
        s.error = Some(msg);
    }
}

fn stream_worker(
    target: StreamTarget,
    config: StreamConfig,
    rx_video: Receiver<MediaChunk>,
    rx_audio: Receiver<MediaChunk>,
    stop: &AtomicBool,
    stats: &Mutex<StreamStats>,
) {
    let w = (config.width & !1).max(2);
    let h = (config.height & !1).max(2);
    let fps = config.fps.max(1);
    let bitrate_bps = config.video_bitrate_kbps.saturating_mul(1000).max(300_000);

    let vendor = encoders()
        .iter()
        .find(|e| e.codec == Codec::H264)
        .map_or(Vendor::Software, |e| e.vendor);

    let (rate_control, max_bitrate) = config.rate_mode.encoder_params(bitrate_bps);
    let mut venc = match VideoEncoder::new(VideoEncoderSettings {
        codec: Codec::H264,
        vendor,
        width: w,
        height: h,
        frame_rate: FrameRate::new(fps, 1),
        bitrate: bitrate_bps,
        max_bitrate,
        rate_control,
        gop: fps * 2,
        ten_bit: false,
        field_order: FieldOrder::Progressive,
    }) {
        Ok(v) => v,
        Err(e) => {
            set_stats_error(stats, format!("H.264 encoder unavailable: {e}"));
            return;
        }
    };

    let mut aenc = match AudioEncoder::new(AudioEncoderSettings {
        codec: Codec::Aac,
        sample_rate: 48_000,
        channels: 2,
        bitrate: config.audio_bitrate_kbps.saturating_mul(1000).max(64_000),
        bits: 16,
    }) {
        Ok(a) => a,
        Err(e) => {
            set_stats_error(stats, format!("AAC encoder unavailable: {e}"));
            return;
        }
    };

    let mut sink = match Publisher::connect(&target, w, h, fps, &config) {
        Ok(p) => p,
        Err(e) => {
            set_stats_error(stats, e);
            return;
        }
    };

    let mut avcc_sent = false;
    if let Some(seq) = venc.sequence_header()
        && let Some(avcc) = avcc_record(&seq)
    {
        if let Err(e) = sink.send_video_seq_header(&avcc) {
            set_stats_error(stats, e);
            return;
        }
        avcc_sent = true;
    }

    let aac_cfg = if aenc.config().is_empty() {
        bv_mp4::aac_config(48_000, 2)
    } else {
        aenc.config().to_vec()
    };
    if let Err(e) = sink.send_audio_seq_header(&aac_cfg) {
        set_stats_error(stats, e);
        return;
    }

    let start = Instant::now();
    if let Ok(mut s) = stats.lock() {
        s.status = StreamStatus::Live;
        s.error = None;
    }

    let frame_dur_hns = 10_000_000i64 / i64::from(fps);
    let mut frame_index: i64 = 0;
    let mut audio_ts_ms: u32 = 0;
    let mut bytes_window: u64 = 0;
    let mut window_start = Instant::now();
    let mut last_nv12 = vec![16u8; (w * h + w * h / 2) as usize];
    // Fill UV chroma to neutral 128 for black initial frame.
    last_nv12[(w * h) as usize..].fill(128);
    let mut audio_buf: Vec<f32> = Vec::new();
    let mut last_real_audio = Instant::now() - Duration::from_secs(1);

    while !stop.load(Ordering::Relaxed) {
        while let Ok(chunk) = rx_video.try_recv() {
            if let MediaChunk::VideoRgba {
                width,
                height,
                rgba,
            } = chunk
            {
                rgba_to_nv12_into(width, height, &rgba, w, h, &mut last_nv12);
            }
        }
        while let Ok(chunk) = rx_audio.try_recv() {
            if let MediaChunk::AudioStereo(samples) = chunk {
                audio_buf.extend_from_slice(&samples);
                last_real_audio = Instant::now();
            }
        }

        // Encode queued audio in 1024-sample stereo frames (2048 f32 values).
        while audio_buf.len() >= 2048 {
            let chunk: Vec<f32> = audio_buf.drain(..2048).collect();
            if let Ok(packets) = aenc.encode(&chunk) {
                for pkt in packets {
                    let payload = aac_frame_payload(&pkt.data);
                    let ts_ms = (pkt.time.max(0) / 10_000) as u32;
                    audio_ts_ms = audio_ts_ms.max(ts_ms);
                    if let Err(e) = sink.send_audio(audio_ts_ms, &payload) {
                        set_stats_error(stats, e);
                        return;
                    }
                    bytes_window += payload.len() as u64;
                }
            }
        }

        let target_frames = (start.elapsed().as_secs_f64() * f64::from(fps)).floor() as i64;
        // Keep AAC audio flowing with silence only when no live audio arrived recently.
        let target_audio_chunks = (start.elapsed().as_secs_f64() * 48_000.0 / 1024.0).floor() as i64;
        let sent_audio_chunks = i64::from(audio_ts_ms) * 48 / 1024;
        if last_real_audio.elapsed() > Duration::from_millis(150)
            && audio_buf.len() < 2048
            && sent_audio_chunks < target_audio_chunks
        {
            let silence = [0.0f32; 2048];
            if let Ok(packets) = aenc.encode(&silence) {
                for pkt in packets {
                    let payload = aac_frame_payload(&pkt.data);
                    let ts_ms = (pkt.time.max(0) / 10_000) as u32;
                    audio_ts_ms = audio_ts_ms.max(ts_ms).max((frame_index.max(0) as u32) * 1000 / fps);
                    if let Err(e) = sink.send_audio(audio_ts_ms, &payload) {
                        set_stats_error(stats, e);
                        return;
                    }
                    bytes_window += payload.len() as u64;
                }
            }
        }
        if frame_index <= target_frames {
            let pts_hns = frame_index * frame_dur_hns;
            match venc.encode_packed(&last_nv12, pts_hns, frame_dur_hns) {
                Ok(packets) => {
                    for pkt in packets {
                        if !avcc_sent && let Some(avcc) = avcc_record(&pkt.data) {
                            if let Err(e) = sink.send_video_seq_header(&avcc) {
                                set_stats_error(stats, e);
                                return;
                            }
                            avcc_sent = true;
                        }
                        let payload = avc_video_payload(&pkt.data, pkt.keyframe, 0);
                        let ts_ms = (pkt.time.max(0) / 10_000) as u32;
                        if let Err(e) = sink.send_video(ts_ms, &payload) {
                            set_stats_error(stats, e);
                            return;
                        }
                        bytes_window += payload.len() as u64;
                    }
                }
                Err(e) => {
                    set_stats_error(stats, format!("Video encode failed: {e}"));
                    return;
                }
            }
            frame_index += 1;
            if let Ok(mut s) = stats.lock() {
                s.frames_sent = frame_index as u64;
                s.elapsed_secs = start.elapsed().as_secs();
            }
        } else {
            std::thread::sleep(Duration::from_millis(8));
        }

        let win_secs = window_start.elapsed().as_secs_f64();
        if win_secs >= 1.0 {
            let kbps = ((bytes_window as f64 * 8.0) / (win_secs * 1000.0)).round() as u32;
            if let Ok(mut s) = stats.lock() {
                s.kbps = kbps;
                s.elapsed_secs = start.elapsed().as_secs();
            }
            bytes_window = 0;
            window_start = Instant::now();
        }
    }

    let _ = venc.finish();
    let _ = aenc.finish();
    sink.close();
}

/// Publishing transport: native TCP RTMP (`rtmp://`) or FFmpeg pipe (`rtmps://` / `srt://`).
enum Publisher {
    NativeRtmp(RtmpConn),
    FfmpegPipe { child: Child, stdin: ChildStdin },
}

impl Publisher {
    fn connect(
        target: &StreamTarget,
        width: u32,
        height: u32,
        fps: u32,
        config: &StreamConfig,
    ) -> Result<Self, String> {
        match target {
            StreamTarget::Srt { url } => Self::connect_ffmpeg_pipe(
                "mpegts",
                url,
                "SRT streaming requires FFmpeg (with libsrt) on PATH.",
            ),
            StreamTarget::Rtmp(rtmp) => {
                let mut conn = RtmpConn::connect(rtmp)?;
                conn.send_metadata(
                    width,
                    height,
                    fps,
                    config.video_bitrate_kbps,
                    config.audio_bitrate_kbps,
                )?;
                Ok(Self::NativeRtmp(conn))
            }
        }
    }

    fn connect_ffmpeg_pipe(out_format: &str, url: &str, err_msg: &str) -> Result<Self, String> {
        let mut cmd = ffmpeg_cmd();
        cmd.args([
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "flv",
            "-i",
            "pipe:0",
            "-c",
            "copy",
            "-f",
            out_format,
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|_| err_msg.to_string())?;
        let Some(mut stdin) = child.stdin.take() else {
            return Err("Could not open FFmpeg stdin for streaming.".into());
        };
        // Standard FLV header: 'F','L','V', version 1, audio+video flags (0x05), data offset 9, PrevTagSize0 (0).
        let flv_header = [b'F', b'L', b'V', 0x01, 0x05, 0, 0, 0, 0x09, 0, 0, 0, 0];
        stdin
            .write_all(&flv_header)
            .map_err(|e| format!("Failed writing FLV header to FFmpeg: {e}"))?;
        Ok(Self::FfmpegPipe { child, stdin })
    }

    fn send_video_seq_header(&mut self, avcc: &[u8]) -> Result<(), String> {
        let mut payload = Vec::with_capacity(5 + avcc.len());
        payload.extend_from_slice(&[0x17, 0x00, 0x00, 0x00, 0x00]);
        payload.extend_from_slice(avcc);
        self.send_video(0, &payload)
    }

    fn send_audio_seq_header(&mut self, aac_cfg: &[u8]) -> Result<(), String> {
        let mut payload = Vec::with_capacity(2 + aac_cfg.len());
        payload.extend_from_slice(&[0xAF, 0x00]);
        payload.extend_from_slice(aac_cfg);
        self.send_audio(0, &payload)
    }

    fn send_video(&mut self, ts_ms: u32, payload: &[u8]) -> Result<(), String> {
        match self {
            Self::NativeRtmp(c) => c.send_message(6, ts_ms, 9, 1, payload),
            Self::FfmpegPipe { stdin, .. } => write_flv_tag(stdin, 9, ts_ms, payload),
        }
    }

    fn send_audio(&mut self, ts_ms: u32, payload: &[u8]) -> Result<(), String> {
        match self {
            Self::NativeRtmp(c) => c.send_message(4, ts_ms, 8, 1, payload),
            Self::FfmpegPipe { stdin, .. } => write_flv_tag(stdin, 8, ts_ms, payload),
        }
    }

    fn close(self) {
        match self {
            Self::FfmpegPipe { mut child, stdin } => {
                drop(stdin);
                let _ = child.wait();
            }
            Self::NativeRtmp(mut conn) => {
                conn.stream.shutdown();
            }
        }
    }
}

fn ffmpeg_cmd() -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("ffmpeg");
        const NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(NO_WINDOW);
        c
    }
    #[cfg(not(windows))]
    {
        Command::new("ffmpeg")
    }
}

fn write_flv_tag(
    w: &mut dyn Write,
    tag_type: u8,
    ts_ms: u32,
    payload: &[u8],
) -> Result<(), String> {
    let tag = build_flv_tag(tag_type, ts_ms, payload);
    w.write_all(&tag)
        .map_err(|e| format!("Stream upload failed: {e}"))
}

pub(crate) fn build_flv_tag(tag_type: u8, ts_ms: u32, payload: &[u8]) -> Vec<u8> {
    let size = payload.len() as u32;
    let total_tag_size = 11 + size;
    let mut out = Vec::with_capacity(11 + payload.len() + 4);
    out.push(tag_type);
    out.push(((size >> 16) & 0xFF) as u8);
    out.push(((size >> 8) & 0xFF) as u8);
    out.push((size & 0xFF) as u8);
    out.push(((ts_ms >> 16) & 0xFF) as u8);
    out.push(((ts_ms >> 8) & 0xFF) as u8);
    out.push((ts_ms & 0xFF) as u8);
    out.push(((ts_ms >> 24) & 0xFF) as u8);
    out.extend_from_slice(&[0, 0, 0]); // StreamID = 0
    out.extend_from_slice(payload);
    out.extend_from_slice(&total_tag_size.to_be_bytes());
    out
}

/// Transport stream for native `rtmp://` (TCP) and `rtmps://` (OS TLS).
enum RtmpStream {
    Plain(TcpStream),
    Tls(Box<native_tls::TlsStream<TcpStream>>),
}

impl RtmpStream {
    fn set_read_timeout(&self, dur: Option<Duration>) {
        match self {
            Self::Plain(s) => {
                let _ = s.set_read_timeout(dur);
            }
            Self::Tls(s) => {
                let _ = s.get_ref().set_read_timeout(dur);
            }
        }
    }

    fn shutdown(&mut self) {
        match self {
            Self::Plain(s) => {
                let _ = s.shutdown(std::net::Shutdown::Write);
            }
            Self::Tls(s) => {
                let _ = s.shutdown();
                let _ = s.get_ref().shutdown(std::net::Shutdown::Write);
            }
        }
    }
}

impl Read for RtmpStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for RtmpStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

/// Minimal pure-Rust RTMP/RTMPS publishing client (`rtmp://` and `rtmps://`).
struct RtmpConn {
    stream: RtmpStream,
}

impl RtmpConn {
    fn connect(target: &RtmpTarget) -> Result<Self, String> {
        let addr = format!("{}:{}", target.host, target.port);
        let tcp = TcpStream::connect(&addr)
            .map_err(|e| format!("Could not connect to {addr}: {e}"))?;
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));

        let mut stream = if target.tls {
            let connector = native_tls::TlsConnector::new()
                .map_err(|e| format!("Could not initialize TLS: {e}"))?;
            let tls = connector
                .connect(&target.host, tcp)
                .map_err(|e| format!("TLS handshake with {} failed: {e}", target.host))?;
            RtmpStream::Tls(Box::new(tls))
        } else {
            RtmpStream::Plain(tcp)
        };

        // RTMP simple handshake: C0 (0x03) + C1 (1536 bytes).
        let mut c0_c1 = vec![0u8; 1537];
        c0_c1[0] = 0x03;
        stream
            .write_all(&c0_c1)
            .map_err(|e| format!("RTMP handshake write failed: {e}"))?;

        let mut s0 = [0u8; 1];
        stream
            .read_exact(&mut s0)
            .map_err(|e| format!("RTMP handshake read failed: {e}"))?;
        if s0[0] != 0x03 {
            return Err("Unsupported RTMP server handshake version.".into());
        }
        let mut s1 = vec![0u8; 1536];
        let mut s2 = vec![0u8; 1536];
        stream
            .read_exact(&mut s1)
            .map_err(|e| format!("RTMP S1 read failed: {e}"))?;
        stream
            .read_exact(&mut s2)
            .map_err(|e| format!("RTMP S2 read failed: {e}"))?;

        // C2 echoes S1.
        stream
            .write_all(&s1)
            .map_err(|e| format!("RTMP C2 write failed: {e}"))?;

        let mut conn = Self { stream };

        // Set Chunk Size to 4096.
        conn.send_message(2, 0, 1, 0, &(RTMP_CHUNK_SIZE as u32).to_be_bytes())?;

        // connect command.
        let mut connect_cmd = Vec::new();
        amf_string(&mut connect_cmd, "connect");
        amf_number(&mut connect_cmd, 1.0);
        amf_object(
            &mut connect_cmd,
            &[
                ("app", AmfVal::Str(&target.app)),
                ("type", AmfVal::Str("nonprivate")),
                ("flashVer", AmfVal::Str("FMLE/3.0 (compatible; ConsLab)")),
                ("tcUrl", AmfVal::Str(&target.tc_url)),
            ],
        );
        conn.send_message(3, 0, 20, 0, &connect_cmd)?;

        // Drain server handshake responses briefly before publish commands.
        conn.stream.set_read_timeout(Some(Duration::from_millis(400)));
        let mut scratch = [0u8; 4096];
        let _ = conn.stream.read(&mut scratch);
        conn.stream.set_read_timeout(Some(Duration::from_secs(10)));

        // releaseStream + FCPublish + createStream + publish.
        let mut rel = Vec::new();
        amf_string(&mut rel, "releaseStream");
        amf_number(&mut rel, 2.0);
        amf_null(&mut rel);
        amf_string(&mut rel, &target.stream_key);
        conn.send_message(3, 0, 20, 0, &rel)?;

        let mut fcp = Vec::new();
        amf_string(&mut fcp, "FCPublish");
        amf_number(&mut fcp, 3.0);
        amf_null(&mut fcp);
        amf_string(&mut fcp, &target.stream_key);
        conn.send_message(3, 0, 20, 0, &fcp)?;

        let mut create = Vec::new();
        amf_string(&mut create, "createStream");
        amf_number(&mut create, 4.0);
        amf_null(&mut create);
        conn.send_message(3, 0, 20, 0, &create)?;

        conn.stream.set_read_timeout(Some(Duration::from_millis(300)));
        let _ = conn.stream.read(&mut scratch);
        conn.stream.set_read_timeout(Some(Duration::from_secs(10)));

        let mut pub_cmd = Vec::new();
        amf_string(&mut pub_cmd, "publish");
        amf_number(&mut pub_cmd, 5.0);
        amf_null(&mut pub_cmd);
        amf_string(&mut pub_cmd, &target.stream_key);
        amf_string(&mut pub_cmd, "live");
        conn.send_message(8, 0, 20, 1, &pub_cmd)?;

        Ok(conn)
    }

    fn send_metadata(
        &mut self,
        width: u32,
        height: u32,
        fps: u32,
        video_kbps: u32,
        audio_kbps: u32,
    ) -> Result<(), String> {
        let mut meta = Vec::new();
        amf_string(&mut meta, "@setDataFrame");
        amf_string(&mut meta, "onMetaData");
        amf_ecma_array(
            &mut meta,
            &[
                ("width", AmfVal::Num(f64::from(width))),
                ("height", AmfVal::Num(f64::from(height))),
                ("videodatarate", AmfVal::Num(f64::from(video_kbps))),
                ("framerate", AmfVal::Num(f64::from(fps))),
                ("videocodecid", AmfVal::Num(7.0)),
                ("audiodatarate", AmfVal::Num(f64::from(audio_kbps))),
                ("audiosamplerate", AmfVal::Num(48000.0)),
                ("audiosamplesize", AmfVal::Num(16.0)),
                ("stereo", AmfVal::Bool(true)),
                ("audiocodecid", AmfVal::Num(10.0)),
            ],
        );
        self.send_message(4, 0, 18, 1, &meta)
    }

    fn send_message(
        &mut self,
        csid: u8,
        ts_ms: u32,
        msg_type: u8,
        stream_id: u32,
        payload: &[u8],
    ) -> Result<(), String> {
        let len = payload.len() as u32;
        let mut offset = 0usize;
        let mut first = true;
        while offset < payload.len() || first {
            if first {
                // fmt = 0 (11-byte message header).
                let mut hdr = [0u8; 12];
                hdr[0] = csid & 0x3F;
                let ts_hdr = ts_ms.min(0x00FF_FFFF);
                hdr[1] = ((ts_hdr >> 16) & 0xFF) as u8;
                hdr[2] = ((ts_hdr >> 8) & 0xFF) as u8;
                hdr[3] = (ts_hdr & 0xFF) as u8;
                hdr[4] = ((len >> 16) & 0xFF) as u8;
                hdr[5] = ((len >> 8) & 0xFF) as u8;
                hdr[6] = (len & 0xFF) as u8;
                hdr[7] = msg_type;
                hdr[8..12].copy_from_slice(&stream_id.to_le_bytes());
                self.stream
                    .write_all(&hdr)
                    .map_err(|e| format!("RTMP write failed: {e}"))?;
                if ts_ms >= 0x00FF_FFFF {
                    self.stream
                        .write_all(&ts_ms.to_be_bytes())
                        .map_err(|e| format!("RTMP timestamp write failed: {e}"))?;
                }
                first = false;
            } else {
                // fmt = 3 continuation chunk header.
                let cont = [0xC0 | (csid & 0x3F)];
                self.stream
                    .write_all(&cont)
                    .map_err(|e| format!("RTMP continuation write failed: {e}"))?;
            }

            let end = (offset + RTMP_CHUNK_SIZE).min(payload.len());
            if end > offset {
                self.stream
                    .write_all(&payload[offset..end])
                    .map_err(|e| format!("RTMP payload write failed: {e}"))?;
            }
            offset = end;
            if payload.is_empty() {
                break;
            }
        }
        Ok(())
    }
}

enum AmfVal<'a> {
    Str(&'a str),
    Num(f64),
    Bool(bool),
}

fn amf_null(out: &mut Vec<u8>) {
    out.push(0x05);
}

fn amf_number(out: &mut Vec<u8>, v: f64) {
    out.push(0x00);
    out.extend_from_slice(&v.to_be_bytes());
}

fn amf_string(out: &mut Vec<u8>, s: &str) {
    out.push(0x02);
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize) as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&bytes[..len as usize]);
}

fn amf_prop_name(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize) as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&bytes[..len as usize]);
}

fn amf_val(out: &mut Vec<u8>, v: &AmfVal<'_>) {
    match v {
        AmfVal::Str(s) => amf_string(out, s),
        AmfVal::Num(n) => amf_number(out, *n),
        AmfVal::Bool(b) => {
            out.push(0x01);
            out.push(u8::from(*b));
        }
    }
}

fn amf_object(out: &mut Vec<u8>, fields: &[(&str, AmfVal<'_>)]) {
    out.push(0x03);
    for (k, v) in fields {
        amf_prop_name(out, k);
        amf_val(out, v);
    }
    out.extend_from_slice(&[0x00, 0x00, 0x09]);
}

fn amf_ecma_array(out: &mut Vec<u8>, fields: &[(&str, AmfVal<'_>)]) {
    out.push(0x08);
    out.extend_from_slice(&(fields.len() as u32).to_be_bytes());
    for (k, v) in fields {
        amf_prop_name(out, k);
        amf_val(out, v);
    }
    out.extend_from_slice(&[0x00, 0x00, 0x09]);
}

/// Builds an `AVCDecoderConfigurationRecord` (`avcC`) from Annex-B bytes containing SPS + PPS.
pub(crate) fn avcc_record(annex_b: &[u8]) -> Option<Vec<u8>> {
    let mut sps: Option<&[u8]> = None;
    let mut pps: Option<&[u8]> = None;
    for nal in bv_mp4::split_annex_b(annex_b) {
        let Some(&hdr) = nal.first() else {
            continue;
        };
        match hdr & 0x1F {
            7 if sps.is_none() => sps = Some(nal),
            8 if pps.is_none() => pps = Some(nal),
            _ => {}
        }
    }
    let (sps, pps) = (sps?, pps?);
    if sps.len() < 4 {
        return None;
    }
    let mut out = Vec::with_capacity(11 + sps.len() + pps.len());
    out.push(0x01);
    out.push(sps[1]);
    out.push(sps[2]);
    out.push(sps[3]);
    out.push(0xFF);
    out.push(0xE1);
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(0x01);
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);
    Some(out)
}

/// Wraps Annex-B NAL units into an FLV AVC NALU video tag payload.
pub(crate) fn avc_video_payload(annex_b: &[u8], keyframe: bool, cts_ms: i32) -> Vec<u8> {
    let frame_type = if keyframe { 0x10 } else { 0x20 };
    let mut out = Vec::with_capacity(5 + annex_b.len());
    out.push(frame_type | 0x07); // AVC
    out.push(0x01); // AVC NALU
    let cts = cts_ms.to_be_bytes();
    out.extend_from_slice(&cts[1..4]);
    for nal in bv_mp4::split_annex_b(annex_b) {
        if nal.is_empty() {
            continue;
        }
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

fn aac_frame_payload(aac_raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + aac_raw.len());
    out.extend_from_slice(&[0xAF, 0x01]);
    out.extend_from_slice(aac_raw);
    out
}

/// Scales/letterboxes an RGBA8 picture into `w × h` NV12 (BT.709 video range),
/// reusing `out` across frames.
fn rgba_to_nv12_into(pw: u32, ph: u32, rgba: &[u8], w: u32, h: u32, out: &mut Vec<u8>) {
    let (w, h) = (w as usize, h as usize);
    let (pw, ph) = (pw.max(1) as usize, ph.max(1) as usize);
    let total = w * h + w * h / 2;
    if out.len() != total {
        out.resize(total, 0);
    }
    let (luma, chroma) = out.split_at_mut(w * h);

    if pw == w && ph == h && rgba.len() >= w * h * 4 {
        for (y_dst, px) in luma.iter_mut().zip(rgba.chunks_exact(4)) {
            let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
            *y_dst = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
        }
        let stride = w * 4;
        for y in 0..h / 2 {
            let row0 = &rgba[(2 * y) * stride..(2 * y + 1) * stride];
            let row1 = &rgba[(2 * y + 1) * stride..(2 * y + 2) * stride];
            for x in 0..w / 2 {
                let i0 = 8 * x;
                let i1 = i0 + 4;
                let r = (i32::from(row0[i0])
                    + i32::from(row0[i1])
                    + i32::from(row1[i0])
                    + i32::from(row1[i1])
                    + 2)
                    >> 2;
                let g = (i32::from(row0[i0 + 1])
                    + i32::from(row0[i1 + 1])
                    + i32::from(row1[i0 + 1])
                    + i32::from(row1[i1 + 1])
                    + 2)
                    >> 2;
                let b = (i32::from(row0[i0 + 2])
                    + i32::from(row0[i1 + 2])
                    + i32::from(row1[i0 + 2])
                    + i32::from(row1[i1 + 2])
                    + 2)
                    >> 2;
                let cb = (((-26 * r - 87 * g + 113 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                let cr = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                let at = y * w + 2 * x;
                chroma[at] = cb;
                chroma[at + 1] = cr;
            }
        }
        return;
    }

    let (fw, fh) = if pw * h > ph * w {
        (w, (ph * w / pw).max(1))
    } else {
        ((pw * h / ph).max(1), h)
    };
    let (ox, oy) = ((w - fw.min(w)) / 2, (h - fh.min(h)) / 2);
    let downscaling = pw > fw || ph > fh;
    let rgb = |x: usize, y: usize| -> [f32; 3] {
        if x < ox || y < oy || x >= ox + fw || y >= oy + fh {
            return [0.0; 3];
        }
        let (dx, dy) = (x - ox, y - oy);
        if downscaling {
            sample_rgba_area(rgba, (pw, ph), (dx, dy), (fw, fh))
        } else {
            sample_rgba_bilinear(rgba, (pw, ph), (dx, dy), (fw, fh))
        }
    };

    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = rgb(x, y);
            let v = 16.0 + (0.2126 * r + 0.7152 * g + 0.0722 * b) * 219.0 / 255.0;
            luma[y * w + x] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            let mut sum = [0.0f32; 3];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = rgb(2 * x + dx, 2 * y + dy);
                for (acc, &val) in sum.iter_mut().zip(&p) {
                    *acc += val / 4.0;
                }
            }
            let [r, g, b] = sum;
            let cb = 128.0 + (-0.1146 * r - 0.3854 * g + 0.5 * b) * 224.0 / 255.0;
            let cr = 128.0 + (0.5 * r - 0.4542 * g - 0.0458 * b) * 224.0 / 255.0;
            let at = y * w + 2 * x;
            chroma[at] = cb.round().clamp(0.0, 255.0) as u8;
            chroma[at + 1] = cr.round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
fn rgba_to_nv12(pw: u32, ph: u32, rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    rgba_to_nv12_into(pw, ph, rgba, w, h, &mut out);
    out
}

fn sample_rgba_area(rgba: &[u8], src: (usize, usize), xy: (usize, usize), dst: (usize, usize)) -> [f32; 3] {
    let ((pw, ph), (dx, dy), (fw, fh)) = (src, xy, dst);
    let x0 = (dx * pw / fw).min(pw - 1);
    let y0 = (dy * ph / fh).min(ph - 1);
    let x1 = (((dx + 1) * pw).div_ceil(fw)).clamp(x0 + 1, pw);
    let y1 = (((dy + 1) * ph).div_ceil(fh)).clamp(y0 + 1, ph);
    // Cap per-axis samples on extreme downscales so each pixel stays bounded.
    let step_x = ((x1 - x0) / 8).max(1);
    let step_y = ((y1 - y0) / 8).max(1);
    let mut sum = [0.0f32; 3];
    let mut count = 0u32;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let i = (y * pw + x) * 4;
            if i + 2 < rgba.len() {
                sum[0] += f32::from(rgba[i]);
                sum[1] += f32::from(rgba[i + 1]);
                sum[2] += f32::from(rgba[i + 2]);
                count += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    if count == 0 {
        return [0.0; 3];
    }
    let inv = 1.0 / count as f32;
    [sum[0] * inv, sum[1] * inv, sum[2] * inv]
}

fn sample_rgba_bilinear(
    rgba: &[u8],
    src: (usize, usize),
    xy: (usize, usize),
    dst: (usize, usize),
) -> [f32; 3] {
    let ((pw, ph), (dx, dy), (fw, fh)) = (src, xy, dst);
    let fx = (((dx as f32 + 0.5) * pw as f32 / fw as f32) - 0.5).clamp(0.0, (pw - 1) as f32);
    let fy = (((dy as f32 + 0.5) * ph as f32 / fh as f32) - 0.5).clamp(0.0, (ph - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(pw - 1);
    let y1 = (y0 + 1).min(ph - 1);
    let wx = fx - x0 as f32;
    let wy = fy - y0 as f32;
    let w00 = (1.0 - wx) * (1.0 - wy);
    let w10 = wx * (1.0 - wy);
    let w01 = (1.0 - wx) * wy;
    let w11 = wx * wy;
    let px = |x: usize, y: usize| -> [f32; 3] {
        let i = (y * pw + x) * 4;
        if i + 2 >= rgba.len() {
            return [0.0; 3];
        }
        [f32::from(rgba[i]), f32::from(rgba[i + 1]), f32::from(rgba[i + 2])]
    };
    let (p00, p10, p01, p11) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
    [
        p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
        p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
        p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_facebook_tiktok_and_custom_urls() {
        let fb = parse_rtmp_url(
            "rtmps://live-api-s.facebook.com:443/rtmp/",
            "FB-123456-0-AbCd",
        )
        .unwrap();
        assert!(fb.tls);
        assert_eq!(fb.host, "live-api-s.facebook.com");
        assert_eq!(fb.port, 443);
        assert_eq!(fb.app, "rtmp");
        assert_eq!(
            fb.full_url(),
            "rtmps://live-api-s.facebook.com:443/rtmp/FB-123456-0-AbCd"
        );

        let tt = parse_rtmp_url("rtmp://push.tiktokv.com/live/", "stream-xyz").unwrap();
        assert!(!tt.tls);
        assert_eq!(tt.port, 1935);
        assert_eq!(tt.app, "live");

        assert!(parse_rtmp_url("rtmp://live.twitch.tv/app", "   ").is_err());
        assert!(parse_rtmp_url("https://example.com", "key").is_err());
        assert!(parse_rtmp_url("rtmp://live.twitch.tv/app", "bad key").is_err());

        let kick = parse_stream_target(
            StreamPlatform::Kick.default_server_url(),
            "sk_us-west_12345",
        )
        .unwrap();
        assert!(matches!(kick, StreamTarget::Rtmp(ref r) if r.tls));

        let srt = parse_stream_target("srt://ingest.example.com:9000", "my_stream_id").unwrap();
        assert_eq!(
            srt,
            StreamTarget::Srt {
                url: "srt://ingest.example.com:9000?streamid=my_stream_id".into()
            }
        );
        let srt_plain = parse_stream_target("srt://ingest.example.com:9000?mode=caller", "").unwrap();
        assert_eq!(
            srt_plain,
            StreamTarget::Srt {
                url: "srt://ingest.example.com:9000?mode=caller".into()
            }
        );
    }

    #[test]
    fn builds_avcc_and_avc_payload_from_annex_b() {
        let annex = [
            0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, // SPS
            0, 0, 0, 1, 0x68, 0xEE, 0x3C, 0x80, // PPS
            0, 0, 0, 1, 0x65, 0x88, 0x84, // IDR
        ];
        let avcc = avcc_record(&annex).unwrap();
        assert_eq!(&avcc[0..6], &[0x01, 0x64, 0x00, 0x28, 0xFF, 0xE1]);

        let pkt = avc_video_payload(&annex, true, 0);
        assert_eq!(&pkt[0..5], &[0x17, 0x01, 0x00, 0x00, 0x00]);
        assert!(pkt.len() > 15);
    }

    #[test]
    fn builds_flv_tag_with_trailing_size() {
        let tag = build_flv_tag(9, 1000, &[0x17, 0x00]);
        assert_eq!(tag.len(), 11 + 2 + 4);
        assert_eq!(tag[0], 9);
        assert_eq!(&tag[tag.len() - 4..], &13u32.to_be_bytes());
    }

    #[test]
    fn exposes_crisp_presets_and_rate_control_modes() {
        assert_eq!(StreamQuality::Hd1440p30.params(), (2560, 1440, 30, 8000));
        assert_eq!(StreamQuality::Hd1080p60High.params(), (1920, 1080, 60, 8000));
        assert_eq!(StreamQuality::Screen1080p15.params(), (1920, 1080, 15, 3000));

        assert_eq!(StreamRateMode::default(), StreamRateMode::SmartVbr);
        assert_eq!(
            StreamRateMode::SmartVbr.encoder_params(4_000_000),
            (RateControl::Vbr, 6_000_000)
        );
        assert_eq!(
            StreamRateMode::Cbr.encoder_params(4_000_000),
            (RateControl::Cbr, 4_000_000)
        );
    }

    #[test]
    fn downscales_nv12_with_area_averaging() {
        // 4x2 alternating black/white columns downscaled to 2x2 -> uniform mid-gray luma (~126).
        let mut rgba = Vec::with_capacity(4 * 2 * 4);
        for _y in 0..2 {
            rgba.extend_from_slice(&[0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255]);
        }
        let nv12 = rgba_to_nv12(4, 2, &rgba, 2, 2);
        assert_eq!(nv12.len(), 6);
        assert!((120..=132).contains(&nv12[0]), "luma={}", nv12[0]);
        assert!((120..=132).contains(&nv12[1]), "luma={}", nv12[1]);
    }
}
