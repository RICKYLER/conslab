# Deploying ConsLab

## 1. Update your personal links
Before deploying, update `BRAND` in `site/frontend/src/App.tsx` and the download/release URLs in `site/backend/src/data.rs` (and `site/frontend/src/data/fallback.ts`) to point to your own GitHub repository, Discord, Ko-fi, or PIX links.

## 2. Option A — Deploy Full Stack (React + TypeScript + Rust) with Docker
Works on **Render**, **Railway**, **Fly.io**, or any VPS:

```bash
cd site
docker build -t conslab-site .
docker run -p 8765:8765 -e PORT=8765 conslab-site
```

- On **Render / Railway**: Connect your repo, set **Root Directory** to `site`, and **Runtime** to **Docker**. They automatically inject `PORT`, which `conslab-site-server` reads.
- On **Fly.io**: Run `fly launch` inside `site/` using the included `Dockerfile`.

## 3. Option B — Deploy Frontend Only (Static)
If you only want static hosting (**Vercel**, **Netlify**, **Cloudflare Pages**, or **GitHub Pages**):

```bash
cd site/frontend
npm ci
npm run build
```

Deploy the generated `site/frontend/dist/` folder. The React app automatically falls back to `src/data/fallback.ts` when `/api/site` is not present.
