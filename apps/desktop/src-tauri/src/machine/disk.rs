//! Keeping a sleeping machine's disk: the snapshot it can be restored from, saved once it
//! stopped, and the keep-alive wakes before Boat deletes a stopped disk.

use super::{provision, MachineRuntime, Power};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Boat deletes a stopped sandbox's disk this long after the stop; saving from it then could
/// replace the only good snapshot with nothing.
const DISK_KEPT: chrono::TimeDelta = chrono::TimeDelta::days(14);
/// A stopped machine is woken this long after the stop, before `DISK_KEPT` runs out.
const KEEP_ALIVE_AFTER: chrono::TimeDelta = chrono::TimeDelta::days(12);
const SAVE_RETRY: Duration = Duration::from_secs(10 * 60);
/// The same while the user's Boat plan has no backups: they may move to one that does.
const PLAN_RETRY: Duration = Duration::from_secs(24 * 60 * 60);
/// Saves failing this long since the first: the user is told, and it is tried on.
const SAVE_WARN: Duration = Duration::from_secs(60 * 60);

/// Boat resumes a sandbox only while its disk is this much smaller than the machine's: 76.0 GB
/// of 84.2, by its own refusal. Nothing stops an awake one from growing past that.
const RESUMABLE: f64 = 0.9;

/// A machine's disk as its watchdog sees it, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub struct DiskUse {
    pub used: u64,
    pub total: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskLevel {
    #[default]
    Ok,
    High,
    /// One more build away from never waking again.
    Critical,
}

/// Whole GB, so it changes rarely.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskView {
    pub used_gb: u64,
    /// Past this it can't wake again.
    pub limit_gb: u64,
    pub level: DiskLevel,
}

impl DiskUse {
    fn limit(self) -> f64 {
        self.total as f64 * RESUMABLE
    }

    fn level(self) -> DiskLevel {
        match self.used as f64 / self.limit().max(1.0) {
            s if s >= 0.95 => DiskLevel::Critical,
            s if s >= 0.85 => DiskLevel::High,
            _ => DiskLevel::Ok,
        }
    }

    pub fn view(self) -> DiskView {
        let gb = |bytes: f64| (bytes / 1e9).round() as u64;
        DiskView { used_gb: gb(self.used as f64), limit_gb: gb(self.limit()), level: self.level() }
    }
}

/// Saves failing since `since` with no success between, the last at `last`.
pub(super) struct SaveFailure {
    since: Instant,
    last: Instant,
    /// The next try waits this long after `last`.
    retry: Duration,
    told: bool,
}

impl MachineRuntime {
    /// Stopped since its snapshot was saved, its disk still kept, and no save running or failed
    /// just now: claims the save, returning the sandbox to save from and the stop it saves.
    pub(super) fn begin_save(&self) -> Option<(String, DateTime<Utc>)> {
        if self.save_failure.lock().unwrap().as_ref().is_some_and(|f| f.last.elapsed() < f.retry) {
            return None;
        }
        let stop = (*self.stopped_at.lock().unwrap())?;
        if Utc::now() - stop >= DISK_KEPT || self.record.read().unwrap().saved_stop.is_some_and(|s| s >= stop) {
            return None;
        }
        let sandbox = self.sandbox_id();
        // Power checked under the lock: a delete retires the machine before the reaper reads
        // `saving`, so either this sees it Missing or the reaper sees this save.
        let mut saving = self.shared.saving.lock().unwrap();
        (self.power() == Power::Stopped && saving.insert(sandbox.clone())).then_some((sandbox, stop))
    }

