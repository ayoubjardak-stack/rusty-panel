//! HTTPS for the panel, like Crafty: a self-signed certificate is made on the first start and
//! kept in data/certs. Admins can swap in their own certificate in Panel settings (it is used at
//! once, no restart needed), or point RUSTY_TLS_CERT and RUSTY_TLS_KEY at their own files.
//!
//! The panel port answers both: a browser that opens http:// is sent on to https://.

use crate::store::anyhow_lite::Result;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

static TLS: OnceLock<Arc<Tls>> = OnceLock::new();

pub struct Tls {
    dir: PathBuf,
    config: RwLock<Arc<rustls::ServerConfig>>,
    info: RwLock<Info>,
    from_env: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct Info {
    /// "self-signed" or "yours"
    pub kind: String,
    pub names: Vec<String>,
    pub added: i64,
}

/// HTTPS is on unless RUSTY_HTTPS is set to off, false, no or 0.
pub fn wanted() -> bool {
    !matches!(std::env::var("RUSTY_HTTPS").unwrap_or_default().trim().to_lowercase().as_str(), "off" | "false" | "no" | "0")
}

pub fn get() -> Option<Arc<Tls>> {
    TLS.get().cloned()
}

pub fn enabled() -> bool {
    TLS.get().is_some()
}

#[allow(deprecated)]
fn build(cert_pem: &[u8], key_pem: &[u8]) -> Result<rustls::ServerConfig> {
    let certs: Vec<_> = rustls_pemfile::certs(&mut &cert_pem[..]).collect::<std::result::Result<_, _>>().map_err(|_| "The certificate file isn't a PEM certificate")?;
    if certs.is_empty() {
        return Err("The certificate file has no certificate in it (it should start with -----BEGIN CERTIFICATE-----)".into());
    }
    let key = rustls_pemfile::private_key(&mut &key_pem[..])
        .map_err(|_| "The key file isn't a PEM private key")?
        .ok_or("The key file has no private key in it (it should start with -----BEGIN PRIVATE KEY-----)")?;
    let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("The certificate and key don't work together: {e}"))?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(cfg)
}

