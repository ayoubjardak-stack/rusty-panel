//! Sign-in, sessions and user management.

use crate::error::{ApiResult, AppError};
use crate::store::{Role, User};
use crate::AppState;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::IntoResponse;
use axum::Json;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const COOKIE_NAME: &str = "rp_session";
const SESSION_LIFETIME: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Default)]
pub struct Sessions {
    map: Mutex<HashMap<String, (String, Instant)>>,
}

impl Sessions {
    pub fn create(&self, user_id: &str) -> String {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut map = self.map.lock().unwrap();
        map.retain(|_, (_, exp)| *exp > Instant::now());
        map.insert(token.clone(), (user_id.to_string(), Instant::now() + SESSION_LIFETIME));
        token
    }
    pub fn user_for(&self, token: &str) -> Option<String> {
        let map = self.map.lock().unwrap();
        map.get(token).filter(|(_, exp)| *exp > Instant::now()).map(|(u, _)| u.clone())
    }
    pub fn remove(&self, token: &str) {
        self.map.lock().unwrap().remove(token);
    }
    pub fn remove_user(&self, user_id: &str) {
        self.map.lock().unwrap().retain(|_, (u, _)| u != user_id);
    }
}

pub fn hash_password(pw: &str) -> ApiResult<String> {
    let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
    Ok(Argon2::default().hash_password(pw.as_bytes(), &salt).map_err(|e| e.to_string())?.to_string())
}

pub fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

fn token_from(headers: &HeaderMap) -> Option<String> {
    headers.get_all(COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|c| {
        c.split(';').map(str::trim).find_map(|kv| kv.strip_prefix(&format!("{COOKIE_NAME}=")).map(String::from))
    })
}

/// The name of whoever made this request, if signed in.
pub fn username_for(st: &AppState, headers: &HeaderMap) -> Option<String> {
    if let Some(key) = bearer(headers) {
        let h = sha256_hex(&key);
        return st.store.read(|d| d.users.iter().find(|u| u.api_keys.iter().any(|k| k.hash == h)).map(|u| format!("{} (API key)", u.username)));
    }
    let uid = st.sessions.user_for(&token_from(headers)?)?;
    st.store.read(|d| d.users.iter().find(|u| u.id == uid).map(|u| u.username.clone()))
}

/// The signed-in user; a handler that takes it is only reachable when signed in.
/// The second field is true when the request came with an API key instead of a sign-in.
pub struct AuthUser(pub User, pub bool);

impl AuthUser {
    pub fn is_admin(&self) -> bool {
        self.0.role == Role::Admin
    }
    pub fn require_admin(&self) -> ApiResult<()> {
        if self.is_admin() { Ok(()) } else { Err(AppError::forbidden()) }
    }
    pub fn can_access(&self, server_id: &str) -> bool {
        self.is_admin() || self.0.servers.iter().any(|s| s == server_id)
    }
    pub fn require_server(&self, server_id: &str) -> ApiResult<()> {
        if self.can_access(server_id) { Ok(()) } else { Err(AppError::forbidden()) }
    }
    pub fn has_permission(&self, perm: &str) -> bool {
        self.is_admin() || self.0.permissions.iter().any(|p| p == perm)
    }
    /// Passwords, two-factor and API keys can only be changed from a real sign-in.
    pub fn require_session(&self) -> ApiResult<()> {
        if self.1 { Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "API keys can't change passwords, two-factor sign-in or API keys")) } else { Ok(()) }
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let t = v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer "))?.trim();
    t.starts_with("rp_").then(|| t.to_string())
}

/// Find the user an API key belongs to, and note when it was used.
fn user_for_key(st: &AppState, key: &str) -> Option<User> {
    let h = sha256_hex(key);
    let now = chrono::Utc::now().timestamp();
    st.store
        .write(|d| {
            let u = d.users.iter_mut().find(|u| u.api_keys.iter().any(|k| k.hash == h))?;
            if let Some(k) = u.api_keys.iter_mut().find(|k| k.hash == h) {
                if now - k.last_used > 60 {
                    k.last_used = now;
                }
            }
            Some(u.clone())
        })
        .ok()
        .flatten()
}

