/// <reference types="vite/client" />

const DEFAULT_REMOTE_API = "https://conslab-backend-production.up.railway.app";

function resolveApiBase(): string {
  const configured = (import.meta.env.VITE_API_BASE ?? "").trim();
  if (configured) {
    return configured.replace(/\/+$/, "");
  }
  if (typeof window !== "undefined") {
    const host = window.location.hostname;
    const isLocal = host === "localhost" || host === "127.0.0.1";
    const isRailwaySameOrigin = host.endsWith(".up.railway.app");
    if (!isLocal && !isRailwaySameOrigin) {
      return DEFAULT_REMOTE_API;
    }
  }
  return "";
}

export const API_BASE = resolveApiBase();

export function apiUrl(path: string): string {
  return `${API_BASE}${path}`;
}
