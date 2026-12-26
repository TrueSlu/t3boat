//! Keeps the machine linked into the desktop app's own T3 server, so agents on this computer
//! can work on it (`delegate_task`, the thread tools) with nothing to set up. The link goes
//! through the proxy, like T3 Code itself: a linked machine always answers and wakes when used.

use super::{MachineRuntime, Shared};
use crate::t3desktop::Link;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::{Duration, Instant};

/// The ceiling for what agents here may do there. A call is still held to the mode of the
/// thread it comes from, and the machine is there to run agents unattended.
pub(crate) const ACCESS: &str = "full-access";
/// What a pairing code must carry for that access.
const SCOPES: &[&str] = &["orchestration:read", "orchestration:operate", "settings:write", "source-control:write"];
/// T3 links last 30 days and cannot be refreshed: a new one replaces it this long before.
const RENEW_BEFORE: chrono::TimeDelta = chrono::TimeDelta::days(7);
/// Machines coming up together share one listing: T3's CLI takes seconds for it.
const LISTING_FRESH: Duration = Duration::from_secs(30);

/// Whether agents on this computer can work on the machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub on: bool,
    /// It is being linked now.
    pub working: bool,
    /// Why the last try failed, until one succeeds.
    pub error: Option<String>,
}

/// What a machine's link needs.
#[derive(Debug, PartialEq)]
enum Step {
    Keep,
    Make,
    /// It reaches the machine past t3boat. T3 moves no link to another address: it is dropped first.
    Replace,
}

fn step(link: Option<&Link>, port: u16, now: DateTime<Utc>) -> Step {
    match link {
        None => Step::Make,
        Some(l) if !l.through(port) => Step::Replace,
        Some(l) if l.expires_at <= now + RENEW_BEFORE => Step::Make,
        Some(_) => Step::Keep,
    }
}

impl Shared {
    /// This computer's T3 links, listed at most `max_age` ago. One listing at a time.
    pub async fn t3_links(&self, max_age: Duration) -> Result<Vec<Link>> {
        let mut held = self.links.lock().await;
        if let Some((at, links)) = &*held
            && at.elapsed() < max_age
        {
            return Ok(links.clone());
        }
        let links = self.t3.links().await?;
        *held = Some((Instant::now(), links.clone()));
        Ok(links)
    }
}

impl MachineRuntime {
    pub fn link_view(&self) -> LinkView {
        self.link.lock().unwrap().clone()
    }

    fn update_link(&self, f: impl FnOnce(&mut LinkView)) {
        let changed = {
            let mut link = self.link.lock().unwrap();
            let before = link.clone();
            f(&mut link);
            *link != before
        };
        if changed {
            self.shared.changed();
        }
    }

    /// What a listing says of this machine's link, whether or not the machine runs.
    pub fn note_links(&self, links: &[Link]) {
        let record = self.record();
        let on = links
            .iter()
            .any(|l| l.environment_id == record.environment_id && l.through(record.local_port) && l.expires_at > Utc::now());
        self.update_link(|l| {
            l.on = on;
            if on {
                l.error = None;
            }
        });
    }

    /// Links the running machine, unless it is linked for a while yet.
    pub async fn ensure_linked(&self) -> Result<()> {
        let _one = self.linking.lock().await;
        let result = self.link_if_needed().await;
        self.update_link(|l| {
            l.working = false;
            l.error = result.as_ref().err().map(crate::boat::plain);
        });
        result
    }

    /// Links it now because the user asked: wakes it, as only a running machine can be linked.
    pub async fn link(&self) -> Result<()> {
        self.ensure_awake("linking it to T3 Code").await?;
        self.ensure_linked().await
    }

    async fn link_if_needed(&self) -> Result<()> {
        let t3 = &self.shared.t3;
        let record = self.record();
        let links = self.shared.t3_links(LISTING_FRESH).await?;
        self.note_links(&links);
        let link = links.iter().find(|l| l.environment_id == record.environment_id);
        let step = step(link, record.local_port, Utc::now());
        if step == Step::Keep {
            return Ok(());
        }
        self.update_link(|l| l.working = true);
        // Before the old link goes: with no code there would be none at all.
        let code = pairing_code(&self.shared.http, &self.upstream_url(), &self.upstream_token())
            .await
            .context("the machine gave no code to link with")?;
        // Links made from here on are not in the listing.
        *self.shared.links.lock().await = None;
        if step == Step::Replace {
            t3.unlink(&record.environment_id).await?;
        }
        // An access the user lowered in T3 Code stays.
        let access = link.map_or(ACCESS, |l| l.access.as_str());
        t3.link(&format!("http://localhost:{}", record.local_port), &code, access).await?;
        self.update_link(|l| l.on = true);
        tracing::info!("linked {} into T3 Code", self.id());
        Ok(())
    }
}

/// A one-time code from the T3 server at `url` that lets another T3 server link to it.
pub(crate) async fn pairing_code(http: &reqwest::Client, url: &str, token: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Pairing {
        credential: String,
    }
    let pairing: Pairing = http
        .post(format!("{url}/api/auth/pairing-token"))
        .bearer_auth(token)
        .json(&json!({"label": "t3boat link", "scopes": SCOPES}))
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(pairing.credential)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_kept_only_through_the_proxy_and_while_it_lasts() {
        let now = Utc::now();
        let link = |url: &str, days: i64| Link {
            environment_id: "env".into(),
            expires_at: now + chrono::TimeDelta::days(days),
            urls: vec![url.into()],
            access: ACCESS.into(),
        };
        let port = 47733;
        assert_eq!(step(None, port, now), Step::Make);
        assert_eq!(step(Some(&link("http://localhost:47733", 20)), port, now), Step::Keep);
        assert_eq!(step(Some(&link("http://127.0.0.1:47733", 20)), port, now), Step::Keep);
        assert_eq!(step(Some(&link("http://localhost:47733", 6)), port, now), Step::Make, "in its last week");
        assert_eq!(step(Some(&link("https://prod-1a2b.t3coderelay.com", 20)), port, now), Step::Replace);
        assert_eq!(step(Some(&link("http://localhost:47732", 20)), port, now), Step::Replace);
    }
}
