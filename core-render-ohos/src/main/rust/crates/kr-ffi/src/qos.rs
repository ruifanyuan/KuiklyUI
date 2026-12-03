//! `qos/qos.h` (OHOS QoS NDK).

#![allow(non_camel_case_types)]

use std::os::raw::c_int;

pub type QoS_Level = c_int;
pub const QOS_USER_INTERACTIVE: QoS_Level = 0;

unsafe extern "C" {
    pub fn OH_QoS_SetThreadQoS(level: QoS_Level) -> c_int;
}
