export type ThemeMode = "light" | "dark";
export type LangCode = "en" | "pt-BR";
export type OsId = "windows" | "linux" | "macos" | "source";

export interface StatItem {
  value: string;
  label: string;
}

export interface TourItem {
  id: string;
  label: string;
  image: string;
  alt: string;
  caption: string;
}

export interface FeatureItem {
  title: string;
  description: string;
}

export interface WorkflowStage {
  id: string;
  title: string;
  description: string;
  image: string;
  alt: string;
}

export interface DownloadAction {
  label: string;
  href: string;
  primary: boolean;
  is_download: boolean;
}

export interface OsDownload {
  id: OsId;
  chip: string;
  title: string;
  short_desc: string;
  description: string;
  actions: DownloadAction[];
}

export interface ReleasePost {
  date: string;
  date_label: string;
  title: string;
  summary: string;
  url: string;
}

export interface SiteData {
  version: string;
  stats: StatItem[];
  tour: TourItem[];
  features: FeatureItem[];
  workflow: WorkflowStage[];
  downloads: OsDownload[];
  releases: ReleasePost[];
}

export interface AuthUser {
  id: string;
  name: string;
  email: string;
}

export interface DesktopConnectParams {
  port: number;
  state: string;
  switchAccount: boolean;
}
