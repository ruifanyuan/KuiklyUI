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

//! Host-test doubles for the page root.

use std::sync::Arc;

use kr_core::host::{Root, RootPtr};
use kr_core::view::View;
use kr_json::Json;

/// A root with 2x density and no C++ behind it.
pub struct FakeRoot;

impl Root for FakeRoot {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn ptr(&self) -> RootPtr {
        RootPtr::new(Arc::new(FakeRoot))
    }
    fn execute_mode(&self) -> i32 {
        0
    }
    fn page_name_value(&self) -> Json {
        Json::null()
    }
    fn instance_id_value(&self) -> Json {
        Json::null()
    }
    fn instance_id(&self) -> String {
        "1".into()
    }
    fn take_page_data(&self) -> Option<Json> {
        None
    }
    fn take_parsed_page_data(&self) -> Option<Json> {
        None
    }
    fn vp2px(&self, vp: f64) -> f64 {
        vp * 2.0
    }
    fn px2vp(&self, px: f64) -> f64 {
        px / 2.0
    }
    fn use_oh_shared_preferences(&self) -> bool {
        false
    }
    fn sync_send_event(&self, _: &str) -> bool {
        false
    }
    fn dispatch_init_state(&self, _: i32) {}
    fn on_fatal_exception(&self, _: &Json, _: &str) {}
    fn add_content_view(&self, _: &dyn View, _: i32) {}
}

/// `Arc<dyn Root>` for tests.
pub fn fake_root() -> Arc<dyn Root> {
    Arc::new(FakeRoot)
}
