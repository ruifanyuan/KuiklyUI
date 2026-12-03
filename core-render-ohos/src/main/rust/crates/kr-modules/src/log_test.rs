//! `expand/modules/log/KRLogTestModule.{h,cpp}`: a `test` method returning
//! a nested value used by the log / value round-trip demos.

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::Arg;
use kr_json::Json;

use crate::base::{utf16, ModuleBase};

pub const NAME: &str = "KRLogTestModule";

#[derive(Default)]
pub struct LogTestModule {
    base: ModuleBase,
}

/// The `test` result: nested objects, arrays, strings, numbers, booleans.
#[allow(clippy::approx_constant)] // 3.14159 is the value the C++ module sends
pub fn test_value() -> Json {
    let level3 = Json::object();
    let mut level3 = level3;
    level3.object_put("level3", &utf16("deep nested"));

    let deep = crate::base::map(vec![
        ("key1", utf16("value1")),
        ("key2", utf16("value2")),
        ("deep", level3),
    ]);

    let mut int_array = Json::array();
    for v in [1, 2, 3] {
        int_array.array_append(&Json::int(v));
    }
    let mut str_array = Json::array();
    for s in ["a", "b", "c"] {
        str_array.array_append(&utf16(s));
    }
    let inner_obj = crate::base::map(vec![("innerKey", utf16("innerValue"))]);
    let mut mixed_array = Json::array();
    mixed_array.array_append(&Json::int(1));
    mixed_array.array_append(&utf16("str"));
    mixed_array.array_append(&Json::bool_(true));
    mixed_array.array_append(&inner_obj);

    crate::base::map(vec![
        ("nested", deep),
        ("string", utf16("Chinese test \u{1f389}")),
        ("int", Json::int(100)),
        ("float", Json::double(3.14159)),
        ("negative", Json::int(-50)),
        ("boolTrue", Json::bool_(true)),
        ("boolFalse", Json::bool_(false)),
        ("intArray", int_array),
        ("strArray", str_array),
        ("mixedArray", mixed_array),
        ("emptyObj", Json::object()),
        ("emptyArr", Json::array()),
        ("emptyStr", utf16("")),
        ("zero", Json::int(0)),
        ("largeNum", Json::int(9_999_999_999)),
    ])
}

impl Module for LogTestModule {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root_view(root, instance_id);
    }
    fn set_module_name(&self, name: &str) {
        self.base.set_module_name(name);
    }
    fn call_method(
        &self,
        _sync: bool,
        method: &str,
        _params: Arg<'_>,
        _callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        if method == "test" {
            return Some(test_value());
        }
        None
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_value_has_every_cxx_key() {
        let v = test_value();
        let text = v.dump();
        for key in [
            "nested",
            "string",
            "int",
            "float",
            "negative",
            "boolTrue",
            "boolFalse",
            "intArray",
            "strArray",
            "mixedArray",
            "emptyObj",
            "emptyArr",
            "emptyStr",
            "zero",
            "largeNum",
        ] {
            assert!(v.as_ref().get(key).is_some(), "{key} missing");
        }
        assert!(text.contains("9999999999"));
        assert_eq!(v.as_ref().get("int").unwrap().to_int(0), 100);
        assert_eq!(v.as_ref().get("intArray").unwrap().size(), 3);
        assert_eq!(v.as_ref().get("mixedArray").unwrap().size(), 4);
    }
}
