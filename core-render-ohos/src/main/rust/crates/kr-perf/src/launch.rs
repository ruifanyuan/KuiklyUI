//! `performance/launch/{KRLaunchMonitor,KRLaunchData}`: page launch
//! phase timings (system clock, epoch ms, to line up with the
//! KuiklyCore page-creation events).

use std::sync::{Arc, Mutex};

use kr_json::Json;

use crate::{system_time_millis, MonitorHooks, PageCreateTrace};

/// `KRLaunchEvent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum LaunchEvent {
    OnInit = 0,
    OnKRRenderViewInit = 1,
    OnInitCoreStart = 2,
    OnInitCoreFinish = 3,
    OnContextInitStart = 4,
    OnContextInitFinish = 5,
    OnCreateInstanceStart = 6,
    OnNewPageStart = 7,
    OnNewPageFinish = 8,
    OnCreatePageStart = 9,
    OnPageBuildStart = 10,
    OnPageBuildFinish = 11,
    OnPageLayoutStart = 12,
    OnPageLayoutFinish = 13,
    OnCreatePageFinish = 14,
    OnCreateInstanceFinish = 15,
    OnFirstFramePaint = 16,
    OnPause = 17,
}

/// `kEventCont`.
pub const EVENT_COUNT: usize = 18;

/// `KRLaunchData`: the pairwise costs derived from the event timestamps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchData {
    pub init_render_view_cost: i64,
    pub init_render_core_cost: i64,
    pub init_render_context_cost: i64,
    pub create_instance_cost: i64,
    pub new_page_cost: i64,
    pub page_build_cost: i64,
    pub page_layout_cost: i64,
    pub page_create_cost: i64,
    pub render_cost: i64,
    pub first_frame_paint_cost: i64,
}

fn cost(timestamps: &[i64; EVENT_COUNT], cur: LaunchEvent, pre: LaunchEvent) -> i64 {
    timestamps[cur as usize] - timestamps[pre as usize]
}

impl LaunchData {
    pub fn new(timestamps: &[i64; EVENT_COUNT]) -> LaunchData {
        use LaunchEvent::*;
        LaunchData {
            init_render_view_cost: cost(timestamps, OnInitCoreStart, OnInit),
            init_render_core_cost: cost(timestamps, OnInitCoreFinish, OnInitCoreStart),
            init_render_context_cost: cost(timestamps, OnContextInitFinish, OnContextInitStart),
            create_instance_cost: cost(timestamps, OnCreateInstanceFinish, OnCreateInstanceStart),
            new_page_cost: cost(timestamps, OnNewPageFinish, OnNewPageStart),
            page_build_cost: cost(timestamps, OnPageBuildFinish, OnPageBuildStart),
            page_layout_cost: cost(timestamps, OnPageLayoutFinish, OnPageLayoutStart),
            page_create_cost: cost(timestamps, OnCreatePageFinish, OnCreatePageStart),
            render_cost: cost(timestamps, OnFirstFramePaint, OnCreatePageFinish),
            first_frame_paint_cost: cost(timestamps, OnFirstFramePaint, OnInit),
        }
    }

    /// `ToJSONString` (key order as in C++).
    pub fn to_json_string(&self) -> String {
        let mut json = Json::object();
        json.object_put("firstPaintCost", &Json::int(self.first_frame_paint_cost));
        json.object_put("initViewCost", &Json::int(self.init_render_view_cost));
        json.object_put("initRenderCoreCost", &Json::int(self.init_render_core_cost));
        json.object_put("initRenderContextCost", &Json::int(self.init_render_context_cost));
        json.object_put("createInstanceCost", &Json::int(self.create_instance_cost));
        json.object_put("newPageCost", &Json::int(self.new_page_cost));
        json.object_put("pageBuildCost", &Json::int(self.page_build_cost));
        json.object_put("pageLayoutCost", &Json::int(self.page_layout_cost));
        json.object_put("createPageCost", &Json::int(self.page_create_cost));
        json.object_put("renderCost", &Json::int(self.render_cost));
        json.dump()
    }
}

/// `KRLaunchMonitor`: records the timestamp of every launch phase.
pub struct LaunchMonitor {
    timestamps: Mutex<[i64; EVENT_COUNT]>,
}

impl LaunchMonitor {
    pub fn new_shared() -> Arc<LaunchMonitor> {
        Arc::new(LaunchMonitor {
            timestamps: Mutex::new([0; EVENT_COUNT]),
        })
    }

    fn stamp(&self, event: LaunchEvent, value: i64) {
        self.timestamps.lock().unwrap_or_else(|p| p.into_inner())[event as usize] = value;
    }

    /// `SetArkLaunchTime`: `kEventOnInit` is the ArkTS page start.
    pub fn set_ark_launch_time(&self, timestamp: i64) {
        self.stamp(LaunchEvent::OnInit, timestamp);
    }

    /// `OnPageCreateFinish`: the eight KuiklyCore timestamps.
    pub fn on_page_create_finish(&self, trace: &PageCreateTrace) {
        use LaunchEvent::*;
        self.stamp(OnNewPageStart, trace.new_page_start_time_millis);
        self.stamp(OnNewPageFinish, trace.new_page_end_time_millis);
        self.stamp(OnCreatePageStart, trace.create_start_time_millis);
        self.stamp(OnPageBuildStart, trace.build_start_time_millis);
        self.stamp(OnPageBuildFinish, trace.build_end_time_millis);
        self.stamp(OnPageLayoutStart, trace.layout_start_time_millis);
        self.stamp(OnPageLayoutFinish, trace.layout_end_time_millis);
        self.stamp(OnCreatePageFinish, trace.create_end_time_millis);
        crate::platform::info("LaunchMonitor", "OnPageCreateFinish");
    }

    /// `GetMonitorData`.
    pub fn get_monitor_data(&self) -> String {
        let timestamps = *self.timestamps.lock().unwrap_or_else(|p| p.into_inner());
        LaunchData::new(&timestamps).to_json_string()
    }
}

impl MonitorHooks for LaunchMonitor {
    fn on_render_view_init(&self) {
        self.stamp(LaunchEvent::OnKRRenderViewInit, system_time_millis());
    }
    fn on_init_core_start(&self) {
        self.stamp(LaunchEvent::OnInitCoreStart, system_time_millis());
    }
    fn on_init_core_finish(&self) {
        self.stamp(LaunchEvent::OnInitCoreFinish, system_time_millis());
    }
    fn on_init_context_start(&self) {
        self.stamp(LaunchEvent::OnContextInitStart, system_time_millis());
    }
    fn on_init_context_finish(&self) {
        self.stamp(LaunchEvent::OnContextInitFinish, system_time_millis());
    }
    fn on_create_instance_start(&self) {
        self.stamp(LaunchEvent::OnCreateInstanceStart, system_time_millis());
    }
    fn on_create_instance_finish(&self) {
        self.stamp(LaunchEvent::OnCreateInstanceFinish, system_time_millis());
    }
    fn on_first_frame_paint(&self) {
        self.stamp(LaunchEvent::OnFirstFramePaint, system_time_millis());
    }
}
