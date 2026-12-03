/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the KuiklyUI License;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Platform services for `kr-perf` (`crates/kr-perf`): the log adapter path
//! and the ArkTS module forward (`KRCppModule_CallArkTSMethod`, async).
//! The page root (`kuikly_rust/src/root.rs`) owns each page's
//! `PerformanceManager` directly.

use std::sync::Arc;

use kr_perf::Platform;

struct PerfPlatform;

impl Platform for PerfPlatform {
    fn log(&self, level: i32, tag: &str, msg: &str) {
        kr_modules::base::log_with_tag(level, tag, msg);
    }

    fn call_arkts(&self, instance_id: &str, module_name: &str, method: &str, data_utf16: &[u16]) {
        kr_modules::base::call_arkts_method_utf16(instance_id, module_name, method, data_utf16);
    }
}

/// Installs the platform services (idempotent; called from `modules::init`
/// before the first page). Without it the manager neither logs nor reports
/// `onGetLaunchData` / `onGetPerformanceData` to ArkTS.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]  // only the OHOS napi Init reaches it
pub(crate) fn init() {
    kr_perf::set_platform(Arc::new(PerfPlatform));
}
