use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::password_hash::rand_core::OsRng as ArgonOsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rand::RngCore;
use serde::{Deserialize, Serialize};

const SESSION_TTL_SECS: u64 = 60 * 60 * 24 * 30; // 30 days
const DESKTOP_CODE_TTL_SECS: u64 = 120; // 2 minutes
const MIN_PASSWORD_LEN: usize = 8;
const MAX_PASSWORD_LEN: usize = 128;
const MAX_NAME_LEN: usize = 80;
const MAX_EMAIL_LEN: usize = 254;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PublicUser {
    pub id: String,
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct UserRecord {
    id: String,
    name: String,
    email: String,
    password_hash: String,
    created_at: u64,
}

impl UserRecord {
    fn to_public(&self) -> PublicUser {
        PublicUser {
            id: self.id.clone(),
            name: self.name.clone(),
            email: self.email.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SessionRecord {
    user_id: String,
    expires_at: u64,
}

#[derive(Clone, Debug)]
struct DesktopCode {
    user_id: String,
    state: String,
    expires_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedState {
    users: Vec<UserRecord>,
    sessions: HashMap<String, SessionRecord>,
}

#[derive(Debug)]
struct InnerState {
    persisted: PersistedState,
    desktop_codes: HashMap<String, DesktopCode>,
}

#[derive(Debug)]
pub enum AuthError {
    BadRequest(&'static str),
    Unauthorized(&'static str),
    Conflict(&'static str),
    Internal(String),
}

impl AuthError {
    pub fn status(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "400 Bad Request",
            Self::Unauthorized(_) => "401 Unauthorized",
            Self::Conflict(_) => "409 Conflict",
            Self::Internal(_) => "500 Internal Server Error",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::BadRequest(m) | Self::Unauthorized(m) | Self::Conflict(m) => m,
            Self::Internal(_) => "Internal server error",
        }
    }
}

#[derive(Debug)]
pub struct AuthStore {
    file_path: PathBuf,
    inner: Mutex<InnerState>,
}

impl AuthStore {
    pub fn load(file_path: PathBuf) -> Result<Self, String> {
        let persisted = if file_path.is_file() {
            let raw = fs::read_to_string(&file_path)
                .map_err(|e| format!("failed to read auth store {}: {e}", file_path.display()))?;
            serde_json::from_str::<PersistedState>(&raw)
                .map_err(|e| format!("failed to parse auth store {}: {e}", file_path.display()))?
        } else {
            PersistedState::default()
        };

        Ok(Self {
            file_path,
            inner: Mutex::new(InnerState {
                persisted,
                desktop_codes: HashMap::new(),
            }),
        })
    }

    pub fn register(
        &self,
        name: &str,
        email: &str,
        password: &str,
    ) -> Result<(PublicUser, String), AuthError> {
        let name = name.trim();
        let email = email.trim().to_ascii_lowercase();
        validate_name(name)?;
        validate_email(&email)?;
        validate_password(password)?;

        let password_hash = hash_password(password)?;
        let now = now_secs();
        let user_id = random_hex(12);
        let session_token = random_hex(32);

        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AuthError::Internal("auth mutex poisoned".into()))?;
        prune_expired(&mut guard, now);

        if guard
            .persisted
            .users
            .iter()
            .any(|u| u.email.eq_ignore_ascii_case(&email))
        {
            return Err(AuthError::Conflict("An account with this email already exists."));
        }

        let record = UserRecord {
            id: user_id.clone(),
            name: name.to_string(),
            email,
            password_hash,
            created_at: now,
        };
        let public = record.to_public();
        guard.persisted.users.push(record);
        guard.persisted.sessions.insert(
            session_token.clone(),
            SessionRecord {
                user_id,
                expires_at: now.saturating_add(SESSION_TTL_SECS),
            },
        );
        save_persisted(&self.file_path, &guard.persisted)?;
        Ok((public, session_token))
    }

    pub fn login(&self, email: &str, password: &str) -> Result<(PublicUser, String), AuthError> {
        let email = email.trim().to_ascii_lowercase();
        if email.is_empty() || password.is_empty() {
            return Err(AuthError::BadRequest("Email and password are required."));
        }

        let now = now_secs();
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AuthError::Internal("auth mutex poisoned".into()))?;
        prune_expired(&mut guard, now);

        let user = guard
            .persisted
            .users
            .iter()
            .find(|u| u.email.eq_ignore_ascii_case(&email))
            .cloned()
            .ok_or(AuthError::Unauthorized("Invalid email or password."))?;

        verify_password(password, &user.password_hash)?;

        let session_token = random_hex(32);
        guard.persisted.sessions.insert(
            session_token.clone(),
            SessionRecord {
                user_id: user.id.clone(),
                expires_at: now.saturating_add(SESSION_TTL_SECS),
            },
        );
        save_persisted(&self.file_path, &guard.persisted)?;
        Ok((user.to_public(), session_token))
    }

    pub fn logout(&self, token: &str) -> Result<(), AuthError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AuthError::Internal("auth mutex poisoned".into()))?;
        if guard.persisted.sessions.remove(token).is_some() {
            save_persisted(&self.file_path, &guard.persisted)?;
        }
        Ok(())
    }

    pub fn user_for_token(&self, token: &str) -> Result<PublicUser, AuthError> {
        if token.is_empty() {
            return Err(AuthError::Unauthorized("Not signed in."));
        }
        let now = now_secs();
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AuthError::Internal("auth mutex poisoned".into()))?;
        prune_expired(&mut guard, now);

        let session = guard
            .persisted
            .sessions
            .get(token)
            .ok_or(AuthError::Unauthorized("Session expired or invalid."))?;

        guard
            .persisted
            .users
            .iter()
            .find(|u| u.id == session.user_id)
            .map(UserRecord::to_public)
            .ok_or(AuthError::Unauthorized("User not found."))
    }

    pub fn create_desktop_code(
        &self,
        session_token: &str,
        port: u16,
        state: &str,
    ) -> Result<String, AuthError> {
        if port < 1024 {
            return Err(AuthError::BadRequest("Invalid loopback port."));
        }
        let state = state.trim();
        if state.len() < 8 || state.len() > 128 || !state.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(AuthError::BadRequest("Invalid state parameter."));
        }

        let now = now_secs();
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AuthError::Internal("auth mutex poisoned".into()))?;
        prune_expired(&mut guard, now);

        let session = guard
            .persisted
            .sessions
            .get(session_token)
            .ok_or(AuthError::Unauthorized("Please sign in first."))?
            .clone();

        let code = random_hex(24);
        guard.desktop_codes.insert(
            code.clone(),
            DesktopCode {
                user_id: session.user_id,
                state: state.to_string(),
                expires_at: now.saturating_add(DESKTOP_CODE_TTL_SECS),
            },
        );
        Ok(code)
    }

    pub fn exchange_desktop_code(
        &self,
        code: &str,
        state: &str,
    ) -> Result<(PublicUser, String), AuthError> {
        let now = now_secs();
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AuthError::Internal("auth mutex poisoned".into()))?;
        prune_expired(&mut guard, now);

        let entry = guard
            .desktop_codes
            .remove(code.trim())
            .ok_or(AuthError::Unauthorized("Authorization code is invalid or expired."))?;

        if entry.state != state.trim() || entry.expires_at < now {
            return Err(AuthError::Unauthorized("Authorization state mismatch or expired."));
        }

        let user = guard
            .persisted
            .users
            .iter()
            .find(|u| u.id == entry.user_id)
            .map(UserRecord::to_public)
            .ok_or(AuthError::Unauthorized("User no longer exists."))?;

        let token = random_hex(32);
        guard.persisted.sessions.insert(
            token.clone(),
            SessionRecord {
                user_id: user.id.clone(),
                expires_at: now.saturating_add(SESSION_TTL_SECS),
            },
        );
        save_persisted(&self.file_path, &guard.persisted)?;
        Ok((user, token))
    }
}

