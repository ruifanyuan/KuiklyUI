//! `performance/KRPerformanceData`: aggregates launch / frame / memory
//! data into the object reported through `onGetPerformanceData`.

use kr_json::Json;

/// `KRPerformanceData::ToJsonString` (key order as in C++):
/// `mode`, `pageExistTime`, `isFirstLaunchOfProcess`,
/// `isFirstLaunchOfPage`, `mainFPS` (when frame data is present),
/// `memory` (as a string, when memory data is present), `pageLoadTime`
/// (launch data as a string).
pub fn performance_data_to_json_string(
    core_mode: i32,
    spent_time: i64,
    is_cold_launch: bool,
    is_page_cold_launch: bool,
    launch_data: &str,
    frame_data: &str,
    memory_data: &str,
) -> String {
    let mut json = Json::object();
    json.object_put("mode", &Json::int(core_mode as i64));
    json.object_put("pageExistTime", &Json::int(spent_time));
    json.object_put("isFirstLaunchOfProcess", &Json::bool_(is_cold_launch));
    json.object_put("isFirstLaunchOfPage", &Json::bool_(is_page_cold_launch));
    if !frame_data.is_empty() {
        // `cJSON_GetNumberValue` of a missing / unparsable item is 0.
        let main_fps = Json::parse(frame_data)
            .ok()
            .and_then(|f| f.as_ref().get("mainFPS").map(|v| v.to_double(0.0)))
            .unwrap_or(0.0);
        json.object_put("mainFPS", &Json::double(main_fps));
    }
    if !memory_data.is_empty() {
        json.object_put("memory", &Json::string(memory_data));
    }
    json.object_put("pageLoadTime", &Json::string(launch_data));
    json.dump()
}
