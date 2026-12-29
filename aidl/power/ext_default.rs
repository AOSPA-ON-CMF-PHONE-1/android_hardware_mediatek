/*
 * Copyright (C) 2026 The PenguinOS Project
 * SPDX-License-Identifier: Apache-2.0
 */

//! Default no-op device extension for the MediaTek Rust Power HAL.

use android_hardware_power::aidl::android::hardware::power::{Boost::Boost, Mode::Mode};

/// Returns `Some(supported)` if the device extension handles `mode`.
pub fn is_mode_supported(_mode: Mode) -> Option<bool> {
    None
}

/// Handles a device-specific mode change; returns `true` to skip common handling.
pub fn set_mode(_mode: Mode, _enabled: bool) -> bool {
    false
}

/// Returns `Some(supported)` if the device extension handles `boost`.
pub fn is_boost_supported(_boost: Boost) -> Option<bool> {
    None
}

/// Handles a device-specific timed boost hint.
pub fn set_boost(_boost: Boost, _duration_ms: i32) {}