    /// Saves the snapshot from the stopped sandbox claimed by `begin_save`: the watchdog leaves
    /// that to this app, since a save while awake bills for its minutes. A wake meanwhile doesn't
    /// wait for it.
    pub(super) async fn save_snapshot(&self, sandbox: String, stop: DateTime<Utc>) {
        let record = self.record();
        let name = provision::snapshot_name(&record.name, &record.id);
        match self.shared.boat.save_snapshot(&sandbox, &name).await {
            Ok(()) => {
                *self.save_failure.lock().unwrap() = None;
                self.shared.told_no_backups.store(false, Ordering::Relaxed);
                if self.sandbox_id() == sandbox {
                    self.update_record(|m| m.saved_stop = Some(stop));
                }
            }
            Err(e) => {
                tracing::warn!("saving {}'s snapshot: {e:#}", record.id);
                let now = Instant::now();
                let no_backups = crate::boat::not_in_plan(&e);
                let mut failure = self.save_failure.lock().unwrap();
                let f = failure.get_or_insert(SaveFailure { since: now, last: now, retry: SAVE_RETRY, told: false });
                f.last = now;
                f.retry = if no_backups { PLAN_RETRY } else { SAVE_RETRY };
                if no_backups {
                    // True of every machine alike, and for as long as the plan stays: said once.
                    if !self.shared.told_no_backups.swap(true, Ordering::Relaxed) {
                        self.shared.persist();
                        self.shared.notify(
                            "Your Boat plan has no backups",
                            format!(
                                "{} Without backups, a sleeping machine is lost if t3boat stays closed for 14 days.",
                                crate::boat::plain(&e)
                            ),
                        );
                    }
                } else if !f.told && f.since.elapsed() >= SAVE_WARN {
                    f.told = true;
                    self.shared.notify(
                        format!("{}'s backup snapshot isn't saving", record.name),
                        format!(
                            "{}. t3boat keeps trying. If Boat deletes the sleeping machine's disk before a save succeeds, \
                             it is restored from its last saved snapshot, losing later work, or cannot be restored if it never had one.",
                            crate::boat::plain(&e).trim_end_matches('.')
                        ),
                    );
                }
            }
        }
        self.shared.saving.lock().unwrap().remove(&sandbox);
    }

    /// Tells the user once each time the disk gets another level fuller: asleep, it is too late.
    pub(super) fn warn_disk(&self, disk: DiskUse) {
        let DiskView { used_gb, limit_gb, level } = disk.view();
        let told = std::mem::replace(&mut *self.disk_told.lock().unwrap(), level);
        if level <= told {
            return;
        }
        let name = self.record().name;
        let title = match level {
            DiskLevel::Critical => format!("{name} may not wake again: its disk is almost full"),
            _ => format!("{name}'s disk is filling up"),
        };
        self.shared.notify(
            title,
            format!("{used_gb} of {limit_gb} GB. Past that, Boat can't wake it. Free space while it is awake: build folders and caches first."),
        );
    }

    pub(super) fn needs_keep_alive(&self) -> bool {
        self.power() == Power::Stopped
            && self.stopped_at.lock().unwrap().is_some_and(|t| Utc::now() - t > KEEP_ALIVE_AFTER)
    }

    /// Boat deleted the stopped sandbox's disk: a new sandbox takes its place, its disk the
    /// snapshot saved at the last sleep. Its addresses differ; the wake hosts them.
    pub(super) async fn restore(&self) -> Result<()> {
        let record = self.record();
        let boat = &self.shared.boat;
        tracing::info!("restoring {} from its snapshot", record.id);
        let sandbox = boat
            .create(
                &provision::sandbox_name(&record.name),
                &record.size,
                Some(&provision::snapshot_name(&record.name, &record.id)),
            )
            .await
            .context("Boat deleted this machine's disk after 14 days asleep, and restoring its snapshot failed")?;
        // The snapshot can predate the last upgrade and the stored chats: clearing the version
        // makes the wake re-provision and drop them. Its watchdog still names the old sandbox:
        // clearing the revision too makes the run loop's live upgrade retry if the wake's fails.
        self.update_record(|m| {
            m.sandbox_id = sandbox;
            m.t3_version.clear();
            m.provision_revision.clear();
        });
        if let Err(e) = boat.delete(&record.sandbox_id).await {
            tracing::warn!("deleting {}'s expired sandbox {}: {e:#}", record.id, record.sandbox_id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_is_measured_against_what_boat_can_resume() {
        // A default machine's.
        let disk = |used_gb: u64| DiskUse { used: used_gb * 1_000_000_000, total: 84_204_138_496 };
        assert_eq!(disk(27).view(), DiskView { used_gb: 27, limit_gb: 76, level: DiskLevel::Ok });
        assert_eq!(disk(65).level(), DiskLevel::High);
        assert_eq!(disk(73).level(), DiskLevel::Critical);
        assert!(DiskLevel::Critical > DiskLevel::High && DiskLevel::High > DiskLevel::Ok);
        assert_eq!(DiskUse { used: 0, total: 0 }.level(), DiskLevel::Ok);
    }
}
