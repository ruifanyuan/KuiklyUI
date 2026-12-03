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

//! Port of `expand/events/common_event/KRCommonEventManager.{h,cpp}` and
//! `KRCommonEventName.h`: system `OH_CommonEvent_*` subscriptions shared by
//! all render instances. The only event is the status bar click, which the
//! scrollers turn into "back to top" (`View::on_status_bar_clicked`).
//!
//! Lifetime: a process singleton; the system subscription starts with the
//! first subscriber and ends when the last one unsubscribes. The system
//! callback runs on an FFRT worker, so dispatch is posted to the main
//! thread (`KRMainThread::RunOnMainThread`), then every active instance's
//! view tree is walked through its [`RenderCore`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::CStr;
use std::sync::{Mutex, MutexGuard, OnceLock};

#[cfg(target_env = "ohos")]
use std::ffi::CString;
#[cfg(target_env = "ohos")]
use std::os::raw::{c_char, c_void};
#[cfg(target_env = "ohos")]
#[cfg(target_env = "ohos")]
#[cfg(target_env = "ohos")]
use kr_ffi::bindings::system::{
    CommonEvent_ErrCode_COMMONEVENT_ERR_OK, CommonEvent_RcvData, CommonEvent_SubscribeInfo,
    OH_CommonEvent_CreateSubscribeInfo, OH_CommonEvent_CreateSubscriber, OH_CommonEvent_DestroySubscribeInfo,
    OH_CommonEvent_DestroySubscriber, OH_CommonEvent_GetEventFromRcvData, OH_CommonEvent_Subscribe,
    OH_CommonEvent_UnSubscribe,
};
use kr_ffi::hilog::{self, DOMAIN, LOG_INFO};

use crate::context::core_for;

/// `CommonEventName::COMMON_EVENT_CLICK_STATUSBAR`.
pub const COMMON_EVENT_CLICK_STATUSBAR: &str = "usual.event.CLICK_STATUSBAR";

/// `CommonEventNameToEventString` for every known name.
const KNOWN_EVENTS: &[&str] = &[COMMON_EVENT_CLICK_STATUSBAR];

const LOG_TAG: &CStr = c"KRCommonEvent";

/// One live `OH_CommonEvent_Subscribe`: the subscriber and the info it was
/// created from, as addresses (the NDK handles are opaque).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SystemSubscriber {
    subscriber: usize,
    info: usize,
}

#[derive(Default)]
struct State {
    /// `subscribed_instances_`: event -> instance ids.
    instances: BTreeMap<&'static str, BTreeSet<String>>,
    /// `KRRenderView::is_active_` per instance (resumed pages); only
    /// active instances receive events.
    active: BTreeSet<String>,
    /// `system_subscribers_` + `system_subscribe_infos_`: event -> handles
    /// (present only while the system subscription is live).
    systems: HashMap<&'static str, SystemSubscriber>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

fn lock() -> MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|p| p.into_inner())
}

fn log(level: hilog::LogLevel, msg: &str) {
    hilog::log(level, DOMAIN, LOG_TAG, msg);
}

/// `CommonEventNameFromEventString`.
pub fn known_event(event: &str) -> Option<&'static str> {
    KNOWN_EVENTS.iter().copied().find(|known| *known == event)
}

/// `KRCommonEventManager::Subscribe`: registers `instance_id` for `event`
/// and starts the system subscription when it is not live yet (first
/// subscriber, or a retry after a failed subscribe).
pub fn subscribe(event: &str, instance_id: &str) {
    let Some(event) = known_event(event) else {
        return;
    };
    if instance_id.is_empty() {
        return;
    }
    let need_system_subscribe = {
        let mut s = lock();
        s.instances.entry(event).or_default().insert(instance_id.to_owned());
        !s.systems.contains_key(event)
    };
    if need_system_subscribe {
        subscribe_system(event);
    }
}

