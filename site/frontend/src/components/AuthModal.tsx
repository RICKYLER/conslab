import { FormEvent, useState } from "react";
import { apiUrl } from "../api";
import type { AuthUser, DesktopConnectParams } from "../types";

interface AuthModalProps {
  open: boolean;
  initialMode: "login" | "register";
  user: AuthUser | null;
  desktopConnect: DesktopConnectParams | null;
  onClose: () => void;
  onAuthenticated: (user: AuthUser) => void;
  onLogout: () => Promise<void>;
  onSwitchAccount: () => void;
}

function EyeIcon({ visible }: { visible: boolean }) {
  if (visible) {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M3 3l18 18" />
        <path d="M10.58 10.58a2 2 0 0 0 2.83 2.83" />
        <path d="M9.88 5.09A9.77 9.77 0 0 1 12 4.8c5.05 0 9.27 3.11 10.5 7.2a11.3 11.3 0 0 1-3.16 4.78" />
        <path d="M6.61 6.61A11.27 11.27 0 0 0 1.5 12c1.23 4.09 5.45 7.2 10.5 7.2 1.88 0 3.65-.45 5.18-1.24" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M1.5 12C2.73 7.91 6.95 4.8 12 4.8s9.27 3.11 10.5 7.2c-1.23 4.09-5.45 7.2-10.5 7.2S2.73 16.09 1.5 12Z" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

export default function AuthModal({
  open,
  initialMode,
  user,
  desktopConnect,
  onClose,
  onAuthenticated,
  onLogout,
  onSwitchAccount,
}: AuthModalProps) {
  const [mode, setMode] = useState<"login" | "register">(initialMode);
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [showConfirmPassword, setShowConfirmPassword] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [cancelledMsg, setCancelledMsg] = useState(false);

  if (!open) return null;

  const showConnectConfirm = Boolean(desktopConnect && user && !desktopConnect.switchAccount);

  function switchTab(next: "login" | "register") {
    setMode(next);
    setError(null);
    setConfirmPassword("");
    setShowPassword(false);
    setShowConfirmPassword(false);
  }

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    setError(null);

    if (mode === "register" && password !== confirmPassword) {
      setError("Passwords do not match.");
      return;
    }

    setBusy(true);
    try {
      const endpoint = mode === "register" ? "/api/auth/register" : "/api/auth/login";
      const payload =
        mode === "register"
          ? { name: name.trim(), email: email.trim(), password }
          : { email: email.trim(), password };
      const res = await fetch(apiUrl(endpoint), {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      const data = (await res.json().catch(() => null)) as {
        user?: AuthUser;
        error?: string;
      } | null;
      if (!res.ok || !data?.user) {
        if (data?.error) {
          setError(data.error);
        } else if (res.status === 404 || res.status === 405) {
          setError(
            `Auth endpoint unavailable (HTTP ${res.status}). Make sure the backend is deployed.`
          );
        } else {
          setError(`Authentication failed (HTTP ${res.status}). Please try again.`);
        }
        return;
      }
      setPassword("");
      setConfirmPassword("");
      onAuthenticated(data.user);
      if (!desktopConnect) {
        onClose();
      }
    } catch {
      setError("Could not reach the server. Please check your connection.");
    } finally {
      setBusy(false);
    }
  }

  async function handleAuthorizeDesktop() {
    if (!desktopConnect) return;
    setError(null);
    setBusy(true);
    try {
      const res = await fetch(apiUrl("/api/auth/desktop/authorize"), {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          port: desktopConnect.port,
          state: desktopConnect.state,
        }),
      });
      const data = (await res.json().catch(() => null)) as {
        redirect_url?: string;
        error?: string;
      } | null;
      if (!res.ok || !data?.redirect_url) {
        setError(data?.error || `Could not authorize the desktop app (HTTP ${res.status}).`);
        return;
      }
      window.location.href = data.redirect_url;
    } catch {
      setError("Could not reach the server to authorize the desktop app.");
    } finally {
      setBusy(false);
    }
  }

  async function handleSwitch() {
    setError(null);
    setBusy(true);
    try {
      await onLogout();
      onSwitchAccount();
    } finally {
      setBusy(false);
    }
  }

  function handleCancelConnect() {
    if (desktopConnect) {
      setCancelledMsg(true);
    } else {
      onClose();
    }
  }

  return (
    <div
      className="auth-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="auth-dialog-title"
      onClick={(e) => {
        if (e.target === e.currentTarget && !desktopConnect) {
          onClose();
        }
      }}
    >
      <div className="auth-dialog">
        <div className="auth-head">
          <div>
            <p className="auth-kicker">
              {desktopConnect ? "Desktop app sign-in" : "ConsLab Account"}
            </p>
            <h2 id="auth-dialog-title">
              {cancelledMsg
                ? "Sign-in cancelled"
                : showConnectConfirm
                  ? "Connect to ConsLab?"
                  : mode === "register"
                    ? "Create your account"
                    : "Sign in to your account"}
            </h2>
          </div>
          {!desktopConnect && (
            <button
              type="button"
              className="auth-close icon-btn"
              aria-label="Close"
              onClick={onClose}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M6 6l12 12M18 6L6 18" />
              </svg>
            </button>
          )}
        </div>

        {cancelledMsg ? (
          <div className="auth-connect-box">
            <p className="auth-copy">
              You cancelled connecting your account to the desktop editor. You can close this tab or
              sign in again from the app.
            </p>
            <div className="auth-actions">
              <button type="button" className="btn btn-primary" onClick={onClose}>
                Return to site
              </button>
            </div>
          </div>
        ) : showConnectConfirm && user ? (
          <div className="auth-connect-box">
            <div className="auth-user-card">
              <span className="auth-avatar" aria-hidden="true">
                {user.name.slice(0, 1).toUpperCase()}
              </span>
              <div>
                <strong>{user.name}</strong>
                <span>{user.email}</span>
              </div>
            </div>
            <p className="auth-copy">
              You are already signed in on the website. Continue to log in to the video editor with
              this account, switch to another account, or cancel.
            </p>
            {error && <p className="auth-error">{error}</p>}
            <div className="auth-actions">
              <button
                type="button"
                className="btn btn-primary"
                disabled={busy}
                onClick={handleAuthorizeDesktop}
              >
                {busy ? "Connecting..." : `Log in as ${user.name}`}
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                disabled={busy}
                onClick={handleSwitch}
              >
                Switch account
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                disabled={busy}
                onClick={handleCancelConnect}
              >
                Cancel
              </button>
            </div>
          </div>
        ) : (
          <>
            <div className="auth-tabs" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={mode === "login"}
                className={mode === "login" ? "active" : ""}
                onClick={() => switchTab("login")}
              >
                Sign in
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={mode === "register"}
                className={mode === "register" ? "active" : ""}
                onClick={() => switchTab("register")}
              >
                Register
              </button>
            </div>

            <form className="auth-form" onSubmit={handleSubmit}>
              {mode === "register" && (
                <label className="auth-field">
                  <span>Display name</span>
                  <input
                    type="text"
                    required
                    maxLength={80}
                    autoComplete="name"
                    placeholder="Ricky"
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                  />
                </label>
              )}

              <label className="auth-field">
                <span>Email</span>
                <input
                  type="email"
                  required
                  maxLength={254}
                  autoComplete="email"
                  placeholder="you@example.com"
                  value={email}
                  onChange={(e) => setEmail(e.target.value)}
                />
              </label>

              <label className="auth-field">
                <span>Password</span>
                <div className="auth-input-wrap">
                  <input
                    type={showPassword ? "text" : "password"}
                    required
                    minLength={8}
                    maxLength={128}
                    autoComplete={mode === "register" ? "new-password" : "current-password"}
                    placeholder="At least 8 characters"
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                  />
                  <button
                    type="button"
                    className="auth-eye-btn"
                    aria-label={showPassword ? "Hide password" : "Show password"}
                    onClick={() => setShowPassword((v) => !v)}
                  >
                    <EyeIcon visible={showPassword} />
                  </button>
                </div>
              </label>

              {mode === "register" && (
                <label className="auth-field">
                  <span>Confirm password</span>
                  <div className="auth-input-wrap">
                    <input
                      type={showConfirmPassword ? "text" : "password"}
                      required
                      minLength={8}
                      maxLength={128}
                      autoComplete="new-password"
                      placeholder="Re-enter your password"
                      value={confirmPassword}
                      onChange={(e) => setConfirmPassword(e.target.value)}
                    />
                    <button
                      type="button"
                      className="auth-eye-btn"
                      aria-label={
                        showConfirmPassword ? "Hide confirm password" : "Show confirm password"
                      }
                      onClick={() => setShowConfirmPassword((v) => !v)}
                    >
                      <EyeIcon visible={showConfirmPassword} />
                    </button>
                  </div>
                </label>
              )}

              {error && <p className="auth-error">{error}</p>}

              <div className="auth-actions">
                <button type="submit" className="btn btn-primary" disabled={busy}>
                  {busy
                    ? "Please wait..."
                    : mode === "register"
                      ? "Create account"
                      : "Sign in"}
                </button>
                <button
                  type="button"
                  className="btn btn-ghost"
                  disabled={busy}
                  onClick={handleCancelConnect}
                >
                  Cancel
                </button>
              </div>
            </form>
          </>
        )}
      </div>
    </div>
  );
}