fn validate_name(name: &str) -> Result<(), AuthError> {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return Err(AuthError::BadRequest("Name must be between 1 and 80 characters."));
    }
    Ok(())
}

fn validate_email(email: &str) -> Result<(), AuthError> {
    if email.len() > MAX_EMAIL_LEN {
        return Err(AuthError::BadRequest("Email address is too long."));
    }
    let Some((local, domain)) = email.split_once('@') else {
        return Err(AuthError::BadRequest("Please enter a valid email address."));
    };
    if local.is_empty() || domain.is_empty() || !domain.contains('.') || email.contains(char::is_whitespace) {
        return Err(AuthError::BadRequest("Please enter a valid email address."));
    }
    Ok(())
}

fn validate_password(password: &str) -> Result<(), AuthError> {
    if password.len() < MIN_PASSWORD_LEN {
        return Err(AuthError::BadRequest("Password must be at least 8 characters."));
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(AuthError::BadRequest("Password is too long."));
    }
    Ok(())
}

fn hash_password(password: &str) -> Result<String, AuthError> {
    let salt = SaltString::generate(&mut ArgonOsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AuthError::Internal(format!("password hash error: {e}")))
}

fn verify_password(password: &str, hash: &str) -> Result<(), AuthError> {
    let parsed = PasswordHash::new(hash)
        .map_err(|e| AuthError::Internal(format!("stored password hash invalid: {e}")))?;
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .map_err(|_| AuthError::Unauthorized("Invalid email or password."))
}