/// Which permission a server API call needs, by its path and method.
pub fn permission_for(method: &str, path: &str) -> Option<&'static str> {
    let p = path.trim_start_matches("/api");
    let parts: Vec<&str> = p.trim_start_matches('/').split('/').collect();
    if parts.first() != Some(&"servers") || parts.len() < 2 {
        return None;
    }
    let write = method != "GET";
    Some(match (parts.get(2).copied(), write) {
        (None, true) if method == "PUT" => "config",
        (Some("power"), _) => "power",
        (Some("command"), _) => "commands",
        (Some("files"), _) => "files",
        (Some("backups"), _) => "backups",
        (Some("schedules"), true) => "schedule",
        (Some("properties" | "beta-apis" | "waterdog"), true) => "config",
        (Some("variables"), _) => "config",
        (Some("waterdog"), false) if parts.get(3) == Some(&"config") => "config",
        (Some("players"), true) => "players",
        (Some("addons"), true) => "addons",
        (Some("reinstall" | "install-upload" | "cancel"), _) => "update",
        _ => return None,
    })
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let (user, by_key) = if let Some(key) = bearer(&parts.headers) {
            (user_for_key(state, &key).ok_or_else(|| AppError::new(axum::http::StatusCode::UNAUTHORIZED, "That API key isn't valid"))?, true)
        } else {
            let token = token_from(&parts.headers).ok_or_else(AppError::unauthorized)?;
            let uid = state.sessions.user_for(&token).ok_or_else(AppError::unauthorized)?;
            (state.store.read(|d| d.users.iter().find(|u| u.id == uid).cloned()).ok_or_else(AppError::unauthorized)?, false)
        };
        // Normal users need the right permission for each part of a server.
        if user.role != Role::Admin {
            if let Some(perm) = permission_for(parts.method.as_str(), parts.uri.path()) {
                if !user.permissions.iter().any(|p| p == perm) {
                    let name = crate::store::PERMISSIONS.iter().find(|(k, _)| *k == perm).map(|(_, n)| n.to_lowercase()).unwrap_or_default();
                    return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, format!("You aren't allowed to {name} on this panel. Ask an admin.")));
                }
            }
        }
        Ok(AuthUser(user, by_key))
    }
}

#[derive(Serialize)]
pub struct PublicUser {
    id: String,
    username: String,
    role: Role,
    servers: Vec<String>,
    created: i64,
    permissions: Vec<String>,
    two_factor: bool,
    api_keys: usize,
    /// True when this user still has to read and accept the disclaimer.
    disclaimer_needed: bool,
}

/// Raise this when the disclaimer's text changes, so everyone sees it again.
pub const DISCLAIMER_VERSION: u32 = 1;

impl From<&User> for PublicUser {
    fn from(u: &User) -> Self {
        PublicUser {
            id: u.id.clone(),
            username: u.username.clone(),
            role: u.role,
            servers: u.servers.clone(),
            created: u.created,
            permissions: if u.role == Role::Admin { crate::store::all_permissions() } else { u.permissions.clone() },
            two_factor: u.totp_secret.is_some(),
            api_keys: u.api_keys.len(),
            disclaimer_needed: u.disclaimer < DISCLAIMER_VERSION,
        }
    }
}

#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
    /// The 6-digit code from the authenticator app, or a recovery code.
    #[serde(default)]
    code: Option<String>,
}

/// Failed sign-ins per username, to slow down guessing.
static FAILS: std::sync::LazyLock<Mutex<HashMap<String, Vec<Instant>>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
const MAX_FAILS: usize = 10;
const FAIL_WINDOW: Duration = Duration::from_secs(600);

fn too_many_fails(name: &str) -> bool {
    let mut m = FAILS.lock().unwrap();
    let v = m.entry(name.to_lowercase()).or_default();
    v.retain(|t| t.elapsed() < FAIL_WINDOW);
    v.len() >= MAX_FAILS
}

fn note_fail(name: &str) {
    FAILS.lock().unwrap().entry(name.to_lowercase()).or_default().push(Instant::now());
}

