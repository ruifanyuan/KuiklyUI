//! `expand/modules/codec/KRCodecModule.{h,cpp}`; the algorithms live in
//! `kr-codec` (Phase 1).

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_json::Json;

use crate::base::utf16;

pub const NAME: &str = "KRCodecModule";

/// Every method takes the params' string form and returns a UTF-16 string.
pub fn call(method: &str, params: &str) -> Json {
    let bytes = params.as_bytes();
    let result = match method {
        "urlEncode" => kr_codec::url::encode_url_component(bytes),
        "urlDecode" => lossy(kr_codec::url::decode_url_component(bytes)),
        "base64Encode" => kr_codec::base64::base64_encode(bytes),
        "base64Decode" => lossy(kr_codec::base64::base64_decode(bytes)),
        "md5" => kr_codec::md5::md5(bytes),
        "md5With32" => kr_codec::md5::md5_with_32(bytes),
        "sha256" => kr_codec::sha256::sha256(bytes),
        _ => return utf16(""),
    };
    utf16(&result)
}

fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

pub struct CodecModule;

impl Module for CodecModule {
    fn set_root_view(&self, _root: RootPtr, _instance_id: &str) {}
    fn set_module_name(&self, _name: &str) {}
    fn call_method(
        &self,
        _sync: bool,
        method: &str,
        params: Arg<'_>,
        _callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        Some(call(method, &value::to_string(params)))
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: Json) -> String {
        v.as_ref().to_string_lossy()
    }

    #[test]
    fn codec_methods_match_the_cpp_results() {
        assert_eq!(s(call("urlEncode", "a b&c")), "a%20b%26c");
        assert_eq!(s(call("urlDecode", "a%20b%26c")), "a b&c");
        assert_eq!(s(call("base64Encode", "hello")), "aGVsbG8=");
        assert_eq!(s(call("base64Decode", "aGVsbG8=")), "hello");
        assert_eq!(s(call("md5", "abc")), "3cd24fb0d6963f7d");
        assert_eq!(
            s(call("md5With32", "abc")),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            s(call("sha256", "abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(s(call("nope", "abc")), "");
        assert!(matches!(
            call("urlEncode", "x").as_ref().ty(),
            kr_json::JsonType::Utf16String
        ));
    }

    #[test]
    fn module_routes_by_method_name() {
        let module = CodecModule;
        let params = Json::string("abc");
        let out = module
            .call_method(true, "md5", Some(params.as_ref()), None, false)
            .unwrap();
        assert_eq!(s(out), "3cd24fb0d6963f7d");
    }
}