fn prune_expired(state: &mut InnerState, now: u64) {
    state.persisted.sessions.retain(|_, s| s.expires_at >= now);
    state.desktop_codes.retain(|_, c| c.expires_at >= now);
}

fn save_persisted(path: &PathBuf, persisted: &PersistedState) -> Result<(), AuthError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AuthError::Internal(format!("create auth dir failed: {e}")))?;
    }
    let json = serde_json::to_vec_pretty(persisted)
        .map_err(|e| AuthError::Internal(format!("serialize auth store failed: {e}")))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)
        .map_err(|e| AuthError::Internal(format!("write temp auth store failed: {e}")))?;
    fs::rename(&tmp, path)
        .map_err(|e| AuthError::Internal(format!("rename auth store failed: {e}")))?;
    Ok(())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    let mut out = String::with_capacity(num_bytes * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> AuthStore {
        let dir = std::env::temp_dir().join(format!("conslab-auth-test-{name}-{}", random_hex(4)));
        AuthStore::load(dir.join("auth.json")).expect("load store")
    }

    #[test]
    fn register_login_and_logout_flow() {
        let store = temp_store("basic");
        let (user, token) = store
            .register("Ricky", "ricky@example.com", "password123")
            .expect("register");
        assert_eq!(user.name, "Ricky");
        assert_eq!(user.email, "ricky@example.com");

        let me = store.user_for_token(&token).expect("me");
        assert_eq!(me.id, user.id);

        assert!(matches!(
            store.register("Other", "RICKY@example.com", "password123"),
            Err(AuthError::Conflict(_))
        ));

        let (logged_in, token2) = store
            .login("ricky@example.com", "password123")
            .expect("login");
        assert_eq!(logged_in.id, user.id);

        assert!(matches!(
            store.login("ricky@example.com", "wrongpass"),
            Err(AuthError::Unauthorized(_))
        ));

        store.logout(&token2).expect("logout");
        assert!(matches!(
            store.user_for_token(&token2),
            Err(AuthError::Unauthorized(_))
        ));
    }

    #[test]
    fn desktop_code_authorize_and_one_time_exchange() {
        let store = temp_store("desktop");
        let (user, web_token) = store
            .register("Editor", "editor@example.com", "supersecret1")
            .expect("register");

        let code = store
            .create_desktop_code(&web_token, 43210, "state_12345678")
            .expect("create code");

        // Wrong state fails and consumes the one-time code.
        assert!(matches!(
            store.exchange_desktop_code(&code, "wrong_state"),
            Err(AuthError::Unauthorized(_))
        ));

        let code2 = store
            .create_desktop_code(&web_token, 43210, "state_abcdefgh")
            .expect("create code 2");
        let (exchanged_user, app_token) = store
            .exchange_desktop_code(&code2, "state_abcdefgh")
            .expect("exchange");
        assert_eq!(exchanged_user.id, user.id);
        assert_eq!(store.user_for_token(&app_token).expect("app me").id, user.id);

        // Reusing code fails.
        assert!(matches!(
            store.exchange_desktop_code(&code2, "state_abcdefgh"),
            Err(AuthError::Unauthorized(_))
        ));
    }
}