/// `KRCommonEventManager::Unsubscribe`: drops `instance_id`; the system
/// subscription ends with the last subscriber.
pub fn unsubscribe(event: &str, instance_id: &str) {
    let Some(event) = known_event(event) else {
        return;
    };
    if instance_id.is_empty() {
        return;
    }
    let need_system_unsubscribe = {
        let mut s = lock();
        let Some(set) = s.instances.get_mut(event) else {
            return;
        };
        set.remove(instance_id);
        if set.is_empty() {
            s.instances.remove(event);
            true
        } else {
            false
        }
    };
    if need_system_unsubscribe {
        unsubscribe_system(event);
    }
}

/// `KRRenderView::DispatchInitState`: resume marks the instance active,
/// pause / destroy inactive. Unknown instances are ignored.
pub fn set_active(instance_id: &str, active: bool) {
    let mut s = lock();
    if active {
        s.active.insert(instance_id.to_owned());
    } else {
        s.active.remove(instance_id);
    }
}

/// Whether `instance_id` is active (`KRRenderView::is_active_`).
pub fn is_active(instance_id: &str) -> bool {
    lock().active.contains(instance_id)
}

/// `SubscribeSystemEvent`. Main thread (called from the root view).
#[cfg(target_env = "ohos")]
fn subscribe_system(event: &'static str) -> bool {
    if lock().systems.contains_key(event) {
        return true;
    }
    let event_name = CString::new(event).expect("static event names contain no NUL");
    let mut events: [*const c_char; 1] = [event_name.as_ptr()];
    // SAFETY: NDK calls with valid arguments; `events` lives for the call.
    let (info, subscriber, ret) = unsafe {
        let info = OH_CommonEvent_CreateSubscribeInfo(events.as_mut_ptr(), 1);
        if info.is_null() {
            log(hilog::LOG_ERROR, &format!("create subscribe info failed: {event}"));
            return false;
        }
        let subscriber = OH_CommonEvent_CreateSubscriber(info, Some(on_system_common_event_received));
        if subscriber.is_null() {
            log(hilog::LOG_ERROR, &format!("create subscriber failed: {event}"));
            OH_CommonEvent_DestroySubscribeInfo(info);
            return false;
        }
        let ret = OH_CommonEvent_Subscribe(subscriber);
        (info, subscriber, ret)
    };
    if ret != CommonEvent_ErrCode_COMMONEVENT_ERR_OK {
        log(
            hilog::LOG_ERROR,
            &format!("subscribe failed, event={event}, ret={}", ret as i32),
        );
        // SAFETY: both handles were created above and are not subscribed.
        unsafe {
            OH_CommonEvent_DestroySubscriber(subscriber);
            OH_CommonEvent_DestroySubscribeInfo(info);
        }
        return false;
    }
    lock().systems.insert(
        event,
        SystemSubscriber {
            subscriber: subscriber as usize,
            info: info as usize,
        },
    );
    log(LOG_INFO, &format!("subscribe success, event={event}"));
    true
}

/// `UnsubscribeSystemEvent`. Main thread.
#[cfg(target_env = "ohos")]
fn unsubscribe_system(event: &'static str) {
    let Some(handles) = lock().systems.remove(event) else {
        return;
    };
    let subscriber = handles.subscriber as *mut c_void;
    let info = handles.info as *mut CommonEvent_SubscribeInfo;
    // SAFETY: live handles recorded by `subscribe_system`.
    let ret = unsafe {
        let ret = OH_CommonEvent_UnSubscribe(subscriber);
        OH_CommonEvent_DestroySubscriber(subscriber);
        OH_CommonEvent_DestroySubscribeInfo(info);
        ret
    };
    if ret != CommonEvent_ErrCode_COMMONEVENT_ERR_OK {
        log(
            hilog::LOG_ERROR,
            &format!("unsubscribe failed, event={event}, ret={}", ret as i32),
        );
    }
    log(LOG_INFO, &format!("unsubscribe finish, event={event}"));
}

