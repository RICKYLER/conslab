import type { OsDownload, ReleasePost, SiteData } from "../types";

const RELEASES_API = "https://api.github.com/repos/RICKYLER/conslab/releases?per_page=4";
const ACTIONS_API =
  "https://api.github.com/repos/RICKYLER/conslab/actions/runs?branch=feat/site-redesign&status=success&per_page=1";

interface GitHubAsset {
  name: string;
  browser_download_url: string;
  updated_at?: string;
}

interface GitHubRelease {
  tag_name: string;
  name?: string;
  body?: string;
  draft?: boolean;
  prerelease?: boolean;
  published_at?: string;
  html_url: string;
  assets?: GitHubAsset[];
}

interface GitHubRun {
  run_number: number;
  html_url: string;
  head_sha?: string;
  conclusion?: string | null;
}

function findAssetUrl(assets: GitHubAsset[], suffix: string): string | null {
  const match = assets.find((a) => a.name.endsWith(suffix));
  return match?.browser_download_url ?? null;
}

function formatDateLabel(iso?: string): { date: string; date_label: string } {
  if (!iso) return { date: "", date_label: "Latest" };
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return { date: iso.slice(0, 10), date_label: iso.slice(0, 10) };
  return {
    date: iso.slice(0, 10),
    date_label: d.toLocaleDateString("en-US", {
      month: "long",
      day: "numeric",
      year: "numeric",
    }),
  };
}

function summarizeBody(body?: string, fallback?: string): string {
  if (!body) return fallback ?? "Built openly from source with verified installers.";
  const cleaned = body
    .split(/\r?\n/)
    .map((line) => line.replace(/^#+\s*/, "").replace(/^[-*]\s*/, "").trim())
    .filter((line) => line.length > 0 && !line.startsWith("```") && !line.startsWith("SHA256"))
    .slice(0, 2)
    .join(" ");
  if (!cleaned) return fallback ?? "Built openly from source with verified installers.";
  return cleaned.length > 180 ? `${cleaned.slice(0, 177)}…` : cleaned;
}

export async function applyLiveGitHubReleases(base: SiteData): Promise<SiteData> {
  const [relRes, runRes] = await Promise.allSettled([
    fetch(RELEASES_API, { headers: { Accept: "application/vnd.github+json" } }),
    fetch(ACTIONS_API, { headers: { Accept: "application/vnd.github+json" } }),
  ]);

  let version = base.version;
  let downloads: OsDownload[] = base.downloads;
  let releases: ReleasePost[] = base.releases;

  if (relRes.status === "fulfilled" && relRes.value.ok) {
    const raw = (await relRes.value.json()) as GitHubRelease[];
    const published = raw.filter((r) => !r.draft && !r.prerelease);
    if (published.length > 0) {
      const latest = published[0];
      const assets = latest.assets ?? [];
      version = latest.tag_name.replace(/^v/i, "") || base.version;

      const winX64 = findAssetUrl(assets, "-windows-x64-setup.exe");
      const winArm = findAssetUrl(assets, "-windows-arm64-setup.exe");
      const linX64 = findAssetUrl(assets, "-linux-x64.AppImage");
      const linArm = findAssetUrl(assets, "-linux-arm64.AppImage");
      const macDmg = findAssetUrl(assets, "-macos-universal.dmg");

      downloads = downloads.map((os) => ({
        ...os,
        actions: os.actions.map((act) => {
          if (os.id === "windows" && act.primary && winX64) return { ...act, href: winX64 };
          if (os.id === "windows" && !act.primary && act.label === "ARM64" && winArm) {
            return { ...act, href: winArm };
          }
          if (os.id === "linux" && act.primary && linX64) return { ...act, href: linX64 };
          if (os.id === "linux" && !act.primary && act.label === "ARM64" && linArm) {
            return { ...act, href: linArm };
          }
          if (os.id === "macos" && act.primary && macDmg) return { ...act, href: macDmg };
          return act;
        }),
      }));

      releases = published.slice(0, 3).map((r, i) => {
        const { date, date_label } = formatDateLabel(r.published_at);
        const existing = base.releases[i];
        return {
          date: date || existing?.date || "",
          date_label: date_label || existing?.date_label || "",
          title: r.name?.trim() || `ConsLab ${r.tag_name.replace(/^v/i, "")}`,
          summary:
            r.body && r.body.trim().length > 0
              ? summarizeBody(r.body, existing?.summary)
              : existing?.summary || "Official release installers for Windows, macOS, and Linux.",
          url: r.html_url,
        };
      });
    }
  }

  if (runRes.status === "fulfilled" && runRes.value.ok) {
    const payload = (await runRes.value.json()) as { workflow_runs?: GitHubRun[] };
    const latestRun = payload.workflow_runs?.find((r) => r.conclusion === "success");
    if (latestRun?.html_url) {
      const ciUrl = `${latestRun.html_url}#artifacts`;
      const shortSha = latestRun.head_sha ? latestRun.head_sha.slice(0, 7) : `#${latestRun.run_number}`;
      downloads = downloads.map((os) => {
        if (os.id === "source") return os;
        const withoutOld = os.actions.filter((a) => !a.label.startsWith("Latest CI"));
        return {
          ...os,
          actions: [
            ...withoutOld,
            {
              label: `Latest CI (${shortSha})`,
              href: ciUrl,
              primary: false,
              is_download: false,
            },
          ],
        };
      });
    }
  }

  return {
    ...base,
    version,
    downloads,
    releases,
  };
}
