/*
 * Copyright (C) 2026 The PenguinOS Project
 * SPDX-License-Identifier: Apache-2.0
 */

//! MediaTek Rust Power HAL: hint sessions run PenguinOS Laminar frame-aware scheduling
//! (per-thread uclamp.min + gpufreqv2 GPU floor voting), and device modes/boosts dispatch
//! through the pluggable `power_ext` crate.

// The test build has no caller for main() and the service type.
#![cfg_attr(test, allow(dead_code))]

mod cpu;
mod floors;
mod gpu;
mod laminar;
mod session;

use android_hardware_power::aidl::android::hardware::power::{
    Boost::Boost,
    ChannelConfig::ChannelConfig,
    CompositionData::CompositionData,
    CompositionUpdate::CompositionUpdate,
    CpuHeadroomParams::CpuHeadroomParams,
    CpuHeadroomResult::CpuHeadroomResult,
    GpuHeadroomParams::GpuHeadroomParams,
    GpuHeadroomResult::GpuHeadroomResult,
    IPower::{BnPower, IPower},
    IPowerHintSession::{BnPowerHintSession, IPowerHintSession},
    Mode::Mode,
    SessionConfig::SessionConfig,
    SessionHint::SessionHint,
    SessionMode::SessionMode,
    SessionTag::SessionTag,
    SupportInfo::{
        CompositionDataSupportInfo::CompositionDataSupportInfo,
        HeadroomSupportInfo::HeadroomSupportInfo, SupportInfo,
    },
};
use binder::{BinderFeatures, ExceptionCode, Interface, Status, Strong};
use log::{debug, error, info, LevelFilter};
use session::PowerHintSession;

const LOG_TAG: &str = "MTK PowerHAL";

const SUPPORTED_SESSION_TAGS: [SessionTag; 6] = [
    SessionTag::OTHER,
    SessionTag::SURFACEFLINGER,
    SessionTag::HWUI,
    SessionTag::GAME,
    SessionTag::APP,
    SessionTag::SYSUI,
];

// Every session acts on these, see PowerHintSession::hint().
const SUPPORTED_SESSION_HINTS: [SessionHint; 9] = [
    SessionHint::CPU_LOAD_UP,
    SessionHint::CPU_LOAD_DOWN,
    SessionHint::CPU_LOAD_RESET,
    SessionHint::CPU_LOAD_RESUME,
    SessionHint::CPU_LOAD_SPIKE,
    SessionHint::GPU_LOAD_UP,
    SessionHint::GPU_LOAD_DOWN,
    SessionHint::GPU_LOAD_RESET,
    SessionHint::GPU_LOAD_SPIKE,
];

const SUPPORTED_SESSION_MODES: [SessionMode; 2] =
    [SessionMode::POWER_EFFICIENCY, SessionMode::GRAPHICS_PIPELINE];

fn support_bits(values: impl IntoIterator<Item = i32>) -> i64 {
    values.into_iter().fold(0, |mask, value| mask | 1 << value)
}

fn mode_supported(mode: Mode) -> bool {
    power_ext::is_mode_supported(mode)
        .unwrap_or(matches!(mode, Mode::EXPENSIVE_RENDERING | Mode::INTERACTIVE))
}

fn boost_supported(boost: Boost) -> bool {
    power_ext::is_boost_supported(boost).unwrap_or(boost == Boost::INTERACTION)
}

/// Extra Binder threads: sessions are independent, so one app's reports need not queue behind
/// another's.
const BINDER_THREADS: u32 = 2;

fn unsupported() -> Status {
    Status::new_exception(ExceptionCode::UNSUPPORTED_OPERATION, None)
}

struct Power;

impl Power {
    fn create_session(
        &self,
        threads: &[i32],
        duration_nanos: i64,
        tag: SessionTag,
    ) -> binder::Result<(Strong<dyn IPowerHintSession>, u64)> {
        if threads.is_empty() {
            error!("Error: threadIds.size() shouldn't be 0");
            return Err(Status::new_exception(ExceptionCode::ILLEGAL_ARGUMENT, None));
        }
        let session = PowerHintSession::new(threads, duration_nanos, tag);
        let id = session.id();
        Ok((BnPowerHintSession::new_binder(session, BinderFeatures::default()), id))
    }
}

impl Interface for Power {
    fn dump(
        &self,
        output: &mut dyn std::io::Write,
        _args: &[&std::ffi::CStr],
    ) -> Result<(), binder::StatusCode> {
        laminar::dump(output).map_err(|_| binder::StatusCode::FAILED_TRANSACTION)
    }
}

#[allow(non_snake_case)]
impl IPower for Power {
    fn setMode(&self, mode: Mode, enabled: bool) -> binder::Result<()> {
        debug!("setMode {mode:?} {enabled}");
        if power_ext::set_mode(mode, enabled) {
            return Ok(());
        }
        if mode == Mode::EXPENSIVE_RENDERING {
            laminar::set_expensive_rendering(enabled);
        }
        Ok(())
    }

    fn isModeSupported(&self, mode: Mode) -> binder::Result<bool> {
        Ok(mode_supported(mode))
    }