fn clear_fails(name: &str) {
    FAILS.lock().unwrap().remove(&name.to_lowercase());
}

pub fn totp_for(secret: &str, user: &str) -> ApiResult<totp_rs::TOTP> {
    let bytes = totp_rs::Secret::Encoded(secret.to_string()).to_bytes().map_err(|_| AppError::bad("Bad two-factor secret"))?;
    totp_rs::TOTP::new(totp_rs::Algorithm::SHA1, 6, 1, 30, bytes, Some("Rusty Panel".into()), user.to_string()).map_err(|e| AppError::bad(e.to_string()))
}

fn code_ok(secret: &str, user: &str, code: &str) -> bool {
    let code: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    code.len() == 6 && totp_for(secret, user).map(|t| t.check_current(&code).unwrap_or(false)).unwrap_or(false)
}

pub fn sha256_hex(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn valid_username(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 32 || !name.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
        return Err(AppError::bad("Usernames are 1 to 32 letters, numbers, _ - or ."));
    }
    Ok(name.to_string())
}

fn valid_password(pw: &str) -> ApiResult<()> {
    if pw.chars().count() < 8 {
        return Err(AppError::bad("Passwords need at least 8 characters"));
    }
    Ok(())
}

fn session_cookie(token: &str, max_age: u64) -> HeaderValue {
    let secure = if crate::tls::enabled() { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")).unwrap()
}

pub async fn setup_status(State(st): State<AppState>) -> Json<serde_json::Value> {
    let needs = st.store.read(|d| d.users.is_empty());
    Json(serde_json::json!({ "needs_setup": needs }))
}

/// First run only: create the first admin and sign them in.
pub async fn setup(State(st): State<AppState>, Json(c): Json<Credentials>) -> ApiResult<impl IntoResponse> {
    let username = valid_username(&c.username)?;
    valid_password(&c.password)?;
    let hash = hash_password(&c.password)?;
    let user = User {
        disclaimer: 0,
        id: uuid::Uuid::new_v4().to_string(),
        username,
        password_hash: hash,
        role: Role::Admin,
        servers: vec![],
        created: chrono::Utc::now().timestamp(),
        permissions: crate::store::all_permissions(),
        ..Default::default()
    };
    let created = st.store.write(|d| {
        if d.users.is_empty() {
            d.users.push(user.clone());
            true
        } else {
            false
        }
    })?;
    if !created {
        return Err(AppError::conflict("The panel is already set up"));
    }
    crate::events::audit(&st, &user.username, "Set up the panel", "", "");
    let token = st.sessions.create(&user.id);
    Ok(([(SET_COOKIE, session_cookie(&token, SESSION_LIFETIME.as_secs()))], Json(PublicUser::from(&user))))
}

pub async fn login(State(st): State<AppState>, Json(c): Json<Credentials>) -> ApiResult<axum::response::Response> {
    let name = c.username.trim().to_string();
    if too_many_fails(&name) {
        return Err(AppError::new(axum::http::StatusCode::TOO_MANY_REQUESTS, "Too many wrong tries. Wait 10 minutes and try again."));
    }
    let user = st.store.read(|d| d.users.iter().find(|u| u.username.eq_ignore_ascii_case(&name)).cloned());
    let ok = user.as_ref().map(|u| verify_password(&c.password, &u.password_hash)).unwrap_or(false);
    let u = match user {
        Some(u) if ok => u,
        _ => {
            note_fail(&name);
            crate::events::audit(&st, &name, "Failed sign-in", "", "wrong username or password");
            tokio::time::sleep(Duration::from_millis(700)).await;
            return Err(AppError::new(axum::http::StatusCode::UNAUTHORIZED, "Wrong username or password"));
        }
    };
    if let Some(secret) = &u.totp_secret {
        let code = c.code.as_deref().map(str::trim).unwrap_or("");
        if code.is_empty() {
            // Right password: ask for the code from the authenticator app.
            return Ok(Json(serde_json::json!({ "need_code": true })).into_response());
        }
        let by_app = code_ok(secret, &u.username, code);
        let recovery = if by_app { None } else { verify_recovery(&st, &u.id, code) };
        if !by_app && recovery.is_none() {
            note_fail(&name);
            crate::events::audit(&st, &u.username, "Failed sign-in", "", "wrong two-factor code");
            tokio::time::sleep(Duration::from_millis(700)).await;
            return Err(AppError::new(axum::http::StatusCode::UNAUTHORIZED, "That code isn't right. Check the time on your phone, or use a recovery code."));
        }
        if let Some(left) = recovery {
            crate::events::audit(&st, &u.username, "Signed in with a recovery code", "", &format!("{left} recovery codes left"));
        }
    }
    clear_fails(&name);
    crate::events::audit(&st, &u.username, "Signed in", "", "");
    let token = st.sessions.create(&u.id);
    Ok(([(SET_COOKIE, session_cookie(&token, SESSION_LIFETIME.as_secs()))], Json(PublicUser::from(&u))).into_response())
}

/// Use up a recovery code. Returns how many are left, or None if the code isn't one.
fn verify_recovery(st: &AppState, uid: &str, code: &str) -> Option<usize> {
    let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    if code.len() != 10 {
        return None;
    }
    let h = sha256_hex(&code);
    st.store
        .write(|d| {
            let u = d.users.iter_mut().find(|u| u.id == uid)?;
            let i = u.recovery_codes.iter().position(|c| *c == h)?;
            u.recovery_codes.remove(i);
            Some(u.recovery_codes.len())
        })
        .ok()
        .flatten()
}

pub async fn logout(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Some(t) = token_from(&headers) {
        st.sessions.remove(&t);
    }
    ([(SET_COOKIE, session_cookie("", 0))], Json(serde_json::json!({ "ok": true })))
}

pub async fn me(user: AuthUser) -> Json<PublicUser> {
    Json(PublicUser::from(&user.0))
}

/// The user accepted the first-time disclaimer.
pub async fn accept_disclaimer(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<PublicUser>> {
    let id = user.0.id.clone();
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == id) {
            u.disclaimer = DISCLAIMER_VERSION;
        }
    })?;
    crate::events::audit(&st, &user.0.username, "Accepted the disclaimer", "", "");
    let u = st.store.read(|d| d.users.iter().find(|u| u.id == id).cloned()).ok_or_else(AppError::unauthorized)?;
    Ok(Json(PublicUser::from(&u)))
}

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    new: String,
}

