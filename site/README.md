# ConsLab's website

ConsLab's web app is built with **React + TypeScript + Vite** (`frontend/`) and served by a **Rust** HTTP & JSON API server (`backend/`).

## Structure

- `frontend/` — React + TypeScript + Vite app (`src/App.tsx`, `src/index.css`, `src/data/i18n.ts`, `src/data/fallback.ts`, `public/assets/img/conslab-logo.svg`, and the ConsLab UI screenshots).
- `backend/` — Rust server (`conslab-site-server`) that serves `frontend/dist` and provides `/api/health` and `/api/site`.
- `Dockerfile` — Multi-stage build (Node 22 + Rust) for deploying the full stack.
- `DEPLOY.md` — Deployment instructions for Docker hosts (Render, Railway, Fly.io, VPS) and static hosts.

## Local development

1. Build the frontend:

   ```bash
   cd site/frontend
   npm install
   npm run build
   ```

2. Start the Rust server (serves on http://localhost:8765):

   ```bash
   cd site/backend
   cargo run
   ```

For hot-reload while editing React/TypeScript, run `npm run dev` in `site/frontend` (Vite proxies `/api/*` to `http://127.0.0.1:8765`).

## Customizing links

Update `BRAND` in `frontend/src/App.tsx` and the download/release URLs in `backend/src/data.rs` (and `frontend/src/data/fallback.ts`) to point to your own repository, Discord, Ko-fi, or PIX links.
