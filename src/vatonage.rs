//! Vatonage (vatonage.com), a directory of Bedrock add-ons and modpacks.
//!
//! Vatonage has no public API, and its downloads go through an ad link page that supports its
//! creators, and some entries are paid Marketplace packs. So the panel only lists what's there,
//! from the public sitemap that vatonage.com/robots.txt points to, and opens each add-on on
//! Vatonage's own page. The owner downloads it there and puts it on the server with Upload.

use crate::error::{ApiResult, AppError};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const SITE: &str = "https://vatonage.com";
const KEEP: Duration = Duration::from_secs(6 * 3600);

static CACHE: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);

fn site() -> String {
    std::env::var("VATONAGE_URL").unwrap_or_else(|_| SITE.into())
}

/// The add-on slugs in a sitemap, like "backpacks" from https://vatonage.com/mods/backpacks.
pub fn slugs_from_sitemap(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in xml.split("<loc>").skip(1) {
        let loc = part.split("</loc>").next().unwrap_or("").trim();
        if let Some(rest) = loc.split("/mods/").nth(1) {
            let slug = rest.trim_end_matches('/');
            if !slug.is_empty() && slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !out.iter().any(|s| s == slug) {
                out.push(slug.to_string());
            }
        }
    }
    out
}

/// "create-add-on" becomes "Create Add On".
pub fn title_from_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn fetch_slugs(http: &reqwest::Client) -> ApiResult<Vec<String>> {
    let base = site();
    let robots = http.get(format!("{base}/robots.txt")).timeout(Duration::from_secs(20)).send().await.and_then(|r| r.error_for_status()).map_err(crate::error::upstream("Vatonage"))?.text().await.unwrap_or_default();
    let mut maps: Vec<String> = robots.lines().filter_map(|l| l.trim().strip_prefix("Sitemap:").or_else(|| l.trim().strip_prefix("sitemap:")).map(|u| u.trim().to_string())).filter(|u| u.starts_with("https://") || u.starts_with("http://")).collect();
    if maps.is_empty() {
        maps.push(format!("{base}/sitemap.xml"));
    }
    let mut slugs = Vec::new();
    for m in maps.iter().take(5) {
        if let Ok(r) = http.get(m).timeout(Duration::from_secs(20)).send().await {
            if let Ok(text) = r.text().await {
                for s in slugs_from_sitemap(&text) {
                    if !slugs.contains(&s) {
                        slugs.push(s);
                    }
                }
            }
        }
    }
    if slugs.is_empty() {
        return Err(AppError::bad("Couldn't read Vatonage's list of add-ons right now. Try again later, or open vatonage.com yourself."));
    }
    Ok(slugs)
}

pub async fn search(http: &reqwest::Client, q: &str, offset: u32) -> ApiResult<Value> {
    let cached = CACHE.lock().unwrap().as_ref().filter(|(t, _)| t.elapsed() < KEEP).map(|(_, s)| s.clone());
    let slugs = match cached {
        Some(s) => s,
        None => {
            let s = fetch_slugs(http).await?;
            *CACHE.lock().unwrap() = Some((Instant::now(), s.clone()));
            s
        }
    };
    let words: Vec<String> = q.to_lowercase().split_whitespace().map(String::from).collect();
    let base = site();
    let hits: Vec<Value> = slugs
        .iter()
        .filter(|s| words.iter().all(|w| s.to_lowercase().replace('-', " ").contains(w.as_str())))
        .map(|s| json!({ "id": s, "title": title_from_slug(s), "description": "Opens on Vatonage. Download it there, then use Upload in Installed.", "author": "Vatonage", "icon": null, "downloads": 0, "source": "vatonage", "url": format!("{base}/mods/{s}"), "external": true }))
        .collect();
    let total = hits.len();
    let page: Vec<Value> = hits.into_iter().skip(offset as usize).take(30).collect();
    Ok(json!({ "items": page, "total": total }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sitemap() {
        let xml = "<urlset><url><loc>https://vatonage.com/</loc></url><url><loc>https://vatonage.com/mods/create-add-on</loc></url><url><loc>https://vatonage.com/creator/Vatonage</loc></url><url><loc>https://vatonage.com/mods/backpacks/</loc></url><url><loc>https://vatonage.com/mods/bad%20slug</loc></url></urlset>";
        assert_eq!(slugs_from_sitemap(xml), vec!["create-add-on", "backpacks"]);
        assert_eq!(title_from_slug("create-add-on"), "Create Add On");
    }
}
