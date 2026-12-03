//! Parity of the Rust port with the C++ `KRPerformanceData` /
//! `KRLaunchData` / `KRPageCreateTrace` formats and the manager lifecycle.

use std::sync::Arc;

use kr_json::Json;
use kr_perf::launch::{LaunchData, EVENT_COUNT};
use kr_perf::{
    data::performance_data_to_json_string, parse_page_create_trace, InitState, PerformanceManager,
    PageCreateTrace, MONITOR_TYPE_FRAME, MONITOR_TYPE_LAUNCH, MONITOR_TYPE_MEMORY,
};

fn keys(json: &str) -> Vec<String> {
    let parsed = Json::parse(json).expect("valid json");
    let mut keys = Vec::new();
    parsed.as_ref().for_each(|k, _| {
        keys.push(k.to_owned());
        true
    });
    keys
}

fn field<'a>(json: &'a Json, key: &str) -> kr_json::JsonRef<'a> {
    json.as_ref().get(key).expect("key")
}

#[test]
fn parse_page_create_trace_reads_every_field() {
    let trace = parse_page_create_trace(
        r#"{"on_create_start":1,"on_new_page_start":2,"on_new_page_end":3,"on_build_start":4,
            "on_build_end":5,"on_layout_start":6,"on_layout_end":7,"on_create_end":8.9}"#,
    );
    assert_eq!(
        trace,
        PageCreateTrace {
            create_start_time_millis: 1,
            new_page_start_time_millis: 2,
            new_page_end_time_millis: 3,
            build_start_time_millis: 4,
            build_end_time_millis: 5,
            layout_start_time_millis: 6,
            layout_end_time_millis: 7,
            create_end_time_millis: 8,
        }
    );
    assert_eq!(parse_page_create_trace("not json"), PageCreateTrace::default());
    assert_eq!(parse_page_create_trace(r#"{"on_create_end":"x"}"#).create_end_time_millis, 0);
}

#[test]
fn launch_data_costs_and_key_order_match_cpp() {
    // Timestamps chosen so every cost is a distinct value.
    let mut t = [0i64; EVENT_COUNT];
    t[0] = 1000; // OnInit (ArkTS launch time)
    t[2] = 1010; // InitCoreStart -> initViewCost 10
    t[3] = 1030; // InitCoreFinish -> initRenderCoreCost 20
    t[4] = 1035; // ContextInitStart
    t[5] = 1065; // ContextInitFinish -> initRenderContextCost 30
    t[6] = 1070; // CreateInstanceStart
    t[15] = 1110; // CreateInstanceFinish -> createInstanceCost 40
    t[7] = 1120; // NewPageStart
    t[8] = 1170; // NewPageFinish -> newPageCost 50
    t[9] = 1180; // CreatePageStart
    t[10] = 1190; // PageBuildStart
    t[12] = 1210; // PageLayoutStart
    t[11] = 1260; // PageBuildFinish -> pageBuildCost 70
    t[13] = 1280; // PageLayoutFinish -> pageLayoutCost 70
    t[14] = 1290; // CreatePageFinish -> createPageCost 110
    t[16] = 1360; // FirstFramePaint -> renderCost 70, firstPaintCost 360
    let data = LaunchData::new(&t);
    assert_eq!(data.init_render_view_cost, 10);
    assert_eq!(data.init_render_core_cost, 20);
    assert_eq!(data.init_render_context_cost, 30);
    assert_eq!(data.create_instance_cost, 40);
    assert_eq!(data.new_page_cost, 50);
    assert_eq!(data.page_build_cost, 70);
    assert_eq!(data.page_layout_cost, 70);
    assert_eq!(data.page_create_cost, 110);
    assert_eq!(data.render_cost, 70);
    assert_eq!(data.first_frame_paint_cost, 360);
    let json = data.to_json_string();
    assert_eq!(
        keys(&json),
        [
            "firstPaintCost",
            "initViewCost",
            "initRenderCoreCost",
            "initRenderContextCost",
            "createInstanceCost",
            "newPageCost",
            "pageBuildCost",
            "pageLayoutCost",
            "createPageCost",
            "renderCost",
        ]
    );
    let parsed = Json::parse(&json).unwrap();
    assert_eq!(field(&parsed, "firstPaintCost").to_int(-1), 360);
    assert_eq!(field(&parsed, "createPageCost").to_int(-1), 110);
    assert_eq!(field(&parsed, "renderCost").to_int(-1), 70);
}

#[test]
fn performance_data_matches_cpp_format() {
    let launch = r#"{"firstPaintCost":1}"#;
    let frame = r#"{"totalDuration":66,"hitchesDuration":33,"frameCount":2,"mainFPS":30}"#;
    let memory = r#"{"avgIncrement":1,"peakIncrement":2,"appPeak":3,"appAvg":4}"#;
    let json = performance_data_to_json_string(4, 1234, true, false, launch, frame, memory);
    let parsed = Json::parse(&json).unwrap();
    assert_eq!(
        keys(&json),
        [
            "mode",
            "pageExistTime",
            "isFirstLaunchOfProcess",
            "isFirstLaunchOfPage",
            "mainFPS",
            "memory",
            "pageLoadTime",
        ]
    );
    assert_eq!(field(&parsed, "mode").to_int(-1), 4);
    assert_eq!(field(&parsed, "pageExistTime").to_int(-1), 1234);
    assert!(field(&parsed, "isFirstLaunchOfProcess").to_bool(false));
    assert!(!field(&parsed, "isFirstLaunchOfPage").to_bool(true));
    assert_eq!(field(&parsed, "mainFPS").to_double(-1.0), 30.0);
    // `memory` and `pageLoadTime` are JSON strings holding the sub-documents.
    assert_eq!(field(&parsed, "memory").to_string_lossy(), memory);
    assert_eq!(field(&parsed, "pageLoadTime").to_string_lossy(), launch);

    // Without frame / memory monitors the keys are omitted; unparsable
    // frame data still yields mainFPS = 0 (cJSON_GetNumberValue(NULL)).
    let json = performance_data_to_json_string(4, 5, false, true, "{}", "", "");
    assert_eq!(keys(&json), ["mode", "pageExistTime", "isFirstLaunchOfProcess", "isFirstLaunchOfPage", "pageLoadTime"]);
    let json = performance_data_to_json_string(4, 5, false, true, "{}", "not json", "");
    let parsed = Json::parse(&json).unwrap();
    assert_eq!(field(&parsed, "mainFPS").to_double(-1.0), 0.0);
}

#[test]
fn manager_lifecycle_matches_cpp() {
    let page = "ParityPage";
    let mask = MONITOR_TYPE_LAUNCH | MONITOR_TYPE_FRAME | MONITOR_TYPE_MEMORY;
    let manager = PerformanceManager::new_shared(mask, page, "parity-a", 4);
    assert!(kr_perf::lookup("parity-a").is_none());
    manager.register();
    assert!(kr_perf::lookup("parity-a").is_some());
    assert!(kr_perf::get_performance_data("parity-a").is_some());

    // Launch phases -> page-create trace -> launch report data.
    manager.set_ark_launch_time(1_000_000);
    for state in [
        InitState::RenderViewInit,
        InitState::InitCoreStart,
        InitState::InitCoreFinish,
        InitState::InitContextStart,
        InitState::InitContextFinish,
        InitState::CreateInstanceStart,
        InitState::CreateInstanceFinish,
    ] {
        manager.notify_init_state(state);
    }
    let trace = parse_page_create_trace(
        r#"{"on_create_start":100,"on_new_page_start":10,"on_new_page_end":17,"on_build_start":20,
            "on_build_end":45,"on_layout_start":45,"on_layout_end":60,"on_create_end":70}"#,
    );
    kr_perf::on_page_create_finish("parity-a", &trace);
    let launch = Json::parse(&manager.get_launch_data()).unwrap();
    assert_eq!(field(&launch, "newPageCost").to_int(-1), 7);
    assert_eq!(field(&launch, "createPageCost").to_int(-1), -30);
    assert_eq!(field(&launch, "pageBuildCost").to_int(-1), 25);
    assert_eq!(field(&launch, "pageLayoutCost").to_int(-1), 15);

    // Data: frame and memory present; pageExistTime since the ArkTS launch time.
    let all = Json::parse(&kr_perf::get_performance_data("parity-a").unwrap()).unwrap();
    assert_eq!(field(&all, "mode").to_int(-1), 4);
    assert!(field(&all, "pageExistTime").to_int(0) > 1_000_000);
    assert!(field(&all, "isFirstLaunchOfPage").to_bool(false));
    assert_eq!(field(&all, "mainFPS").to_double(-1.0), 0.0);
    let memory = field(&all, "memory").to_string_lossy();
    assert_eq!(keys(&memory), ["avgIncrement", "peakIncrement", "appPeak", "appAvg"]);

    // First frame paint starts the frame / memory monitors (the C++ switch
    // falls through to Resume); destroy reports once more, then release.
    manager.notify_init_state(InitState::FirstFramePaint);
    manager.notify_init_state(InitState::Pause);
    manager.notify_init_state(InitState::Destroy);
    let frame = Json::parse(&manager.get_frame_data()).unwrap();
    assert_eq!(field(&frame, "frameCount").to_int(-1), 0);
    assert_eq!(field(&frame, "mainFPS").to_double(-1.0), 0.0);

    let released = Arc::downgrade(&manager);
    manager.unregister();
    assert!(kr_perf::lookup("parity-a").is_none());
    assert!(kr_perf::get_performance_data("parity-a").is_none());
    drop(manager);
    assert!(released.upgrade().is_none());

    // A second page with the same name is not a cold page launch; the
    // process cold-launch flag goes to the first RenderViewInit only.
    let first = PerformanceManager::new_shared(MONITOR_TYPE_LAUNCH, page, "parity-b", 4);
    let second = PerformanceManager::new_shared(MONITOR_TYPE_LAUNCH, page, "parity-c", 4);
    second.notify_init_state(InitState::RenderViewInit);
    first.notify_init_state(InitState::RenderViewInit);
    let data = Json::parse(&first.get_performance_data()).unwrap();
    assert!(!field(&data, "isFirstLaunchOfPage").to_bool(true));
    assert!(!field(&data, "isFirstLaunchOfProcess").to_bool(true));
}

#[test]
fn manager_without_monitors_reports_nothing() {
    let manager = PerformanceManager::new_shared(0, "ParityEmpty", "parity-empty", 4);
    manager.register();
    assert_eq!(manager.get_performance_data(), "");
    assert_eq!(manager.get_launch_data(), "{}");
    assert_eq!(manager.get_frame_data(), "");
    assert_eq!(manager.get_memory_data(), "");
    assert!(kr_perf::get_performance_data("parity-empty").is_none());
    // No monitors: destroy must not report (C++ `!monitors_.empty()`).
    manager.notify_init_state(InitState::Destroy);
    assert!(InitState::from_i32(0).is_none());
    assert!(InitState::from_i32(12).is_none());
}