pub async fn change_password(State(st): State<AppState>, user: AuthUser, Json(p): Json<PasswordChange>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    if !verify_password(&p.current, &user.0.password_hash) {
        return Err(AppError::bad("Your current password is wrong"));
    }
    valid_password(&p.new)?;
    let hash = hash_password(&p.new)?;
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.password_hash = hash;
        }
    })?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_users(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Vec<PublicUser>>> {
    user.require_admin()?;
    Ok(Json(st.store.read(|d| d.users.iter().map(PublicUser::from).collect())))
}

#[derive(Deserialize)]
pub struct NewUser {
    username: String,
    password: String,
    role: Role,
    #[serde(default)]
    servers: Vec<String>,
    #[serde(default)]
    permissions: Option<Vec<String>>,
}

fn clean_permissions(p: Vec<String>) -> Vec<String> {
    crate::store::PERMISSIONS.iter().map(|(k, _)| k.to_string()).filter(|k| p.contains(k)).collect()
}

pub async fn create_user(State(st): State<AppState>, user: AuthUser, Json(n): Json<NewUser>) -> ApiResult<Json<PublicUser>> {
    user.require_admin()?;
    let username = valid_username(&n.username)?;
    valid_password(&n.password)?;
    let new = User {
        disclaimer: 0,
        id: uuid::Uuid::new_v4().to_string(),
        username: username.clone(),
        password_hash: hash_password(&n.password)?,
        role: n.role,
        servers: n.servers,
        created: chrono::Utc::now().timestamp(),
        permissions: clean_permissions(n.permissions.unwrap_or_else(crate::store::all_permissions)),
        ..Default::default()
    };
    let added = st.store.write(|d| {
        if d.users.iter().any(|u| u.username.eq_ignore_ascii_case(&username)) {
            false
        } else {
            d.users.push(new.clone());
            true
        }
    })?;
    if !added {
        return Err(AppError::conflict("That username is taken"));
    }
    Ok(Json(PublicUser::from(&new)))
}

#[derive(Deserialize)]
pub struct UserUpdate {
    role: Option<Role>,
    servers: Option<Vec<String>>,
    password: Option<String>,
    permissions: Option<Vec<String>>,
    /// Turn off two-factor sign-in for a user who lost their phone.
    #[serde(default)]
    reset_2fa: bool,
}

pub async fn update_user(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(u): Json<UserUpdate>,
) -> ApiResult<Json<PublicUser>> {
    user.require_admin()?;
    let hash = match &u.password {
        Some(p) if !p.is_empty() => {
            valid_password(p)?;
            Some(hash_password(p)?)
        }
        _ => None,
    };
    let result = st.store.write(|d| -> ApiResult<User> {
        let admins = d.users.iter().filter(|x| x.role == Role::Admin).count();
        let target = d.users.iter_mut().find(|x| x.id == id).ok_or_else(|| AppError::not_found("No such user"))?;
        if let Some(r) = u.role {
            if target.role == Role::Admin && r != Role::Admin && admins <= 1 {
                return Err(AppError::bad("The panel needs at least one admin"));
            }
            target.role = r;
        }
        if let Some(s) = u.servers {
            target.servers = s;
        }
        if let Some(h) = hash {
            target.password_hash = h;
        }
        if let Some(p) = u.permissions {
            target.permissions = clean_permissions(p);
        }
        if u.reset_2fa {
            target.totp_secret = None;
            target.totp_pending = None;
            target.recovery_codes.clear();
        }
        Ok(target.clone())
    })??;
    if u.password.as_deref().map(|p| !p.is_empty()).unwrap_or(false) && result.id != user.0.id {
        st.sessions.remove_user(&result.id);
    }
    Ok(Json(PublicUser::from(&result)))
}

pub async fn delete_user(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    user.require_admin()?;
    if id == user.0.id {
        return Err(AppError::bad("You can't delete your own account"));
    }
    st.store.write(|d| d.users.retain(|u| u.id != id))?;
    st.sessions.remove_user(&id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_round_trip() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
    }
    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert(COOKIE, HeaderValue::from_static("a=1; rp_session=abc123; b=2"));
        assert_eq!(token_from(&h).as_deref(), Some("abc123"));
    }
}

