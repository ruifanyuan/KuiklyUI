//! Registration entry points called by the Rust napi `Init` and the page
//! root before the first render.

use std::sync::OnceLock;

/// Registers every built-in module and installs the kr-perf platform
/// services (idempotent). Called once from napi `Init` before any page
/// exists.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]  // only the OHOS napi Init calls it
pub(crate) fn init() {
    super::external::init();
    super::perf::init();
    kr_modules::register_all();
}

/// Registers the built-in Rust views (`"KRView"` and the forwarders) in
/// `kr_core::view_registry`. Called before the first page root renders;
/// explicit instead of `#[ctor]` so registration order is visible.
pub fn views_init() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(kr_views::register_builtin_views);
}

