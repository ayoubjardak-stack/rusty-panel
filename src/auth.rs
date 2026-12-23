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

/// The signed-in user; a handler that takes it is only reachable when signed in.
pub struct AuthUser(pub User);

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
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let token = token_from(&parts.headers).ok_or_else(AppError::unauthorized)?;
        let uid = state.sessions.user_for(&token).ok_or_else(AppError::unauthorized)?;
        let user = state
            .store
            .read(|d| d.users.iter().find(|u| u.id == uid).cloned())
            .ok_or_else(AppError::unauthorized)?;
        Ok(AuthUser(user))
    }
}

#[derive(Serialize)]
pub struct PublicUser {
    id: String,
    username: String,
    role: Role,
    servers: Vec<String>,
    created: i64,
}

impl From<&User> for PublicUser {
    fn from(u: &User) -> Self {
        PublicUser { id: u.id.clone(), username: u.username.clone(), role: u.role, servers: u.servers.clone(), created: u.created }
    }
}

#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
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
        id: uuid::Uuid::new_v4().to_string(),
        username,
        password_hash: hash,
        role: Role::Admin,
        servers: vec![],
        created: chrono::Utc::now().timestamp(),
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
    let token = st.sessions.create(&user.id);
    Ok(([(SET_COOKIE, session_cookie(&token, SESSION_LIFETIME.as_secs()))], Json(PublicUser::from(&user))))
}

pub async fn login(State(st): State<AppState>, Json(c): Json<Credentials>) -> ApiResult<impl IntoResponse> {
    let user = st.store.read(|d| d.users.iter().find(|u| u.username.eq_ignore_ascii_case(c.username.trim())).cloned());
    let ok = user.as_ref().map(|u| verify_password(&c.password, &u.password_hash)).unwrap_or(false);
    match user {
        Some(u) if ok => {
            let token = st.sessions.create(&u.id);
            Ok(([(SET_COOKIE, session_cookie(&token, SESSION_LIFETIME.as_secs()))], Json(PublicUser::from(&u))))
        }
        _ => {
            tokio::time::sleep(Duration::from_millis(700)).await;
            Err(AppError::new(axum::http::StatusCode::UNAUTHORIZED, "Wrong username or password"))
        }
    }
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

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    new: String,
}

pub async fn change_password(State(st): State<AppState>, user: AuthUser, Json(p): Json<PasswordChange>) -> ApiResult<Json<serde_json::Value>> {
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
}

pub async fn create_user(State(st): State<AppState>, user: AuthUser, Json(n): Json<NewUser>) -> ApiResult<Json<PublicUser>> {
    user.require_admin()?;
    let username = valid_username(&n.username)?;
    valid_password(&n.password)?;
    let new = User {
        id: uuid::Uuid::new_v4().to_string(),
        username: username.clone(),
        password_hash: hash_password(&n.password)?,
        role: n.role,
        servers: n.servers,
        created: chrono::Utc::now().timestamp(),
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