// ---- Two-factor sign-in ----

/// Start turning on two-factor sign-in: a new secret, shown as a QR code for the phone.
pub async fn twofa_start(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    if user.0.totp_secret.is_some() {
        return Err(AppError::conflict("Two-factor sign-in is already on"));
    }
    let secret = totp_rs::Secret::generate_secret().to_encoded().to_string();
    let totp = totp_for(&secret, &user.0.username)?;
    let url = totp.get_url();
    let qr = qrcode::QrCode::new(url.as_bytes()).map_err(|e| AppError::bad(e.to_string()))?;
    let svg = qr.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).quiet_zone(true).build();
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.totp_pending = Some(secret.clone());
        }
    })?;
    Ok(Json(serde_json::json!({ "secret": secret, "url": url, "qr": svg })))
}

#[derive(Deserialize)]
pub struct CodeBody {
    code: String,
}

/// Finish turning it on with the first code from the app. Gives back one-time recovery codes.
pub async fn twofa_confirm(State(st): State<AppState>, user: AuthUser, Json(b): Json<CodeBody>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    let pending = st.store.read(|d| d.users.iter().find(|u| u.id == user.0.id).and_then(|u| u.totp_pending.clone())).ok_or_else(|| AppError::bad("Start setting up two-factor sign-in first"))?;
    if !code_ok(&pending, &user.0.username, &b.code) {
        return Err(AppError::bad("That code isn't right. Type the 6 numbers your app shows now."));
    }
    let codes: Vec<String> = (0..8)
        .map(|_| {
            let mut b = [0u8; 5];
            rand::thread_rng().fill_bytes(&mut b);
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        })
        .collect();
    let hashes: Vec<String> = codes.iter().map(|c| sha256_hex(c)).collect();
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.totp_secret = u.totp_pending.take();
            u.recovery_codes = hashes;
        }
    })?;
    let shown: Vec<String> = codes.iter().map(|c| format!("{}-{}", &c[..5], &c[5..])).collect();
    Ok(Json(serde_json::json!({ "ok": true, "recovery_codes": shown })))
}