    fn setBoost(&self, boost: Boost, durationMs: i32) -> binder::Result<()> {
        power_ext::set_boost(boost, durationMs);
        match boost {
            // Sent for every batch of input events, so not logged.
            Boost::INTERACTION => laminar::interaction(durationMs),
            _ => debug!("setBoost {boost:?} {durationMs}"),
        }
        Ok(())
    }

    fn isBoostSupported(&self, boost: Boost) -> binder::Result<bool> {
        Ok(boost_supported(boost))
    }

    fn createHintSession(
        &self,
        _tgid: i32,
        _uid: i32,
        threadIds: &[i32],
        durationNanos: i64,
    ) -> binder::Result<Strong<dyn IPowerHintSession>> {
        Ok(self.create_session(threadIds, durationNanos, SessionTag::OTHER)?.0)
    }

    fn getHintSessionPreferredRate(&self) -> binder::Result<i64> {
        Ok(session::PREFERRED_RATE_NANOS)
    }

    fn createHintSessionWithConfig(
        &self,
        _tgid: i32,
        _uid: i32,
        threadIds: &[i32],
        durationNanos: i64,
        tag: SessionTag,
        config: &mut SessionConfig,
    ) -> binder::Result<Strong<dyn IPowerHintSession>> {
        // An unsupported tag must not fail: HintManagerService then stops passing tags for good
        // and creates every later session with createHintSession, as OTHER.
        let tag = if SUPPORTED_SESSION_TAGS.contains(&tag) { tag } else { SessionTag::OTHER };
        let (session, id) = self.create_session(threadIds, durationNanos, tag)?;
        config.id = id as i64;
        Ok(session)
    }

    fn getSessionChannel(&self, _tgid: i32, _uid: i32) -> binder::Result<ChannelConfig> {
        // Sessions report work durations through Binder so they reach the hint sessions.
        Err(unsupported())
    }

    fn closeSessionChannel(&self, _tgid: i32, _uid: i32) -> binder::Result<()> {
        Ok(())
    }

    fn getSupportInfo(&self) -> binder::Result<SupportInfo> {
        Ok(SupportInfo {
            usesSessions: true,
            boosts: support_bits(
                Boost::enum_values().into_iter().filter(|&b| boost_supported(b)).map(|b| b.get()),
            ),
            modes: support_bits(
                Mode::enum_values().into_iter().filter(|&m| mode_supported(m)).map(|m| m.get()),
            ),
            sessionHints: support_bits(SUPPORTED_SESSION_HINTS.map(|h| h.get())),
            sessionModes: support_bits(SUPPORTED_SESSION_MODES.map(|m| m.get())),
            sessionTags: support_bits(SUPPORTED_SESSION_TAGS.map(|t| t.get())),
            compositionData: CompositionDataSupportInfo {
                isSupported: false,
                disableGpuFences: false,
                maxBatchSize: 1,
                alwaysBatch: false,
            },
            headroom: HeadroomSupportInfo {
                isCpuSupported: false,
                isGpuSupported: false,
                cpuMinIntervalMillis: 1000,
                gpuMinIntervalMillis: 1000,
                cpuMinCalculationWindowMillis: 50,
                cpuMaxCalculationWindowMillis: 60000,
                gpuMinCalculationWindowMillis: 50,
                gpuMaxCalculationWindowMillis: 60000,
                cpuMaxTidCount: 5,
            },
        })
    }

    fn getCpuHeadroom(&self, _params: &CpuHeadroomParams) -> binder::Result<CpuHeadroomResult> {
        Err(unsupported())
    }

    fn getGpuHeadroom(&self, _params: &GpuHeadroomParams) -> binder::Result<GpuHeadroomResult> {
        Err(unsupported())
    }

    fn sendCompositionData(&self, _data: &[CompositionData]) -> binder::Result<()> {
        Ok(())
    }

    fn sendCompositionUpdate(&self, _update: &CompositionUpdate) -> binder::Result<()> {
        Ok(())
    }
}

fn main() {
    logger::init(
        logger::Config::default().with_tag_on_device(LOG_TAG).with_max_level(LevelFilter::Info),
    );

    binder::ProcessState::set_thread_pool_max_thread_count(BINDER_THREADS);
    binder::ProcessState::start_thread_pool();

    let service = BnPower::new_binder(Power, BinderFeatures::default());
    let instance = format!("{}/default", <Power as IPower>::get_descriptor());
    info!("Instance {instance}");
    binder::add_service(&instance, service.as_binder()).expect("Failed to register service");

    binder::ProcessState::join_thread_pool();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_capabilities_match_their_aidl_values() {
        assert!(boost_supported(Boost::INTERACTION));
        assert!(mode_supported(Mode::EXPENSIVE_RENDERING));
        assert_eq!(support_bits(SUPPORTED_SESSION_TAGS.map(|tag| tag.get())), 0b111111);
        assert!(!SUPPORTED_SESSION_TAGS.contains(&SessionTag(-1)));
        // POWER_EFFICIENCY (4) is a session mode now, not a hint.
        assert_eq!(support_bits(SUPPORTED_SESSION_HINTS.map(|hint| hint.get())), 0b11_1110_1111);
    }
}
