/*
 * Copyright (C) 2026 The PenguinOS Project
 * SPDX-License-Identifier: Apache-2.0
 */

//! Hint sessions: PenguinOS Laminar frame-aware ADPF controller for every session.

use crate::floors::GpuHint;
use crate::laminar::{system_prop_int, Laminar};
use android_hardware_power::aidl::android::hardware::power::{
    IPowerHintSession::IPowerHintSession, SessionConfig::SessionConfig,
    SessionHint::SessionHint, SessionMode::SessionMode, SessionTag::SessionTag,
    WorkDuration::WorkDuration,
};
use binder::{ExceptionCode, Interface, Status};
use log::{debug, error, info};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// 120 Hz capable displays report work durations at up to 8.33ms intervals.
pub const PREFERRED_RATE_NANOS: i64 = 8_333_333;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct State {
    threads: Vec<i32>,
    /// pause() makes a session inactive; close() ends it for good.
    closed: bool,
    active: bool,
}

pub struct PowerHintSession {
    id: u64,
    debug: bool,
    laminar: Arc<Laminar>,
    state: Mutex<State>,
}

impl PowerHintSession {
    pub fn new(threads: &[i32], duration_nanos: i64, tag: SessionTag) -> PowerHintSession {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let debug = system_prop_int("vendor.debug.enable.adpf", 0) == 1;
        let session = PowerHintSession {
            id,
            debug,
            laminar: Laminar::new(id, threads, tag),
            state: Mutex::new(State { threads: threads.to_vec(), closed: false, active: true }),
        };
        session.set_target(duration_nanos);
        session
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    fn set_target(&self, target_nanos: i64) {
        if target_nanos <= 0 {
            return;
        }
        self.laminar.set_target(target_nanos);
    }

    fn hint(&self, hint: SessionHint) {
        if self.debug {
            info!("session {} hint {hint:?}", self.id);
        }
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return;
        }
        // CPU_LOAD_RESET and CPU_LOAD_RESUME must wake the session up if it is inactive.
        if matches!(hint, SessionHint::CPU_LOAD_RESET | SessionHint::CPU_LOAD_RESUME) {
            state.active = true;
        }
        if !state.active {
            return;
        }
        match hint {
            SessionHint::CPU_LOAD_UP => self.laminar.load_up(),
            SessionHint::CPU_LOAD_DOWN => self.laminar.load_down(),
            SessionHint::CPU_LOAD_RESET => self.laminar.rebaseline(),
            SessionHint::CPU_LOAD_RESUME => self.laminar.resume(),
            SessionHint::CPU_LOAD_SPIKE => self.laminar.load_spike(),
            SessionHint::GPU_LOAD_UP => self.laminar.gpu_hint(GpuHint::Up),
            SessionHint::GPU_LOAD_DOWN => self.laminar.gpu_hint(GpuHint::Down),
            SessionHint::GPU_LOAD_RESET => self.laminar.gpu_hint(GpuHint::Reset),
            SessionHint::GPU_LOAD_SPIKE => self.laminar.gpu_hint(GpuHint::Spike),
            _ => {}
        }
    }

    fn close_session(&self) {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return;
        }
        self.laminar.reset();
        state.closed = true;
        state.threads.clear();
    }
}

impl Drop for PowerHintSession {
    fn drop(&mut self) {
        self.close_session();
    }
}

impl Interface for PowerHintSession {}

#[allow(non_snake_case)]
impl IPowerHintSession for PowerHintSession {
    fn updateTargetWorkDuration(&self, targetDurationNanos: i64) -> binder::Result<()> {
        self.set_target(targetDurationNanos);
        Ok(())
    }

    fn reportActualWorkDuration(&self, durations: &[WorkDuration]) -> binder::Result<()> {
        let state = self.state.lock().unwrap();
        if state.closed || !state.active {
            return Ok(());
        }
        let Some(longest) = durations
            .iter()
            .reduce(|max, d| if d.durationNanos > max.durationNanos { d } else { max })
        else {
            return Ok(());
        };
        if self.debug {
            info!(
                "session {} actual {} ns, cpu {} ns, gpu {} ns",
                self.id, longest.durationNanos, longest.cpuDurationNanos, longest.gpuDurationNanos
            );
        }
        self.laminar.report(longest.durationNanos, longest.cpuDurationNanos, longest.gpuDurationNanos);
        Ok(())
    }

    fn pause(&self) -> binder::Result<()> {
        let mut state = self.state.lock().unwrap();
        if !state.closed {
            self.laminar.reset();
            state.active = false;
        }
        Ok(())
    }

    fn resume(&self) -> binder::Result<()> {
        let mut state = self.state.lock().unwrap();
        if !state.closed {
            state.active = true;
        }
        Ok(())
    }

    fn close(&self) -> binder::Result<()> {
        self.close_session();
        Ok(())
    }

    fn sendHint(&self, hint: SessionHint) -> binder::Result<()> {
        self.hint(hint);
        Ok(())
    }

    fn setThreads(&self, threadIds: &[i32]) -> binder::Result<()> {
        debug!("session {} threads {threadIds:?}", self.id);
        if threadIds.is_empty() {
            error!("Threads list is empty");
            return Err(Status::new_exception(ExceptionCode::ILLEGAL_ARGUMENT, None));
        }
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Ok(());
        }
        state.threads = threadIds.to_vec();
        self.laminar.set_threads(threadIds);
        self.laminar.rebaseline();
        state.active = true;
        Ok(())
    }

    fn setMode(&self, mode: SessionMode, enabled: bool) -> binder::Result<()> {
        debug!("session {} mode {mode:?} {enabled}", self.id);
        let state = self.state.lock().unwrap();
        if state.closed || !crate::SUPPORTED_SESSION_MODES.contains(&mode) {
            return Ok(());
        }
        self.laminar.set_mode(mode, enabled);
        Ok(())
    }

    fn getSessionConfig(&self) -> binder::Result<SessionConfig> {
        Ok(SessionConfig { id: self.id as i64 })
    }
}