/// Names the self-signed certificate is made for: localhost, this computer, and RUSTY_TLS_NAMES.
fn self_signed_names() -> Vec<String> {
    let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string(), "::1".to_string()];
    if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
        let h = h.trim().to_string();
        if !h.is_empty() && !names.contains(&h) {
            names.push(h);
        }
    }
    for n in std::env::var("RUSTY_TLS_NAMES").unwrap_or_default().split(',') {
        let n = n.trim().to_string();
        if !n.is_empty() && !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

fn make_self_signed(dir: &Path) -> Result<Info> {
    let names = self_signed_names();
    let mut params = rcgen::CertificateParams::new(names.clone()).map_err(|e| e.to_string())?;
    params.distinguished_name.push(rcgen::DnType::CommonName, "Rusty Panel");
    params.distinguished_name.push(rcgen::DnType::OrganizationName, "Rusty Panel (self-signed)");
    let now = chrono::Utc::now();
    params.not_before = rcgen::date_time_ymd(now.format("%Y").to_string().parse().unwrap_or(2026), 1, 1);
    params.not_after = rcgen::date_time_ymd(now.format("%Y").to_string().parse::<i32>().unwrap_or(2026) + 10, 1, 1);
    let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir)?;
    write_private(&dir.join("key.pem"), key.serialize_pem().as_bytes())?;
    std::fs::write(dir.join("cert.pem"), cert.pem())?;
    let info = Info { kind: "self-signed".into(), names, added: now.timestamp() };
    std::fs::write(dir.join("info.json"), serde_json::to_vec_pretty(&info)?)?;
    Ok(info)
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::write(path, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Load the certificate (making a self-signed one if there is none) and turn HTTPS on.
pub fn init(data_dir: &Path) -> Result<Arc<Tls>> {
    let dir = data_dir.join("certs");
    let env_cert = std::env::var("RUSTY_TLS_CERT").ok().filter(|v| !v.trim().is_empty());
    let env_key = std::env::var("RUSTY_TLS_KEY").ok().filter(|v| !v.trim().is_empty());
    let (config, info, from_env) = if let (Some(c), Some(k)) = (env_cert, env_key) {
        let cfg = build(&std::fs::read(&c).map_err(|e| format!("couldn't read {c}: {e}"))?, &std::fs::read(&k).map_err(|e| format!("couldn't read {k}: {e}"))?)?;
        (cfg, Info { kind: "yours".into(), names: vec![], added: 0 }, true)
    } else {
        let mut info: Info = std::fs::read(dir.join("info.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let existing = match (std::fs::read(dir.join("cert.pem")), std::fs::read(dir.join("key.pem"))) {
            (Ok(c), Ok(k)) => build(&c, &k).ok(),
            _ => None,
        };
        let cfg = match existing {
            Some(cfg) => {
                if info.kind.is_empty() {
                    info.kind = "yours".into();
                }
                cfg
            }
            None => {
                info = make_self_signed(&dir)?;
                tracing::info!("Made a self-signed HTTPS certificate in {}", dir.display());
                build(&std::fs::read(dir.join("cert.pem"))?, &std::fs::read(dir.join("key.pem"))?)?
            }
        };
        (cfg, info, false)
    };
    let tls = Arc::new(Tls { dir, config: RwLock::new(Arc::new(config)), info: RwLock::new(info), from_env });
    let _ = TLS.set(tls.clone());
    Ok(tls)
}

impl Tls {
    pub fn current(&self) -> Arc<rustls::ServerConfig> {
        self.config.read().unwrap().clone()
    }

    pub fn info(&self) -> serde_json::Value {
        let i = self.info.read().unwrap().clone();
        serde_json::json!({ "kind": i.kind, "names": i.names, "added": i.added, "from_env": self.from_env })
    }

    /// Use the admin's own certificate from now on. It is checked first, and used at once.
    pub fn install(&self, cert_pem: &[u8], key_pem: &[u8]) -> Result<()> {
        if self.from_env {
            return Err("The certificate is set with RUSTY_TLS_CERT and RUSTY_TLS_KEY. Change those files instead.".into());
        }
        let cfg = build(cert_pem, key_pem)?;
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.dir.join("cert.pem"), cert_pem)?;
        write_private(&self.dir.join("key.pem"), key_pem)?;
        let info = Info { kind: "yours".into(), names: vec![], added: chrono::Utc::now().timestamp() };
        std::fs::write(self.dir.join("info.json"), serde_json::to_vec_pretty(&info)?)?;
        *self.config.write().unwrap() = Arc::new(cfg);
        *self.info.write().unwrap() = info;
        Ok(())
    }

    /// Go back to a fresh self-signed certificate.
    pub fn reset(&self) -> Result<()> {
        if self.from_env {
            return Err("The certificate is set with RUSTY_TLS_CERT and RUSTY_TLS_KEY. Remove those to go back to a self-signed one.".into());
        }
        let info = make_self_signed(&self.dir)?;
        let cfg = build(&std::fs::read(self.dir.join("cert.pem"))?, &std::fs::read(self.dir.join("key.pem"))?)?;
        *self.config.write().unwrap() = Arc::new(cfg);
        *self.info.write().unwrap() = info;
        Ok(())
    }
}

/// Serve the panel on one port: TLS connections get the panel, plain HTTP is sent to https://.
pub async fn serve(listener: tokio::net::TcpListener, app: axum::Router, tls: Arc<Tls>, shutdown: impl std::future::Future<Output = ()>) {
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use hyper_util::server::conn::auto::Builder;
    use hyper_util::service::TowerToHyperService;
    tokio::pin!(shutdown);
    loop {
        let (stream, _peer) = tokio::select! {
            _ = &mut shutdown => break,
            r = listener.accept() => match r {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("accept failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        let app = app.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            let _ = stream.set_nodelay(true);
            let mut first = [0u8; 1];
            let peeked = tokio::time::timeout(std::time::Duration::from_secs(15), stream.peek(&mut first)).await;
            if !matches!(peeked, Ok(Ok(1))) {
                tracing::debug!("connection from {_peer} sent nothing: {peeked:?}");
                return;
            }
            tracing::debug!("connection from {_peer}, first byte {:#04x}", first[0]);
            if first[0] == 0x16 {
                // A TLS handshake.
                let acceptor = tokio_rustls::TlsAcceptor::from(tls.current());
                let tls_stream = match tokio::time::timeout(std::time::Duration::from_secs(15), acceptor.accept(stream)).await {
                    Ok(Ok(s)) => s,
                    other => {
                        tracing::debug!("TLS handshake failed: {:?}", other.map(|r| r.err()));
                        return;
                    }
                };
                let svc = TowerToHyperService::new(app);
                let _ = Builder::new(TokioExecutor::new()).serve_connection_with_upgrades(TokioIo::new(tls_stream), svc).await;
            } else {
                // Plain HTTP: send the browser to the same address over HTTPS.
                let svc = hyper::service::service_fn(|req: hyper::Request<hyper::body::Incoming>| async move {
                    let host = req.headers().get(hyper::header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("localhost").to_string();
                    let path = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/").to_string();
                    let safe_host = host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c));
                    let target = format!("https://{}{}", if safe_host { host.as_str() } else { "localhost" }, path);
                    let resp = hyper::Response::builder()
                        .status(308)
                        .header(hyper::header::LOCATION, target)
                        .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
                        .body(http_body_util_full("Rusty Panel uses HTTPS. Open the https:// address instead.\n"))
                        .unwrap();
                    Ok::<_, std::convert::Infallible>(resp)
                });
                if let Err(e) = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await {
                    tracing::debug!("plain http connection ended: {e}");
                }
            }
        });
    }
}

fn http_body_util_full(s: &'static str) -> axum::body::Body {
    axum::body::Body::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_signed_cert_loads() {
        let dir = tempfile::tempdir().unwrap();
        let info = make_self_signed(dir.path()).unwrap();
        assert_eq!(info.kind, "self-signed");
        assert!(info.names.contains(&"localhost".to_string()));
        let c = std::fs::read(dir.path().join("cert.pem")).unwrap();
        let k = std::fs::read(dir.path().join("key.pem")).unwrap();
        assert!(build(&c, &k).is_ok());
        assert!(build(&c, b"nope").is_err());
        assert!(build(b"nope", &k).is_err());
    }
}
