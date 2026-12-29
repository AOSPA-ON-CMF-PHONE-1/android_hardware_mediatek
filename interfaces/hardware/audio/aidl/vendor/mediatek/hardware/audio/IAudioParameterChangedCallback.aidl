/*
 * Copyright (C) 2026 Paranoid Android
 *
 * SPDX-License-Identifier: Apache-2.0
 */

package vendor.mediatek.hardware.audio;

@VintfStability
interface IAudioParameterChangedCallback {
    void audioParameterChangedCallback(in String keyValuePairs);
}
