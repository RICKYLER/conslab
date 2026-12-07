use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct SiteData {
    pub version: String,
    pub stats: Vec<StatItem>,
    pub tour: Vec<TourItem>,
    pub features: Vec<FeatureItem>,
    pub workflow: Vec<WorkflowStage>,
    pub downloads: Vec<OsDownload>,
    pub releases: Vec<ReleasePost>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatItem {
    pub value: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct TourItem {
    pub id: &'static str,
    pub label: &'static str,
    pub image: &'static str,
    pub alt: &'static str,
    pub caption: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeatureItem {
    pub title: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowStage {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub image: &'static str,
    pub alt: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadAction {
    pub label: &'static str,
    pub href: String,
    pub primary: bool,
    pub is_download: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct OsDownload {
    pub id: &'static str,
    pub chip: &'static str,
    pub title: &'static str,
    pub short_desc: &'static str,
    pub description: &'static str,
    pub actions: Vec<DownloadAction>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleasePost {
    pub date: String,
    pub date_label: String,
    pub title: String,
    pub summary: String,
    pub url: String,
}

pub fn site_data() -> SiteData {
    SiteData {
        version: "0.4.2".into(),
        stats: vec![
            StatItem {
                value: "380+",
                label: "built-in effects, transitions and generators",
            },
            StatItem {
                value: "51",
                label: "audio effects, with their panels and presets",
            },
            StatItem {
                value: "OFX + VST",
                label: "plug-in hosts for video and audio, VST 2 and VST 3",
            },
            StatItem {
                value: "ACES 1.3",
                label: "color management, 32-bit float",
            },
        ],
        tour: vec![
            TourItem {
                id: "effects",
                label: "Effects",
                image: "/assets/img/screen-effects.png",
                alt: "An event's effects window with Vignette and Swirl, the swirl's center as a handle on the Video Preview",
                caption: "Chain effects on any event, track or the output, and drag their handles right on the preview.",
            },
            TourItem {
                id: "transitions",
                label: "Transitions",
                image: "/assets/img/screen-transitions.png",
                alt: "The Transitions chooser with GL Transition's presets beside the Video Preview",
                caption: "Wipes, 3D moves, page peels and the GL Transitions collection, or write your own transition in GLSL.",
            },
            TourItem {
                id: "generators",
                label: "Generators",
                image: "/assets/img/screen-generators.png",
                alt: "The Media Generator chooser with Noise Texture's presets beside the Video Preview",
                caption: "Titles, credit rolls, test patterns and textures made right on the timeline.",
            },
            TourItem {
                id: "color",
                label: "Color",
                image: "/assets/img/screen-color.png",
                alt: "The Color Grading panel with its color wheels under the timeline and the Video Preview, beside the Video Scopes",
                caption: "Lift, gamma, gain and offset wheels, curves, HSL and LUTs, with the scopes beside your picture.",
            },
            TourItem {
                id: "audio",
                label: "Audio",
                image: "/assets/img/screen-mixer.png",
                alt: "The Mixing Console with a strip for each track and bus, and the busses' automation envelopes on the timeline",
                caption: "A strip for every track, bus and effects chain, and automation envelopes right on the timeline.",
            },
        ],
        features: vec![
            FeatureItem {
                title: "ConsLab FX: 267 new effects",
                description: "147 video effects — glows, lens flares, color looks, distortions, blurs, stylized looks and time effects —, 38 generators and 82 transitions, with over 700 presets.",
            },
            FeatureItem {
                title: "The preview's speed, as it plays",
                description: "From 0.25x to 4x, changed with K and L without a stop, voices keeping their pitch, and sped-up 4K staying smooth.",
            },
            FeatureItem {
                title: "AI agents and a command line",
                description: "Render and edit projects from scripts, and let AI agents edit through ConsLab's MCP server, every edit an undo step.",
            },
            FeatureItem {
                title: "Works with others",
                description: ".veg projects, OpenTimelineIO, EDL and XML timelines in and out, closed captions and subtitles, and renders to MP4, MOV, ProRes and more.",
            },
        ],
        workflow: vec![
            WorkflowStage {
                id: "timeline",
                title: "Timeline & Cuts",
                description: "Events on video and audio tracks, ripple and slip edits, crossfades by overlapping, takes, multicamera editing and keyframe envelopes.",
                image: "/assets/img/screen-main.png",
                alt: "ConsLab timeline and video preview",
            },
            WorkflowStage {
                id: "effects",
                title: "GPU Effects",
                description: "Chain over 380 built-in effects, transitions and generators on media, events, tracks or the master output, plus OpenFX plug-ins.",
                image: "/assets/img/screen-effects.png",
                alt: "ConsLab effects panel",
            },
            WorkflowStage {
                id: "color",
                title: "Color Grading",
                description: "32-bit floating point compositing, ACES 1.3 color management, lift/gamma/gain wheels, curves, LUTs and live video scopes.",
                image: "/assets/img/screen-color.png",
                alt: "ConsLab color grading panel and scopes",
            },
            WorkflowStage {
                id: "audio",
                title: "Audio & Render",
                description: "51 audio effects, mixing console with busses, VST 2 & VST 3 plug-ins, 5.1 surround panning, loudness meters and hardware-accelerated export.",
                image: "/assets/img/screen-mixer.png",
                alt: "ConsLab audio mixing console",
            },
        ],
        downloads: vec![
            OsDownload {
                id: "windows",
                chip: "Windows",
                title: "Windows 10 & 11",
                short_desc: "Windows 10 and 11 (x64 & ARM64). Installer or portable zip on GitHub.",
                description: "An installer: open it and follow the steps, no administrator password needed. If Windows warns you, choose More info, then Run anyway.",
                actions: vec![
                    DownloadAction {
                        label: "Download the installer",
                        href: "https://github.com/RICKYLER/conslab/releases/download/v0.4.2/ConsLab-0.4.2-windows-x64-setup.exe".into(),
                        primary: true,
                        is_download: true,
                    },
                    DownloadAction {
                        label: "ARM64",
                        href: "https://github.com/RICKYLER/conslab/releases/download/v0.4.2/ConsLab-0.4.2-windows-arm64-setup.exe".into(),
                        primary: false,
                        is_download: true,
                    },
                ],
            },
            OsDownload {
                id: "linux",
                chip: "Linux",
                title: "Linux (x64 & ARM64)",
                short_desc: "An AppImage for any distribution since 2022: make executable and run.",
                description: "An AppImage for any distribution since 2022: make the file executable and run it. No installation needed.",
                actions: vec![
                    DownloadAction {
                        label: "Download x64 AppImage",
                        href: "https://github.com/RICKYLER/conslab/releases/download/v0.4.2/ConsLab-0.4.2-linux-x64.AppImage".into(),
                        primary: true,
                        is_download: true,
                    },
                    DownloadAction {
                        label: "ARM64",
                        href: "https://github.com/RICKYLER/conslab/releases/download/v0.4.2/ConsLab-0.4.2-linux-arm64.AppImage".into(),
                        primary: false,
                        is_download: true,
                    },
                ],
            },
            OsDownload {
                id: "macos",
                chip: "macOS",
                title: "macOS 11+ (Experimental)",
                short_desc: "macOS 11 or later, universal disk image for Apple Silicon and Intel Macs.",
                description: "One app for Apple Silicon and Intel Macs: open the disk image and drag ConsLab into Applications.",
                actions: vec![DownloadAction {
                    label: "Download for Mac",
                    href: "https://github.com/RICKYLER/conslab/releases/download/v0.4.2/ConsLab-0.4.2-macos-universal.dmg".into(),
                    primary: true,
                    is_download: true,
                }],
            },
            OsDownload {
                id: "source",
                chip: "Source",
                title: "Build from source",
                short_desc: "Build it yourself with Rust's cargo: the source code is on GitHub under GPL v3.",
                description: "Build it yourself with Rust's cargo: the source code is on GitHub, under the GNU General Public License v3.",
                actions: vec![DownloadAction {
                    label: "Build from source",
                    href: "https://github.com/RICKYLER/conslab#building-from-source".into(),
                    primary: true,
                    is_download: false,
                }],
            },
        ],
        releases: vec![
            ReleasePost {
                date: "2026-12-07".into(),
                date_label: "December 7, 2026".into(),
                title: "ConsLab 0.4.2".into(),
                summary: "Crisp 1440p/1080p60 Smart VBR Live Studio streaming, full-resolution live preview, swipeable Edit/Live mode switcher, and In-App AI Video Copilot.".into(),
                url: "https://github.com/RICKYLER/conslab/releases/tag/v0.4.2".into(),
            },
            ReleasePost {
                date: "2026-11-26".into(),
                date_label: "November 26, 2026".into(),
                title: "ConsLab 0.4.0, 267 new effects".into(),
                summary: "ConsLab FX brings 267 professional effects, generators and transitions with over 700 presets, variable-speed preview, and MCP server support.".into(),
                url: "https://github.com/RICKYLER/conslab/releases/tag/v0.4.0".into(),
            },
            ReleasePost {
                date: "2026-11-10".into(),
                date_label: "November 10, 2026".into(),
                title: "ConsLab 0.3.0, on the Mac too".into(),
                summary: "Experimental macOS build, smooth 4K playback, VST 2 & 3 plug-ins, Transform mode, and 18 more languages.".into(),
                url: "https://github.com/RICKYLER/conslab/releases/tag/v0.3.0".into(),
            },
        ],
    }
}
