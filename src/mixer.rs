use crate::audio::{self, AppPrefs, Decision, Device, Process};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const FIRST_RETRY: Duration = Duration::from_millis(650);
const MAX_RETRY: Duration = Duration::from_secs(10);

#[derive(PartialEq)]
struct Target {
    device: u32,
    uid: String,
    rate: f64,
    processes: Vec<u32>,
    outputs: Vec<u32>,
    source_channels_generation: u32,
    prefs: AppPrefs,
}

#[derive(Clone, Copy)]
struct Failure {
    code: i32,
    delay: Duration,
    retry_at: Instant,
}

struct Attempt {
    target: Target,
    failure: Option<Failure>,
}

#[derive(Default)]
pub struct Mixer {
    attempts: BTreeMap<String, Attempt>,
}

impl Mixer {
    pub fn retain(&mut self, rows: &[Process]) {
        self.attempts
            .retain(|key, _| rows.iter().any(|r| r.key == *key));
    }

    pub fn has_errors(&self) -> bool {
        self.attempts
            .values()
            .any(|attempt| attempt.failure.is_some())
    }

    pub fn error(&self, key: &str) -> Option<i32> {
        self.attempts.get(key)?.failure.map(|failure| failure.code)
    }

    pub fn update(
        &mut self,
        row: &Process,
        prefs: &AppPrefs,
        devices: &[Device],
        system: u32,
        generation: u32,
        force: bool,
    ) {
        let destination = match prefs.decision(row, devices, system) {
            Decision::Apply(id) | Decision::Fallback(id) => id,
            _ => {
                if self.attempts.remove(&row.key).is_some() {
                    audio::reset(&row.key);
                }
                return;
            }
        };
        if !row.playing && row.outputs.is_empty() {
            return;
        }
        let device = devices.iter().find(|d| d.id == destination);
        let target = Target {
            device: destination,
            uid: device.map_or_else(String::new, |d| d.uid.clone()),
            rate: device.map_or(48_000., |d| d.rate),
            processes: row.ids.clone(),
            outputs: row.outputs.clone(),
            source_channels_generation: generation,
            prefs: prefs.clone(),
        };
        self.apply(&row.key, target, Instant::now(), force, |target| {
            audio::apply(&row.key, target.device, &target.prefs)
        });
    }

    fn apply(
        &mut self,
        key: &str,
        target: Target,
        now: Instant,
        force: bool,
        apply: impl FnOnce(&Target) -> i32,
    ) {
        let previous = self
            .attempts
            .get(key)
            .filter(|attempt| attempt.target == target);
        if !force
            && previous
                .is_some_and(|attempt| attempt.failure.is_none_or(|failure| now < failure.retry_at))
        {
            return;
        }
        let code = apply(&target);
        let failure = (code != 0).then(|| {
            let delay = previous
                .and_then(|attempt| attempt.failure)
                .map_or(FIRST_RETRY, |failure| (failure.delay * 2).min(MAX_RETRY));
            Failure {
                code,
                delay,
                retry_at: now + delay,
            }
        });
        self.attempts
            .insert(key.to_owned(), Attempt { target, failure });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            device: 1,
            uid: "speaker".into(),
            rate: 48_000.,
            processes: vec![7],
            outputs: vec![1],
            source_channels_generation: 0,
            prefs: AppPrefs::default(),
        }
    }

    #[test]
    fn mixer_retries_transient_failures_and_reuses_the_successful_stream() {
        let mut mixer = Mixer::default();
        let now = Instant::now();
        mixer.apply("player", target(), now, false, |_| -50);
        assert_eq!(mixer.error("player"), Some(-50));
        mixer.apply("player", target(), now, false, |_| {
            panic!("retried too soon")
        });
        mixer.apply("player", target(), now + FIRST_RETRY, false, |_| 0);
        assert!(!mixer.has_errors());
        mixer.apply("player", target(), now + MAX_RETRY, false, |_| {
            panic!("applied twice")
        });
    }

    #[test]
    fn a_changed_target_or_explicit_refresh_bypasses_the_delay() {
        let mut mixer = Mixer::default();
        let now = Instant::now();
        mixer.apply("player", target(), now, false, |_| -50);
        let mut changed = target();
        changed.rate = 44_100.;
        mixer.apply("player", changed, now, false, |_| 0);
        assert!(!mixer.has_errors());
        mixer.apply("player", target(), now, false, |_| -50);
        mixer.apply("player", target(), now, true, |_| 0);
        assert!(!mixer.has_errors());
    }
}
