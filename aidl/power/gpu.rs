/*
 * Copyright (C) 2026 The PenguinOS Project
 * SPDX-License-Identifier: Apache-2.0
 */

//! The shared GPU frequency floor for MediaTek gpufreqv2 (with devfreq fallback).
//! Each owner votes for a step that expires on its own; the floor is the highest live vote,
//! written as `"boost <kHz>"` to `/proc/gpufreqv2/limit_table` (or `"boost 0"` on release).

use log::{info, warn};
use std::collections::HashMap;
use std::fs;
use std::sync::{Condvar, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const GPUFREQ_OPP_TABLE: &str = "/proc/gpufreqv2/gpu_working_opp_table";
const GPUFREQ_LIMIT_TABLE: &str = "/proc/gpufreqv2/limit_table";

// Start GPU votes at a share of this device's maximum clock, then climb its supported levels.
// Frequencies themselves are discovered from the driver, never copied from another SoC.
const MIN_FLOOR_PERCENT: i64 = 45;
/// Each vote expires on its own, including when CPU-only reports keep a session alive.
pub const DEFAULT_LEASE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Owner {
    Session(u64),
    ExpensiveRendering,
    Interaction,
}

/// Index 0 is no vote: the governor picks the clock. Values are in kHz (native gpufreqv2 unit).
/// Read once, the driver's OPP table does not change.
static STEPS: LazyLock<Vec<i64>> = LazyLock::new(|| {
    if let Ok(contents) = fs::read_to_string(GPUFREQ_OPP_TABLE) {
        if let Some(levels) = levels_from_gpufreq_opp_table(&contents) {
            info!(
                "GPU floor uses {} gpufreqv2 OPP levels up to {} kHz",
                levels.len() - 1,
                levels.last().unwrap()
            );
            return levels;
        }
    }
    warn!("No readable gpufreqv2 OPP table; keeping CPU hints without GPU votes");
    vec![0]
});

pub fn steps_khz() -> &'static [i64] {
    &STEPS
}

/// The lowest step at or above `percent` of the maximum clock, or 0 without a table.
pub fn step_at_percent(percent: i64) -> usize {
    let steps = steps_khz();
    let target = (steps.last().copied().unwrap_or(0) * percent + 99) / 100;
    steps.iter().position(|&f| f > 0 && f >= target).unwrap_or(0)
}

/// Parses MediaTek `/proc/gpufreqv2/gpu_working_opp_table` lines such as:
/// `[00] freq: 1047000, volt:  75000, vsram:  75000`
/// Returns `[0, ...]` in ascending kHz from MIN_FLOOR_PERCENT of max up.
pub fn levels_from_gpufreq_opp_table(contents: &str) -> Option<Vec<i64>> {
    let mut frequencies: Vec<i64> = contents
        .lines()
        .filter_map(|line| {
            let after_freq = line.split("freq:").nth(1)?;
            let token = after_freq.split(',').next()?.trim();
            token.parse::<i64>().ok()
        })
        .filter(|&f| f > 0 && f <= 10_000_000)
        .collect();
    if frequencies.is_empty() {
        return None;
    }
    frequencies.sort_unstable();
    frequencies.dedup();
    let minimum = (frequencies.last().unwrap() * MIN_FLOOR_PERCENT + 99) / 100;
    let mut levels = vec![0];
    levels.extend(frequencies.into_iter().filter(|&f| f >= minimum));
    Some(levels)
}

#[derive(Default)]
struct State {
    votes: HashMap<Owner, (usize, Instant)>,
    applied: usize,
    write_failed: bool,
}

impl State {
    fn top(&self) -> usize {
        self.votes.values().map(|&(step, _)| step).max().unwrap_or(0)
    }

    fn apply(&mut self) {
        let top = self.top();
        if top == self.applied {
            return;
        }
        let khz = steps_khz().get(top).copied().unwrap_or(0);
        let cmd = format!("boost {khz}");
        if let Err(e) = fs::write(GPUFREQ_LIMIT_TABLE, &cmd) {
            if !self.write_failed {
                warn!("Cannot write '{cmd}' to {GPUFREQ_LIMIT_TABLE}: {e}");
            }
            self.write_failed = true;
            return;
        }
        self.write_failed = false;
        self.applied = top;
    }
}

struct Votes {
    state: Mutex<State>,
    changed: Condvar,
}

static VOTES: LazyLock<Votes> = LazyLock::new(|| {
    // Release any stale boost left by a previous instance.
    let _ = fs::write(GPUFREQ_LIMIT_TABLE, "boost 0");
    thread::Builder::new()
        .name("laminar-gpu".to_owned())
        .spawn(lease_loop)
        .expect("Failed to start the GPU lease thread");
    Votes { state: Mutex::default(), changed: Condvar::new() }
});

fn lease_loop() {
    let mut state = VOTES.state.lock().unwrap();
    loop {
        let now = Instant::now();
        state.votes.retain(|_, &mut (_, deadline)| deadline > now);
        state.apply();
        if state.votes.is_empty() && state.applied == 0 {
            state = VOTES.changed.wait(state).unwrap();
        } else {
            // Also retry a failed release; an I/O error must not strand a high floor.
            let next = state
                .votes
                .values()
                .map(|&(_, deadline)| deadline)
                .fold(now + DEFAULT_LEASE, Instant::min);
            let timeout = next.saturating_duration_since(now);
            state = VOTES.changed.wait_timeout(state, timeout).unwrap().0;
        }
    }
}

/// Votes `step` for `owner` for `lease`; step 0 withdraws the vote.
pub fn vote(owner: Owner, step: usize, lease: Duration) {
    let mut state = VOTES.state.lock().unwrap();
    if step > 0 && step < steps_khz().len() {
        state.votes.insert(owner, (step, Instant::now() + lease));
    } else {
        state.votes.remove(&owner);
    }
    state.apply();
    VOTES.changed.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gpufreqv2_opp_table() {
        let table = "\
[00] freq: 1047000, volt:  75000, vsram:  75000
[01] freq:  850000, volt:  70000, vsram:  75000
[02] freq:  700000, volt:  66000, vsram:  75000
[03] freq:  500000, volt:  62000, vsram:  75000
[04] freq:  300000, volt:  58000, vsram:  75000
";
        assert_eq!(
            levels_from_gpufreq_opp_table(table).unwrap(),
            vec![0, 500_000, 700_000, 850_000, 1_047_000]
        );
        assert!(levels_from_gpufreq_opp_table("").is_none());
    }

    #[test]
    fn top_vote_wins() {
        let mut state = State::default();
        let later = Instant::now() + Duration::from_secs(1);
        state.votes.insert(Owner::Session(1), (2, later));
        state.votes.insert(Owner::Interaction, (1, later));
        assert_eq!(state.top(), 2);
        state.votes.remove(&Owner::Session(1));
        assert_eq!(state.top(), 1);
    }
}
