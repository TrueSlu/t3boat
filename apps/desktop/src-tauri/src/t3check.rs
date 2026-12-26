//! Whether this T3 Code version still says what t3boat reads from it. T3 Code updates itself, and
//! a changed answer used to make things quietly disappear here (agents, links) with nothing said.

use crate::t3desktop::Unreadable;
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct T3Check {
    /// The desktop app's version; none until read.
    pub version: Option<String>,
    /// What t3boat can no longer read from it, as the user knows it.
    pub broken: Vec<&'static str>,
}

impl T3Check {
    /// "T3 Code 0.1.18 changed. t3boat can't read: agent access, your projects."
    pub fn text(&self) -> String {
        let version = self.version.as_ref().map(|v| format!(" {v}")).unwrap_or_default();
        format!("T3 Code{version} changed. t3boat can't read: {}.", self.broken.join(", "))
    }
}

/// T3 Code answered, but not in a way t3boat can read. Not running, or refusing, is no change of it.
pub fn unreadable<T>(answer: &anyhow::Result<T>) -> bool {
    answer.as_ref().is_err_and(|e| e.is::<Unreadable>())
}

/// Which of T3 Code's answers t3boat can't read.
pub struct Answers {
    pub version: bool,
    pub links: bool,
    pub projects: bool,
    /// A machine's config came without agents to read in it.
    pub config: bool,
}

pub fn broken(unreadable: &Answers) -> Vec<&'static str> {
    [
        (unreadable.version, "its version"),
        (unreadable.links, "agent access"),
        (unreadable.projects, "your projects"),
        (unreadable.config, "Claude and Codex sign-ins"),
    ]
    .into_iter()
    .filter_map(|(broken, what)| broken.then_some(what))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::link::{pairing_code, ACCESS};
    use crate::proxy::{cache::{request_key, Cache}, upstream};
    use crate::t3desktop::T3Desktop;
    use anyhow::{anyhow, Error};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn only_an_answer_t3boat_cannot_read_counts() {
        assert!(!unreadable(&Ok(())));
        assert!(!unreadable::<()>(&Err(anyhow!("T3 Code is not running"))));
        let changed = Error::from(serde_json::from_str::<u32>("{}").unwrap_err()).context(Unreadable);
        assert!(unreadable::<()>(&Err(changed)));
        let broken = broken(&Answers { version: false, links: true, projects: false, config: true });
        let check = T3Check { version: Some("0.1.18".into()), broken };
        assert_eq!(check.text(), "T3 Code 0.1.18 changed. t3boat can't read: agent access, Claude and Codex sign-ins.");
    }
    /// All t3boat reads from T3 Code, read from a real release. Run by `scripts/check-t3.sh`, which
    /// starts two of its servers: one is this computer's (`T3CODE_HOME`), the other a machine's.
    #[tokio::test]
    #[ignore = "needs two T3 servers: scripts/check-t3.sh"]
    async fn reads_a_real_t3() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is set by scripts/check-t3.sh"));
        let (machine, token) = (var("CHECK_T3_MACHINE"), var("CHECK_T3_TOKEN"));
        let port = url::Url::parse(&machine).unwrap().port().unwrap();
        let t3 = T3Desktop::at(var("CHECK_T3_CLI").into());

        println!("T3 {}", t3.version().await.expect("its version"));
        assert!(t3.projects().await.expect("its projects").is_empty());

        assert!(t3.links().await.expect("its links").is_empty());
        let code = pairing_code(&reqwest::Client::new(), &machine, &token).await.expect("a code to link with");
        t3.link(&machine, &code, ACCESS).await.expect("linking");
        let links = t3.links().await.expect("its links");
        assert!(links.len() == 1 && links[0].through(port) && links[0].access == ACCESS, "{links:?}");
        t3.unlink(&links[0].environment_id).await.expect("unlinking");
        assert!(t3.links().await.expect("its links").is_empty());

        // Whole, and as T3 Code asks for it since 0.1.16.
        for payload in [json!({}), json!({"modelCapabilityProfiles": true, "providerStatusDeltas": true, "providerCatalogsOnDemand": true})] {
            const TAG: &str = "subscribeServerConfig";
            let mut cache = Cache::default();
            let first = |item: &serde_json::Value| Some(item.clone());
            let (event, _) = upstream::subscribe_until(&machine, &token, TAG, payload.clone(), Duration::from_secs(15), first)
                .await
                .expect("a machine's config");
            cache.record_stream_items(TAG, &request_key(TAG, &payload), &[event.unwrap()], true);
            assert!(!cache.config_unreadable(), "{payload}");
            let agents = cache.agents();
            println!("{agents:?}");
            for id in ["claudeAgent", "codex"] {
                assert!(agents.iter().any(|a| a.instance_id == id), "no {id} for {payload}");
            }
        }
    }
}