#[derive(Deserialize)]
pub struct PasswordBody {
    password: String,
}

pub async fn twofa_off(State(st): State<AppState>, user: AuthUser, Json(b): Json<PasswordBody>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    if !verify_password(&b.password, &user.0.password_hash) {
        return Err(AppError::bad("Your password is wrong"));
    }
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.totp_secret = None;
            u.totp_pending = None;
            u.recovery_codes.clear();
        }
    })?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---- API keys ----

pub async fn list_keys(user: AuthUser) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "keys": user.0.api_keys.iter().map(|k| serde_json::json!({ "id": k.id, "name": k.name, "prefix": k.prefix, "created": k.created, "last_used": k.last_used })).collect::<Vec<_>>() }))
}

#[derive(Deserialize)]
pub struct KeyBody {
    name: String,
}

/// Make an API key. The key is shown once; only its hash is kept.
pub async fn create_key(State(st): State<AppState>, user: AuthUser, Json(b): Json<KeyBody>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let key = format!("rp_{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let k = crate::store::ApiKey {
        id: uuid::Uuid::new_v4().to_string(),
        name: if b.name.trim().is_empty() { "API key".into() } else { b.name.trim().chars().take(60).collect() },
        prefix: key[..10].to_string(),
        hash: sha256_hex(&key),
        created: chrono::Utc::now().timestamp(),
        last_used: 0,
    };
    st.store.write(|d| -> ApiResult<()> {
        let u = d.users.iter_mut().find(|u| u.id == user.0.id).ok_or_else(AppError::unauthorized)?;
        if u.api_keys.len() >= 20 {
            return Err(AppError::bad("You have 20 keys already. Delete one first."));
        }
        u.api_keys.push(k.clone());
        Ok(())
    })??;
    Ok(Json(serde_json::json!({ "id": k.id, "name": k.name, "key": key })))
}

pub async fn delete_key(State(st): State<AppState>, user: AuthUser, Path(kid): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    user.require_session()?;
    st.store.write(|d| {
        if let Some(u) = d.users.iter_mut().find(|u| u.id == user.0.id) {
            u.api_keys.retain(|k| k.id != kid);
        }
    })?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// The permissions a user can be given, with names for people.
pub async fn permissions(_user: AuthUser) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "permissions": crate::store::PERMISSIONS.iter().map(|(k, n)| serde_json::json!({ "id": k, "name": n })).collect::<Vec<_>>() }))
}

#[cfg(test)]
mod perm_tests {
    use super::*;

    #[test]
    fn permissions_by_path() {
        assert_eq!(permission_for("POST", "/api/servers/a/power"), Some("power"));
        assert_eq!(permission_for("GET", "/api/servers/a/files"), Some("files"));
        assert_eq!(permission_for("GET", "/api/servers/a/players"), None);
        assert_eq!(permission_for("POST", "/api/servers/a/players/kick"), Some("players"));
        assert_eq!(permission_for("PUT", "/api/servers/a"), Some("config"));
        assert_eq!(permission_for("GET", "/api/servers/a"), None);
        assert_eq!(permission_for("POST", "/api/servers/a/reinstall"), Some("update"));
        assert_eq!(permission_for("GET", "/api/settings"), None);
    }

    #[test]
    fn totp_codes() {
        let secret = totp_rs::Secret::generate_secret().to_encoded().to_string();
        let t = totp_for(&secret, "ayub").unwrap();
        let code = t.generate_current().unwrap();
        assert!(code_ok(&secret, "ayub", &code));
        assert!(!code_ok(&secret, "ayub", "000000") || code == "000000");
    }
}