/// `OnSystemCommonEventReceived`: runs on a system (FFRT worker) thread;
/// posts the dispatch to the main thread.
#[cfg(target_env = "ohos")]
extern "C" fn on_system_common_event_received(data: *const CommonEvent_RcvData) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` is a valid receive record for the callback.
    let event = unsafe { OH_CommonEvent_GetEventFromRcvData(data) };
    if event.is_null() {
        return;
    }
    // SAFETY: the event name is a NUL-terminated string valid for the call.
    let event = unsafe { CStr::from_ptr(event) }.to_string_lossy().into_owned();
    let Some(event) = known_event(&event) else {
        log(LOG_INFO, &format!("ignore unregistered common event: {event}"));
        return;
    };
    // `KRMainThread::RunOnMainThread`: the common event thread is neither
    // the main thread nor a kuikly worker thread.
    kr_thread::main_thread::run_on_main_thread(Box::new(move || dispatch(event)), 0);
}

/// Host stand-in: there is no `OH_CommonEvent_*` outside libkuikly.so.
#[cfg(not(target_env = "ohos"))]
fn subscribe_system(_event: &'static str) -> bool {
    false
}

/// Host stand-in (see [`subscribe_system`]).
#[cfg(not(target_env = "ohos"))]
fn unsubscribe_system(_event: &'static str) {}

/// `DispatchEventToInstances`: hands the event to every registered instance
/// that is active, through its render core (main thread).
pub fn dispatch(event: &'static str) {
    let instance_ids: Vec<String> = lock()
        .instances
        .get(event)
        .map(|set| set.iter().cloned().collect())
        .unwrap_or_default();
    let mut dispatched = 0;
    for instance_id in &instance_ids {
        let Some(core) = core_for(instance_id) else {
            // The instance is not created yet or already destroyed.
            continue;
        };
        if !is_active(instance_id) {
            log(
                LOG_INFO,
                &format!("skip {event}, instance is not active, instance={instance_id}"),
            );
            continue;
        }
        core.for_each_render_view(&mut |view| view.on_status_bar_clicked());
        dispatched += 1;
    }
    log(LOG_INFO, &format!(
        "dispatch event={event}, registered={}, dispatched={dispatched}",
        instance_ids.len()
    ));
}

/// Test hook: forgets every registration (the registry is a process
/// singleton). Never touches the system subscription.
#[cfg(test)]
pub(crate) fn reset_for_test() {
    let mut s = lock();
    s.instances.clear();
    s.active.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_round_trip() {
        assert_eq!(known_event(COMMON_EVENT_CLICK_STATUSBAR), Some(COMMON_EVENT_CLICK_STATUSBAR));
        assert_eq!(known_event("usual.event.OTHER"), None);
    }

    #[test]
    fn instances_register_per_event_and_empty_ids_are_ignored() {
        reset_for_test();
        lock().systems.clear();
        subscribe(COMMON_EVENT_CLICK_STATUSBAR, "");
        assert!(lock().instances.is_empty());

        subscribe(COMMON_EVENT_CLICK_STATUSBAR, "page-a");
        subscribe(COMMON_EVENT_CLICK_STATUSBAR, "page-b");
        subscribe(COMMON_EVENT_CLICK_STATUSBAR, "page-a");
        subscribe("usual.event.UNKNOWN", "page-c");
        {
            let s = lock();
            assert_eq!(s.instances.len(), 1);
            assert_eq!(
                s.instances.get(COMMON_EVENT_CLICK_STATUSBAR).map(|set| set.len()),
                Some(2)
            );
        }

        unsubscribe(COMMON_EVENT_CLICK_STATUSBAR, "page-a");
        unsubscribe(COMMON_EVENT_CLICK_STATUSBAR, "page-a");  // not registered any more
        unsubscribe(COMMON_EVENT_CLICK_STATUSBAR, "");
        {
            let s = lock();
            assert_eq!(
                s.instances.get(COMMON_EVENT_CLICK_STATUSBAR).map(|set| set.len()),
                Some(1)
            );
        }

        unsubscribe(COMMON_EVENT_CLICK_STATUSBAR, "page-b");
        assert!(lock().instances.is_empty());
        assert!(lock().systems.is_empty(), "no system subscription was started on the host");
    }

    #[test]
    fn active_flag_follows_resume_and_pause() {
        reset_for_test();
        assert!(!is_active("page-a"));
        set_active("page-a", true);
        assert!(is_active("page-a"));
        set_active("page-a", false);
        assert!(!is_active("page-a"));
    }
}
