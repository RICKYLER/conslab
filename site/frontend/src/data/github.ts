import type { OsDownload, ReleasePost, SiteData } from "../types";

const RELEASES_API = "https://api.github.com/repos/RICKYLER/conslab/releases?per_page=8";
const LATEST_RELEASE_API = "https://api.github.com/repos/RICKYLER/conslab/releases/latest";
const CACHE_KEY = "conslab-gh-release-v1";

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

interface CachedReleaseData {
  version: string;
  downloads: OsDownload[];
  releases: ReleasePost[];
}

export function compareSemver(a: string, b: string): number {
  const parse = (v: string) =>
    v
      .trim()
      .replace(/^v/i, "")
      .split("-")[0]
      .split(".")
      .slice(0, 3)
      .map((n) => Number.parseInt(n, 10) || 0);
  const pa = parse(a);
  const pb = parse(b);
  for (let i = 0; i < 3; i += 1) {
    const da = pa[i] ?? 0;
    const db = pb[i] ?? 0;
    if (da > db) return 1;
    if (da < db) return -1;
  }
  return 0;
}

function loadCachedRelease(): CachedReleaseData | null {
  try {
    const raw = localStorage.getItem(CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<CachedReleaseData>;
    if (!parsed.version || !Array.isArray(parsed.downloads) || !Array.isArray(parsed.releases)) {
      return null;
    }
    return parsed as CachedReleaseData;
  } catch {
    return null;
  }
}

function saveCachedRelease(data: CachedReleaseData): void {
  try {
    localStorage.setItem(CACHE_KEY, JSON.stringify(data));
  } catch {
    // ignore storage errors
  }
}

export function mergeNewerSiteData(base: SiteData, candidate: SiteData): SiteData {
  return compareSemver(candidate.version, base.version) >= 0 ? candidate : base;
}

export function getInitialSiteData(fallback: SiteData): SiteData {
  const cached = loadCachedRelease();
  if (!cached) return fallback;
  if (compareSemver(cached.version, fallback.version) >= 0) {
    return {
      ...fallback,
      version: cached.version,
      downloads: cached.downloads,
      releases: cached.releases.length > 0 ? cached.releases : fallback.releases,
    };
  }
  return fallback;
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

function applyReleaseList(base: SiteData, raw: GitHubRelease[]): SiteData | null {
  const published = raw
    .filter((r) => !r.draft && !r.prerelease)
    .sort((a, b) => compareSemver(b.tag_name, a.tag_name));
  if (published.length === 0) return null;

  const latest = published[0];
  const latestVersion = latest.tag_name.replace(/^v/i, "").trim();
  if (!latestVersion) return null;
  if (compareSemver(latestVersion, base.version) < 0) {
    return base;
  }

  const assets = latest.assets ?? [];
  const winX64 = findAssetUrl(assets, "-windows-x64-setup.exe");
  const winArm = findAssetUrl(assets, "-windows-arm64-setup.exe");
  const linX64 = findAssetUrl(assets, "-linux-x64.AppImage");
  const linArm = findAssetUrl(assets, "-linux-arm64.AppImage");
  const macDmg = findAssetUrl(assets, "-macos-universal.dmg");

  const downloads = base.downloads.map((os) => ({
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

  const releases: ReleasePost[] = published.slice(0, 3).map((r, i) => {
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

  saveCachedRelease({ version: latestVersion, downloads, releases });
  return {
    ...base,
    version: latestVersion,
    downloads,
    releases,
  };
}

export async function applyLiveGitHubReleases(base: SiteData): Promise<SiteData> {
  const cachedBase = getInitialSiteData(base);
  try {
    const relRes = await fetch(RELEASES_API, {
      headers: { Accept: "application/vnd.github+json" },
    });
    if (relRes.ok) {
      const raw = (await relRes.json()) as GitHubRelease[];
      const applied = applyReleaseList(cachedBase, raw);
      if (applied) return applied;
    }
  } catch {
    // Fall through to /releases/latest fallback
  }

  try {
    const latestRes = await fetch(LATEST_RELEASE_API, {
      headers: { Accept: "application/vnd.github+json" },
    });
    if (latestRes.ok) {
      const single = (await latestRes.json()) as GitHubRelease;
      const applied = applyReleaseList(cachedBase, [single]);
      if (applied) return applied;
    }
  } catch {
    // Keep cached / base data when offline or rate-limited
  }

  return cachedBase;
}
