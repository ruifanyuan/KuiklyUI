//! `expand/modules/file/KRFileModule.{h,cpp}`: writes profiler reports
//! under `filesDir/KuiklyProfiler/`.

use std::io::Write;
use std::path::PathBuf;

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_json::Json;

use crate::base::{map, utf16, ModuleBase};

pub const NAME: &str = "KRFileModule";
const METHOD_WRITE_FILE: &str = "writeFile";
const METHOD_APPEND_FILE: &str = "appendFile";
const METHOD_GET_FILES_DIR: &str = "getFilesDir";

/// `GetProfilerDir`: `filesDir/KuiklyProfiler`, created when missing.
pub fn profiler_dir(files_dir: &str) -> Option<PathBuf> {
    if files_dir.is_empty() {
        return None;
    }
    let dir = PathBuf::from(files_dir).join("KuiklyProfiler");
    // The C++ version ignored mkdir errors as well.
    let _ = std::fs::create_dir(&dir);
    Some(dir)
}

fn result(key: &str, value: &str) -> Json {
    map(vec![(key, utf16(value))])
}

/// `writeFile`: `{"filename", "content"}` -> callback `{path}` / `{error}`.
pub fn write_file(
    dir: Option<PathBuf>,
    filename: &str,
    content: &str,
    callback: Option<RenderCallback>,
) {
    let (filename, content) = (filename.to_owned(), content.to_owned());
    let Some((dir, callback)) = prepare(dir, &filename, &content, callback) else {
        return;
    };
    std::thread::spawn(move || {
        let path = dir.join(filename);
        let outcome = match std::fs::File::create(&path) {
            Ok(mut f) => f
                .write_all(content.as_bytes())
                .map(|_| path)
                .map_err(|_| ()),
            Err(_) => Err(()),
        };
        report(&callback, outcome);
    });
}

/// `appendFile`: like [`write_file`] but appends `content` plus a newline.
pub fn append_file(
    dir: Option<PathBuf>,
    filename: &str,
    content: &str,
    callback: Option<RenderCallback>,
) {
    let (filename, content) = (filename.to_owned(), content.to_owned());
    let Some((dir, callback)) = prepare(dir, &filename, &content, callback) else {
        return;
    };
    std::thread::spawn(move || {
        let path = dir.join(filename);
        let outcome = (|| -> Result<PathBuf, ()> {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&path)
                .map_err(|_| ())?;
            f.write_all(content.as_bytes()).map_err(|_| ())?;
            f.write_all(b"\n").map_err(|_| ())?;
            Ok(path)
        })();
        report(&callback, outcome);
    });
}

type Prepared = (PathBuf, Option<RenderCallback>);

fn prepare(
    dir: Option<PathBuf>,
    filename: &str,
    content: &str,
    callback: Option<RenderCallback>,
) -> Option<Prepared> {
    if filename.is_empty() || content.is_empty() {
        if let Some(callback) = callback {
            callback(result("error", "missing filename or content"));
        }
        return None;
    }
    let Some(dir) = dir else {
        if let Some(callback) = callback {
            callback(result("error", "context unavailable"));
        }
        return None;
    };
    Some((dir, callback))
}

fn report(callback: &Option<RenderCallback>, outcome: Result<PathBuf, ()>) {
    let Some(callback) = callback else {
        return;
    };
    match outcome {
        Ok(path) => callback(result("path", &path.to_string_lossy())),
        Err(()) => callback(result("error", "fopen failed")),
    }
}

#[derive(Default)]
pub struct FileModule {
    base: ModuleBase,
}

impl FileModule {
    fn dir(&self) -> Option<PathBuf> {
        profiler_dir(&self.base.files_dir())
    }

    fn file_args(params: Arg<'_>) -> (String, String) {
        let obj = Json::parse(&value::to_string(params)).unwrap_or_else(|_| Json::object());
        let get = |key: &str| {
            obj.as_ref()
                .get(key)
                .map(|v| v.to_string_lossy())
                .unwrap_or_default()
        };
        (get("filename"), get("content"))
    }
}

impl Module for FileModule {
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
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        match method {
            METHOD_WRITE_FILE => {
                let (filename, content) = Self::file_args(params);
                write_file(self.dir(), &filename, &content, callback);
            }
            METHOD_APPEND_FILE => {
                let (filename, content) = Self::file_args(params);
                append_file(self.dir(), &filename, &content, callback);
            }
            METHOD_GET_FILES_DIR => {
                let Some(callback) = callback else {
                    return Some(Json::null());
                };
                match self.dir() {
                    Some(dir) => callback(result("path", &dir.to_string_lossy())),
                    None => callback(result("error", "context unavailable")),
                }
            }
            _ => {}
        }
        Some(Json::null())
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    #[test]
    fn write_and_append_report_the_path_or_an_error() {
        let dir = std::env::temp_dir().join(format!("kr_file_module_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = Some(dir);

        let (tx, rx) = mpsc::channel();
        let cb: RenderCallback = Arc::new(move |v: Json| tx.send(v).unwrap());
        write_file(dir.clone(), "a.json", "{\"a\":1}", Some(cb));
        let path = rx
            .recv()
            .unwrap()
            .as_ref()
            .get("path")
            .unwrap()
            .to_string_lossy();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}");

        let (tx, rx) = mpsc::channel();
        append_file(
            dir.clone(),
            "a.json",
            "{}",
            Some(Arc::new(move |v: Json| tx.send(v).unwrap())),
        );
        rx.recv().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}{}\n");

        let (tx, rx) = mpsc::channel();
        write_file(
            dir,
            "",
            "x",
            Some(Arc::new(move |v: Json| tx.send(v).unwrap())),
        );
        let err = rx.recv().unwrap();
        assert!(err.as_ref().get("error").is_some());
        let _ = std::fs::remove_dir_all(std::path::Path::new(&path).parent().unwrap());
    }
}
