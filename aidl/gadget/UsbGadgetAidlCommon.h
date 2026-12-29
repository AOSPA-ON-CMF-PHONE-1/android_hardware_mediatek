/*
 * Copyright (C) 2020 The Android Open Source Project
 * SPDX-FileCopyrightText: 2024-2026 The LineageOS Project
 * SPDX-License-Identifier: Apache-2.0
 */

#pragma once

#include <aidl/android/hardware/usb/gadget/GadgetFunction.h>
#include <aidl/android/hardware/usb/gadget/Status.h>
#include <android-base/file.h>
#include <android-base/properties.h>
#include <android-base/unique_fd.h>

#include <dirent.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/inotify.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#include <utils/Log.h>

#include <chrono>
#include <condition_variable>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace aidl {
namespace android {
namespace hardware {
namespace usb {
namespace gadget {

constexpr int kBufferSize = 512;
constexpr int kMaxFilePathLength = 256;
constexpr int kEpollEvents = 10;
constexpr bool kDebug = false;
constexpr int kDisconnectWaitUs = 100000;
constexpr int kPullUpDelay = 500000;
constexpr int kShutdownMonitor = 100;

constexpr char kBuildType[] = "ro.build.type";
constexpr char kPersistentVendorConfig[] = "persist.vendor.usb.usbradio.config";
constexpr char kVendorConfig[] = "vendor.usb.config";
constexpr char kVendorRndisConfig[] = "vendor.usb.rndis.config";
constexpr char kUvcEnabled[] = "ro.usb.uvc.enabled";

#define GADGET_PATH "/config/usb_gadget/g1/"
#define PULLUP_PATH GADGET_PATH "UDC"
#define PERSISTENT_BOOT_MODE "ro.bootmode"
#define VENDOR_ID_PATH GADGET_PATH "idVendor"
#define PRODUCT_ID_PATH GADGET_PATH "idProduct"
#define DEVICE_CLASS_PATH GADGET_PATH "bDeviceClass"
#define DEVICE_SUB_CLASS_PATH GADGET_PATH "bDeviceSubClass"
#define DEVICE_PROTOCOL_PATH GADGET_PATH "bDeviceProtocol"
#define DESC_USE_PATH GADGET_PATH "os_desc/use"
#define OS_DESC_PATH GADGET_PATH "os_desc/b.1"
#define CONFIG_PATH GADGET_PATH "configs/b.1/"
#define FUNCTIONS_PATH GADGET_PATH "functions/"
#define FUNCTION_NAME "function"
#define FUNCTION_PATH CONFIG_PATH FUNCTION_NAME
#define RNDIS_PATH FUNCTIONS_PATH "gsi.rndis"

using ::android::base::GetProperty;
using ::android::base::SetProperty;
using ::android::base::unique_fd;
using ::android::base::WriteStringToFile;

using ::std::lock_guard;
using ::std::move;
using ::std::mutex;
using ::std::string;
using ::std::thread;
using ::std::unique_ptr;
using ::std::vector;
using ::std::chrono::microseconds;
using ::std::chrono::steady_clock;
using ::std::literals::chrono_literals::operator""ms;

class MonitorFfs {
  private:
    unique_fd mInotifyFd;
    unique_fd mEventFd;
    unique_fd mEpollFd;
    vector<int> mWatchFd;
    vector<string> mEndpointList;
    std::mutex mLock;
    std::condition_variable mCv;
    std::mutex mLockFd;
    bool mCurrentUsbFunctionsApplied;
    unique_ptr<thread> mMonitor;
    void (*mCallback)(bool functionsApplied, void* payload);
    void* mPayload;
    const char* const mGadgetName;
    bool mMonitorRunning;

  public:
    explicit MonitorFfs(const char* const gadget);
    void reset();
    bool startMonitor();
    bool waitForPullUp(int timeout_ms);
    bool addInotifyFd(string fd);
    void addEndPoint(string ep);
    void registerFunctionsAppliedCallback(void (*callback)(bool functionsApplied, void* payload),
                                          void* payload);
    bool isMonitorRunning();
    static void* startMonitorFd(void* param);
};

int addEpollFd(const unique_fd& epfd, const unique_fd& fd);
int unlinkFunctions(const char* path);
int linkFunction(const char* function, int index);
Status setVidPid(const char* vid, const char* pid);
std::string getVendorFunctions();
Status addAdb(MonitorFfs* monitorFfs, int* functionCount);
Status addGenericAndroidFunctions(MonitorFfs* monitorFfs, uint64_t functions, bool* ffsEnabled,
                                  int* functionCount);
Status resetGadget();

}  // namespace gadget
}  // namespace usb
}  // namespace hardware
}  // namespace android
}  // namespace aidl
