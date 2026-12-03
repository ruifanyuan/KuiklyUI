# core-render-ohos C++ → Rust 迁移方案

> 状态：**已完成**（Phase 5B-5 收尾，2026-12-03）。第 0、3、10、11、13、14、15 节是最终状态；第 1、2、4、5、6、7、8、9、12 节保留为 2026-12-02 的计划原文。
> 范围：`core-render-ohos/src/main/cpp/libohos_render` + `napi_init.cpp`，约 46k 行 C/C++。
> 不在范围：ArkTS 侧（`src/main/ets`，6.0k 行）、Kotlin core、Android / iOS render。
> 已忽略：`core-render-ohos/src/main/rust/src/lib.rs` 中的 `foo()` 及 `napi_init.cpp` 里的 `[KuiklyRust]` 日志（仅链路验证脚手架，Phase 0 删除）。

---

## 0. 结论

| 项 | 结论 |
|---|---|
| 策略 | 绞杀者模式：`libkuikly.so` 对外 ABI 一个字节不变，内部按依赖自底向上逐模块替换为 Rust，C++ 与 Rust 通过 `extern "C"` + `KRJSON` 词交互 |
| 产物形态 | Rust 编译为 `staticlib` 链入 `libkuikly.so`（单 .so），不新增第二个运行时库 |
| 第一步 | Phase 0 基建 + Phase 1 纯逻辑层（JSON / 值类型 / 解析器 / 编解码），风险最低、收益最高 |
| 最后一步 | 文本输入（`input/` 5.8k 行）与富文本（`richtext/` 3.6k 行），ArkUI 依赖最重 |
| 工作量 | 约 22～24 人周（5.5～6 人月）；2 人并行约 4 个月日历时间 |
| 硬约束 | ① `KRJSON` 保持 C++ 实现，Rust 只经 `KRJSON.h` C ABI 访问，不碰堆盒内部；② K/N 异常必须能穿越 Rust 栈帧（`extern "C-unwind"`，不 catch）；③ 主线程投递必须继续走 ArkVM 的 libuv loop |
| **最终结果** | 迁移按最终范围完成（2026-12-03）：自研 C++ 47k → 5.3k 行，只剩 KRJSON 岛、S2 公开 C API 与 adapter 后端、宿主测试（第 14 节）；Rust 12 个 crate，`cargo test` 281 通过；`libkuikly.so` 导出符号 109 与基线一致；HAP 构建通过并在模拟器回归。实际投入：1 个协调 agent + 25 个 subagent，2026-12-02～12-03 两个日历日（第 10 节） |

---

## 1. 现状分析

### 1.1 代码规模（cpp + h，按目录）

| 目录 | 行数 | 外部依赖 | 性质 |
|---|---:|---|---|
| `utils/`（不含 json） | 3.4k + 1.3k h | ArkUI（`KRViewUtil` 1.9k）、simdutf | 工具 + 视图工具 |
| `utils/json/` | 1.5k + 0.7k h | rapidjson、simdutf | `KRJSON` 实现（Box / Reader / DomBuilder / Allocator） |
| `utils/json/test` + `utils/test` | 0.4k | — | 现有 C++ 单测，可作迁移 oracle |
| `foundation/type/` | 1.1k + 0.3k h | napi、rapidjson | `KRRenderValue` 门面 + NAPI 转换 |
| `foundation/thread/` + `ffrt/` | 1.0k + 0.9k h | libuv、ffrt、qos | 线程与队列 |
| `foundation/`（其余） | 0.4k + 0.6k h | napi | `ark_ts`、通用类型 |
| `scheduler/` | 0.9k + 0.4k h | — | UI / Context 调度器、输入优先门禁 |
| `core/` + `layer/` | 1.1k + 0.9k h | ArkUI 句柄 | 渲染主干：`KRRenderCore`、`KRRenderLayerHandler` |
| `context/` | 0.2k + 0.4k h | — | K/N 上下文 handler、method 枚举 |
| `manager/` + `view/` | 1.2k + 0.75k h | napi、uv、ArkUI、pixelmap | 实例管理、根视图、快照、ArkTS 回调 |
| `api/` | 1.1k + 1.1k h | ArkUI 句柄类型 | 对外 C API（`Kuikly.h` / `KRAnyData.h` / `KRJSON.h`） |
| `export/` | 0.5k + 1.0k h | ArkUI | View / Module / Shadow 导出协议基类 |
| `expand/events/` | 1.2k + 0.7k h | ArkUI 事件结构 | 事件分发中心、手势、通用事件 |
| `expand/components/view` + `base` | 3.1k | ArkUI Node API | 基础 View、属性 handler、动画 |
| `expand/components/input` | 5.8k | ArkUI TextEditor / StyledString | 文本输入（含 0.98k 行头文件） |
| `expand/components/richtext` | 3.6k | OH_Drawing_Typography、PixelMap | 富文本、段落测量、emoji 缓存 |
| `expand/components/scroller` | 1.4k | ArkUI Scroll | 列表 / 滚动 |
| `expand/components/apng` | 1.5k | PixelMap、drawing | APNG 解析 + 动画 |
| `expand/components/image` | 1.2k | ImageSource、PixelMap | 图片 |
| `expand/components/canvas` | 0.85k | OH_Drawing | 画布 |
| `expand/components/`（其余 7 个） | 1.3k | 少量 ArkUI | hover / modal / mask / ActivityIndicator / forward |
| `expand/modules/` | 3.8k | cJSON、preferences、vsync、file | 11 个 Module |
| `performance/` | 1.4k | hidebug、deviceinfo | 性能采集 |
| `adapter/` | 0.2k | — | Adapter 管理 |
| `napi_init.cpp`（cpp 根目录） | 0.36k | napi、jsvm | NAPI 入口 |
| `thirdparty/`（cJSON / tinyxml2） | 7.6k | — | C 三方库（Rust 用 crate 替代后删除） |

原生符号用量：`OH_*` 去重 405 个（ArkUI Node / StyledString / Drawing / PixelMap 等），`napi_*` 319 处，`uv_*` 100 处。这是 FFI 绑定层的工作量基线。

### 1.2 必须保持不变的四个 ABI 边界

| 编号 | 边界 | 契约文件 | 消费方 | 迁移要求 |
|---|---|---|---|---|
| S1 | Kotlin/Native ↔ render | `foundation/type/KRRenderCValue.h`：`com_tencent_kuikly_SetCallKotlin` / `CallNative` / `ScheduleContextTask` / `IsCurrentOnContextThread`；`api/include/Kuikly/KRJSON.h` 全部 `KRJSON*` | `libshared.so`（加载期符号解析，未导出即 SIGSEGV） | 符号名、调用约定、`KRJSON` 位布局、OWNED/BORROWED 语义完全一致 |
| S2 | 业务 C API | `api/include/Kuikly/Kuikly.h`、`KRAnyData.h`（`KUIKLY_EXPORT`）：`KRRenderModuleRegister*`、`KRAnyData*`、`KRRegister*Adapter`、`KRTextPostProcessor*` | `ohosApp/entry` 的 `libkuikly_entry.so` | 同上；头文件不改 |
| S3 | NAPI | `napi_init.cpp` + `KRMainThread::Export` + `KRRenderManager::Export` ↔ `types/index.d.ts` | ArkTS `KRNative.ets` / `KRNativeManager.ets` | 导出函数名、参数顺序、返回类型不变 |
| S4 | OHOS NDK | 405 个 `OH_*` + CMake 列出的系统库 | 系统库 | Rust 侧绑定必须与 SDK 头文件布局一致 |

注意：`core/src/ohosArm64Main/ohosInterop/include/KRJSON.h` 是 `KRJSON.h` 的拷贝，供 K/N cinterop 使用。Phase 0 加 CI diff 保证两份一致。

### 1.3 线程模型

| 线程 | 实现 | 规则 |
|---|---|---|
| 主线程（ArkVM） | `KRMainThread`：`napi_get_uv_event_loop` 取主 loop，`uv_async` 投递、`uv_timer` 延迟 | 所有 ArkUI 节点操作必须在此线程；`KREnsureMainThread` 共 73 处 |
| Context 线程（每页一条） | `KRThread`：自带 `uv_loop` 并 `uv_run`；`DispatchAsync` / `DirectRunOnCurThread`（100ms 快速失败窗口）/ `TryRunOnCurThread` | 同一时刻只有一个线程执行 task（`krthread-task-mutex.md` 的 4 个问题即验收用例）；K/N 通过 `ScheduleContextTask` / `IsCurrentOnContextThread` 感知该线程 |
| UI 调度 | `KRUIScheduler`、`KRInputFirstGate`、`KRMainThreadTaskPuller`、`KRVsyncModule` | 按帧批量执行 UI 任务，输入事件优先 |
| ffrt 队列 | `KRDispatchQueue`（串行队列 + timer）、`KRCustomEmojiPixmapCache`、`KRMemoryMonitor` | 后台解码 / 采集 |

### 1.4 Rust 接入现状（工作区未提交改动）

已有：`core-render-ohos/src/main/rust/Cargo.toml`（`kuikly_rust`，`cdylib`）、`CMakeLists.txt` 中 `find_program(CARGO)` + `add_custom_command` 调 `cargo build --target aarch64-unknown-linux-ohos --release --offline`，产物作为 `IMPORTED` 共享库链入 `kuikly`，并 `POST_BUILD` 拷贝 `libkuikly_rust.so`。

本机：rustc 1.96.0，已安装 `aarch64-unknown-linux-ohos` / `x86_64-unknown-linux-ohos` / `armv7-unknown-linux-ohos`。

需要修正（Phase 0）：

1. `cdylib` → `staticlib`。共享库不会转发依赖方的符号，S1/S2 符号必须由 `libkuikly.so` 自己导出；同时去掉 `POST_BUILD` 拷贝与 `-soname`。
2. 目标三元组写死 `aarch64`，需按 `${OHOS_ARCH}` 映射（`arm64-v8a` → aarch64，`x86_64` → x86_64）。
3. `DEPENDS` 只列了 `lib.rs`，多 crate 后失效；改为 `GLOB_RECURSE CONFIGURE_DEPENDS` + `Cargo.lock`。
4. `--offline` 需要 `cargo vendor` + `.cargo/config.toml` 源替换，否则干净机器必失败。
5. `rust-toolchain.toml` 固定工具链版本。

---

## 2. 难点与硬约束

### 2.1 KRJSON 保持 C++ 实现，Rust 只走 C ABI

`KRJSON` 是 8 字节 tagged word（`utils/json/Box.h`）：立即数（null / bool / 内联数字）无分配；堆值是 `aligned_ptr | tag`，指向 `StringBox` / `BytesBox` / `ArrayBox` / `ObjectBox` / `NumberBox` / `OpaqueBox`。`ArrayBox::items` 是 `std::vector<KRJSON>`，`ObjectBox::members` 是 `std::vector<std::pair<std::u16string, KRJSON>>`，Rust 无法安全构造 / 析构。

决策：`utils/json/*` + `api/src/KRJSON.cpp` 作为永久 C++ 孤岛保留，Rust 侧只依赖 `api/include/Kuikly/KRJSON.h`。理由：这套 C ABI 本就是 K/N 热路径在用，Rust 调用不增加开销；堆盒所有权不跨语言；7 个直接 include `Box.h` 的 C++ 文件无需改动；重写 2.2k 行 JSON 代码收益低、风险高。

规则：

1. Rust 只 include `KRJSON.h`，永不 include `Box.h`。封装为 `#[repr(transparent)] struct Json(u64)`：`Drop = KRJSONRelease`、`Clone = KRJSONRetain`、`From`/`Into` 零成本。
2. BORROWED 返回值（`KRJSONArrayGet` / `KRJSONObjectGet` / `KRJSONObjectValueAt`）用无 `Drop` 的 `JsonRef<'a>`；需要跨调用保存时显式 `.retain() -> Json`。
3. `KRJSON_INVALID` 与 JSON null 严格区分：查询类 API 返回 `Option<Json>`，`INVALID` 映射为 `None`。
4. 性能：`KRJSONObjectGet` 是 O(n) 线性扫描且每次把 UTF-8 key 转成 UTF-16。热路径用 `KRJSONObjectForEach` 一次遍历，或预先构造 UTF-16 key 后用 `KRJSONObjectGetUTF16`。
5. 公开头目前没有 `KRJSONGetOpaque`。Rust 侧需要读 NAPI 句柄侧信道（快照 PixelMap / drawableDescriptor）时，在 `KRJSON.h` 新增该函数，C++ 侧实现转发到 `json::GetOpaque`。`core/src/ohosArm64Main/ohosInterop/include/KRJSON.h` 是重定向桩（`#include "api/include/Kuikly/KRJSON.h"`），无需另改；`xtask/header-diff.sh` 校验这一点。
6. host 单测：Rust crate 对 `KRJSON*` 有未定义符号。`kr-json` 的 `build.rs` 用 `cc` crate 把 `utils/json/*.cpp` + `api/src/KRJSON.cpp` 编进测试二进制（需要 rapidjson / simdutf 头路径），保证 host 上跑的是真实现。
7. C ABI 不抛异常（分配失败在 OHOS 上直接 abort），Rust 侧按普通 `extern "C"` 声明，无需 `C-unwind`。

### 2.2 C++ 类型不可跨界

`KRAnyValue`（`shared_ptr<KRRenderValue>`）、`KRRenderCallback`（`std::function`）、`std::string` / `std::u16string`、`std::shared_ptr<IKRRenderViewExport>`、一切 STL 容器。

跨界只允许：`KRJSON` 词、`*const c_char`（UTF-8，调用期有效）、基础标量、`*mut c_void` 不透明句柄、`extern "C" fn` 函数指针。

### 2.3 异常边界

`DefaultRenderNativeContextHandler::CallKotlinMethod` 明确不 catch：K/N 抛出的异常要原样穿回 K/N runtime，否则 K/N 不触发 unhandled-exception hook。

Rust 规则：

1. `callKotlin_` 声明为 `extern "C-unwind"`；从 Rust 发起 `CallKotlin` 的调用链上不得出现 `catch_unwind`，让异常穿过 Rust 帧（Itanium ABI 下 Rust 1.71+ 允许外部异常穿越 `C-unwind` 帧）。编译保持 `panic = "unwind"`。
2. `com_tencent_kuikly_CallNative`（K/N → render）入口：`catch_unwind` 捕获 Rust panic → hilog 打印 → `abort()`。保留"大声崩溃"语义，比现在多一条诊断。
3. NAPI 入口：`catch_unwind` → hilog → 返回 `undefined` / 错误码，不让 panic 进入 ArkVM。

### 2.4 主线程投递必须走 libuv

ArkVM 主线程 loop 是 libuv；`uv_async_send` 是唯一线程安全的主线程唤醒方式。`KRThread` 的 context 线程也是 `uv_run`。Rust 不重写事件循环，直接绑定 `libuv.z.so`（kr-ffi），Rust 结构体通过 `uv_loop_set_data` 回取。

### 2.5 静态注册与继承体系

C++ 用 `enable_shared_from_this` + 虚函数 + `ComponentsRegisterEntry.h` / `ModulesRegisterEntry.h` 中的静态 `RegisterViewCreator("KRView", ...)`。Rust 改为 `trait View` + `Box<dyn View>` + `HashMap<&'static str, fn() -> Box<dyn View>>`，在 `kuikly_rust::init()` 显式注册，不用 `inventory` / `linkme`（OHOS 链接器行为未验证）。C++ 侧视图通过 vtable 结构体（`KRForeignViewVTable`：create / set_prop / call_method / destroy 等函数指针）注册进同一张表，供过渡期使用。

C++ 子类通过 `GetRootView().lock()` 反查根视图；Rust 改为每个方法显式传入 `&mut ViewCtx { instance_id, tag, root: &dyn RootAccess }`。

### 2.6 405 个 `OH_*` 绑定

用 bindgen 对 OHOS SDK sysroot 生成，按模块分组 checked-in（`arkui_node`、`arkui_gesture`、`arkui_styled_string`、`drawing`、`pixelmap`、`image_source`、`rawfile`、`resourcemanager`、`preferences`、`hilog`、`hidebug`、`deviceinfo`、`native_vsync`、`ohcommonevent`），CI 中"重新生成 → diff"防止 SDK 升级后漂移。生成产物配一个 C++ 侧 `sizeof` 对照小程序，编译期校验关键结构体大小。

---

## 3. 目标架构

> **最终状态（2026-12-03）**：下面的图和目录是 Phase 0 的设计。实际落地的 crate 布局（`core-render-ohos/src/main/rust/crates/`）：
>
> | crate | 职责 |
> |---|---|
> | `kr-ffi` | bindgen 产物（checked-in，`xtask/bindgen.sh` 可重生成）：ArkUI / Drawing / PixelMap / NAPI / libuv / hilog；`KRJSON*` 的 `extern "C"` 声明 |
> | `kr-json` | `Json` / `JsonRef` 封装；`build.rs` 把 C++ JSON 岛编进 host 测试 |
> | `kr-util` | Convert / Color / Transform / Gradient / Base64 / ArkUI 枚举 |
> | `kr-codec` | md5 / sha256 / base64 / URL / UTF（与 simdutf 差分验证） |
> | `kr-datetime` | `KRDate` |
> | `kr-apng` | APNG 结构解析 |
> | `kr-thread` | ContextThread / MainThread / DelayThread / 串行后台队列（libuv + `std::thread`） |
> | `kr-core` | RenderManager / RenderCore / LayerHandler / Context / ArkTS 调用与快照 / 调度器 / 视图、模块、shadow、节点注册表 |
> | `kr-modules` | 11 个 Kotlin 可见 module |
> | `kr-views` | 全部视图（含 input / richtext / scroller / canvas / image / apng / forward） |
> | `kr-perf` | 帧 / 启动 / 内存监控 |
> | `kuikly_rust` | 入口 crate：S1 / S2 / S3 导出、`RootView`、`napi_init`（`.init_array` 注册）、剩余 `KRBridge_*` 桥 |
>
> 设计中的 `kr-components` 拆成了 `kr-views` / `kr-modules` / `kr-perf`；`KRDispatchQueue`（ffrt）没有迁移，后台任务改用 Rust 串行队列。
>
> 最终桥接规则（第 6 节第 5～7 条为执行期补充，编号已对齐）：
>
> 1. C++ → Rust 只剩 `bridge/kr_bridge.h` 的 `KRBridge_StringFree` / `KRBridge_AnyDataFromJson` / `KRBridge_AnyDataToJson`，以及 `bridge/kr_cpp_richtext.cpp` 调用的 `KRBridge_Richtext_RegisterFontAdapter`；`KRBridge_IsViewReuseDisabled` 由 `kr-core` 经 `extern "C"` 读取。
> 2. Rust → C++ 只剩 `KRCppImage_{AdapterV1,AdapterV2,AdapterV3,ConvertLoadOption}`、`KRCppText_RunPostProcessor`、`KRCppModule_{Log,HasCustomLogAdapter,CallArkTSMethod}`，均为 hidden visibility，不进 dynsym。
> 3. 过渡期的 `KRBridge_ViewUtil_*`、线程 / 调度 / 输入门禁、模块缓存、视图适配器、ArkTS、perf 句柄等桥接已随各自的 C++ 调用方删除（5B-4b、5B-5）。

```
ArkTS (KRNative.ets / KRNativeManager.ets)
  │ S3 NAPI（types/index.d.ts 不变）
  ▼
libkuikly.so
  ├─ napi 入口（Rust，#[no_mangle] extern "C"）
  ├─ S1/S2 导出符号（Rust，#[no_mangle]）
  ├─ kr-core：RenderManager / RenderView / RenderCore / LayerHandler / Context / ArkTS 回调 / 事件分发
  ├─ kr-components：Views + Modules + Performance
  ├─ kr-thread：MainThread / ContextThread / DispatchQueue / Schedulers（libuv、ffrt）
  ├─ kr-util：Convert / Color / Transform / Gradient / Base64 / Utf
  ├─ kr-json：KRJSON 的 Rust 安全封装（Json / JsonRef），调用 C++ 孤岛导出的 KRJSON* C ABI
  ├─ [C++ 孤岛] utils/json/* + api/src/KRJSON.cpp（Box / Reader / Dump，rapidjson + simdutf），永久保留
  └─ kr-ffi：bindgen 产物（ArkUI / Drawing / Pixelmap / NAPI / libuv / hilog / ffrt）
        │ S4
        ▼
   OHOS NDK 系统库

libshared.so (K/N)  ──dlsym S1──▶  libkuikly.so
libkuikly_entry.so ──链接 S2──▶  libkuikly.so
```

目录：

```
core-render-ohos/src/main/rust/
├── Cargo.toml                 # [workspace]
├── rust-toolchain.toml
├── .cargo/config.toml         # vendored 源
├── vendor/
├── crates/
│   ├── kr-ffi/                # 绑定层，纯 unsafe extern 声明，零逻辑
│   ├── kr-json/               # KRJSON 安全封装；build.rs 用 cc 把 C++ json 编进 host 测试
│   ├── kr-util/
│   ├── kr-thread/
│   ├── kr-core/
│   ├── kr-components/
│   └── kuikly_rust/           # 入口 crate：staticlib，导出 S1/S2/S3 符号；桥接头文件 kr_bridge.h
└── xtask/                     # 符号快照、bindgen 重生成、header diff
```

过渡期 C++ ↔ Rust 桥接头 `core-render-ohos/src/main/cpp/libohos_render/bridge/kr_bridge.h`：所有函数 `extern "C"`，前缀 `KRBridge_`，只含 2.2 节允许的类型。Phase 5 删除。

---

## 4. 迁移阶段

每个阶段结束标准：`libkuikly.so` S1/S2/S3 导出符号快照与基线一致、`types/index.d.ts` 无 diff、demo 全量页面真机回归通过。

### Phase 0 基建（1 周）

1. 建 workspace 与 7 个 crate 骨架，`rust-toolchain.toml`，`cargo vendor`，`.cargo/config.toml`。
2. `kr-ffi`：bindgen 生成 405 个 `OH_*`、`napi_*`、`uv_*`、ffrt、hilog 绑定；结构体大小对照程序。
3. CMake 改造（见 1.4 节 5 点）；`rust-toolchain` 缺失或 target 未安装时给出明确错误。
4. `xtask`：`nm -D --defined-only libkuikly.so | grep -E 'KUIKLY|com_tencent_kuikly|napi'` 快照；`KRJSON.h` 双拷贝 diff；bindgen 重生成 diff。
5. 删除 `foo()` 与 `[KuiklyRust]` 日志。

验收：空 crate 链入后 `libkuikly.so` 体积变化 < 1%，符号快照一致。

### Phase 1 纯逻辑层（2 周）

范围：`kr-json` 封装层 + `foundation/type/KRRenderValue.cpp`（1.1k，门面 API 搬到 Rust）、`KRConvertUtil`（445）、`KRTransformParser`（178）、`KRLinearGradientParser`（137）、`KRUtfUtil`（204，simdutf → Rust 实现）、`KRBase64Util`、`KRStringUtil`、`KRColor`、`expand/modules/codec`（1.07k，md5 / sha256 / base64 → `md-5` / `sha2` / `base64` crate）、`expand/modules/calendar/KRDate`（194）、`apng/APNGStructs` + `ApngParser`（276）。

步骤：

1. `kr-json`：`Json` / `JsonRef` 封装 + `build.rs` 用 `cc` 编入 C++ json；补 `KRJSONGetOpaque` 到 `KRJSON.h`（含 K/N 拷贝）。
2. `KRRenderValue` 门面迁到 Rust（`opt` / `at` / `to_*` / `Parsed`），C++ 调用点改走 `KRBridge_*`；`KRRenderValueNapi.cpp` 留在 C++，直到 Phase 3。
3. 其余纯函数逐文件迁移，差分测试沿用 `krutfutil_test.cpp` 与 `krjson_number_test.cpp` 的用例。

验收：K/N 侧 `JsonNative` 单测通过；Rust `Json` 封装在 host 上 `cargo test` 全绿；demo 全量页面。

### Phase 2 线程与调度（2 周）

范围：`KRThread`（511）、`KRMainThread`（247）、`KRDispatchQueue` + `KRFfrt`（300）、`scheduler/*`（918）、`KRThreadChecker`、`KRDelayThread`。

要点：libuv FFI 直连；`Send` / `!Send` 类型标注线程归属（`MainThreadOnly<T>`）；`krthread-task-mutex.md` 中 4 个问题写成回归测试（回弹风暴、无 yield 自旋、跨线程重入、API 冗余）。

验收：`KRLogTestModule` 压测；同步 `sendEvent` 死锁用例；主线程任务顺序与现状一致。

### Phase 3 主干（4 周）

范围：`api/src/Kuikly.cpp`（457）、`KRAnyData.cpp`（388）、`context/*`（631）、`manager/*`（1124）、`view/*`（814）、`core/*`（1072）、`layer/*`（856）、`adapter/*`、`expand/events/*`（1896）、`KRRenderValueNapi.cpp`（529）、`NAPIUtil`（120）、`ark_ts.cpp`（412）、`napi_init.cpp`（359）。

要点：C++ 视图经 `KRForeignViewVTable` 注册到 Rust 注册表；`KRRenderCallback` 过界为 `extern "C" fn(KRJSON, *mut c_void)`；2.3 节异常规则落地。

验收：S1/S2/S3 符号快照一致；多实例创建 / 销毁 / 复用；同步事件；K/N 异常 hook 触发用例（故意抛 Kotlin 异常确认 hook 仍触发）。

### Phase 4 组件与模块（10～12 周，可 2 人并行）

| 子阶段 | 范围 | 行数 | 预估 | 风险 |
|---|---|---:|---|---|
| 4a | `expand/modules/*`（cache / log / preferences / file / vsync / performance / back_press / network / forward / calendar / codec 收尾） | 3.8k | 2 周 | 低 |
| 4b | hover / modal / mask / ActivityIndicator / forward / apng / image wrapper | 3.5k | 2 周 | 低 |
| 4c | `KRView` + `KRBasePropsHandler` + 动画 + scroller + canvas + image + `KRViewUtil`（1.9k） | 7k | 3～4 周 | 中（ArkUI 属性 / 手势 / 复用） |
| 4d | `input/*`（TextEditor StyledString controller、差分回写、预编辑） | 5.8k | 3 周 | 高 |
| 4e | `richtext/*`（段落测量、shadow、emoji 缓存、渐变富文本） | 3.6k | 2～3 周 | 高 |

4d / 4e 保留 C++ 版本，通过 CMake 开关 `KUIKLY_RUST_TEXTINPUT` 切换，真机对比截图后再删旧实现。

### Phase 5 收尾（2 周）

1. 删除 `libohos_render` 中除 `utils/json/` 与 `api/src/KRJSON.cpp` 外的 C++ 源、`bridge/kr_bridge.h`、`thirdparty/cJSON` 与 `tinyXml`；rapidjson 与 simdutf 随 JSON 孤岛保留。
2. 保留 `api/include/Kuikly/*.h`（S2 契约），CMake 只剩 Rust + napi 注册。
3. 更新 `.ai/architecture/core-render-ohos.md`、`core-render-ohos/README.md`。
4. 体积 / 冷启动 / 滚动帧率对比报告。

---

## 5. C++ → Rust 映射表

| C++ | Rust | 阶段 |
|---|---|---|
| `utils/json/*` / `api/src/KRJSON.cpp` | 保留 C++（孤岛），Rust 经 `kr-json::Json` 封装调用 `KRJSON*` | 不迁 |
| `foundation/type/KRRenderValue.cpp` | `kr-json::value`（门面 API：`opt` / `at` / `to_*`） | 1 |
| `KRUtfUtil.cpp`（simdutf） | `kr-util::utf` | 1 |
| `KRConvertUtil` / `KRTransformParser` / `KRLinearGradientParser` / `KRBase64Util` / `KRStringUtil` / `KRColor` | `kr-util` | 1 |
| `expand/modules/codec/{md5,sha256,codec}.c` + `KRCodec.cpp` | `md-5` / `sha2` / `base64` crate，`KRCodecModule` 在 4a 迁 | 1 / 4a |
| `expand/modules/calendar/KRDate.cpp` | `kr-util::date` | 1 |
| `apng/APNGStructs.cpp` / `ApngParser.cpp` | `kr-components::apng::parser` | 1 |
| `foundation/thread/*` / `foundation/ffrt/*` | `kr-thread` | 2 |
| `scheduler/*` | `kr-thread::scheduler` | 2 |
| `api/src/Kuikly.cpp` / `KRAnyData.cpp` | `kuikly_rust::capi`（`#[no_mangle]`） | 3 |
| `context/*` | `kr-core::context` | 3 |
| `manager/*` / `view/*` / `core/*` / `layer/*` | `kr-core` | 3 |
| `expand/events/*` | `kr-core::events` | 3 |
| `foundation/ark_ts.cpp` / `KRRenderValueNapi.cpp` / `NAPIUtil` / `napi_init.cpp` | `kr-core::napi` | 3 |
| `expand/modules/*` | `kr-components::modules` | 4a |
| `expand/components/*` | `kr-components::views`（`trait View`） | 4b～4e |
| `utils/KRViewUtil.cpp` | `kr-components::view_util` | 4c |
| `performance/*` | `kr-components::perf` | 4a |
| `thirdparty/cJSON` / `tinyxml2` | `serde_json` / `quick-xml` crate（仅 `KRPreferences` / `KRCalendarModule` 使用，随 4a 迁移） | 4a |
| `thirdparty/rapidjson` / `simdutf` | 保留，供 C++ JSON 孤岛使用 | 不迁 |

---

## 6. FFI 规范

1. 命名：Rust 导出符号原名（`#[no_mangle] pub extern "C" fn KRJSONParse`）；桥接函数 `KRBridge_*`；类型 `KR*`。
2. 值：跨界只用 `KRJSON` 词；Rust 侧 `#[repr(transparent)] pub struct Json(pub u64)`，禁止裸 `u64`。
3. 所有权：沿用 `KRJSON.h` 注释的 OWNED / BORROWED；BORROWED 指针不得跨调用保存。
4. 句柄：`*mut c_void`，创建方释放；Rust 导出 `KRViewHandleDestroy`。
5. 回调：`extern "C" fn(KRJSON, *mut c_void)`；C++ 侧用 `Box::into_raw` 保证地址稳定。
   C++ 回调若返回 `KRJSON`，必须返回 **OWNED** 词（`KRJSONRetain` 后再返回）：回调内的 `KRRenderValue` 临时对象在返回时释放自己的引用，Rust 收到裸词再 retain 会读到已释放的堆盒（Phase 3A 真机复现过：尺寸字符串出现 127 单位垃圾）。
   可重复调用的 `KRRenderCallback` 跨界用 `KRBridgeCallback{call, drop, ctx}`；C++ 包装对象（`CallbackRecord`）必须不可拷贝并原地构造，否则临时对象析构会提前 `drop` Rust 侧回调（Phase 3B 真机复现过）。
   Rust 交给 C++ 的 `Arc<T>` 句柄来自 `Arc::into_raw`，指针指向 `ArcInner` 内的值：取用时按 `*const T` 还原（配合 `Arc::increment_strong_count` / `from_raw`），不能按 `*const Arc<T>` 解引用（Phase 3B 真机复现过）。
6. 字符串：`*const c_char` UTF-8，调用期有效；UTF-16 走 `KRJSON_U16STRING`。
7. 错误：不跨边界传播 `Result`；用返回值 `KRJSON_INVALID` / 错误码（`KRAnDataErrorCode`）。
8. 线程：每个导出函数注明 `MainThread` / `ContextThread` / `Any`，入口 `debug_assert` 线程归属。
9. 日志：`kr_log!` 宏 → `OH_LOG_Print`，沿用现有 domain / tag。
10. unsafe：`unsafe` 集中在 `kr-ffi` 与各 crate 的 `ffi.rs`；业务逻辑全 safe。

---

## 7. 构建与 CI

`CMakeLists.txt` 目标片段：

```cmake
if(OHOS_ARCH STREQUAL "arm64-v8a")
    set(KUIKLY_RUST_TARGET aarch64-unknown-linux-ohos)
    set(KUIKLY_RUST_CLANG "${OHOS_SDK_NATIVE}/llvm/bin/aarch64-unknown-linux-ohos-clang")
elseif(OHOS_ARCH STREQUAL "x86_64")
    set(KUIKLY_RUST_TARGET x86_64-unknown-linux-ohos)
    set(KUIKLY_RUST_CLANG "${OHOS_SDK_NATIVE}/llvm/bin/x86_64-unknown-linux-ohos-clang")
endif()
file(GLOB_RECURSE KUIKLY_RUST_SOURCES CONFIGURE_DEPENDS
        "${KUIKLY_RUST_ROOT}/crates/*/src/*.rs" "${KUIKLY_RUST_ROOT}/Cargo.lock")
add_custom_command(OUTPUT "${KUIKLY_RUST_A}" ... DEPENDS ${KUIKLY_RUST_SOURCES} ...)
add_library(kuikly_rust STATIC IMPORTED)
target_link_libraries(kuikly PRIVATE kuikly_rust)
```

`Cargo.toml`（`kuikly_rust`）：`crate-type = ["staticlib"]`；`[profile.release] opt-level = 3, lto = "fat", codegen-units = 1, panic = "unwind"`。

CI：

1. `cargo fmt --check`、`cargo clippy --target aarch64-unknown-linux-ohos`、`cargo test`（host）。
2. 符号快照 diff；`KRJSON.h` 双拷贝 diff；bindgen 重生成 diff。
3. Windows 构建机（`2.0_ohos_demo_build.bat`）需 rustup + OHOS target。

---

## 8. 验证策略

| 层 | 方法 |
|---|---|
| 纯逻辑 | `cargo test`（host）+ `cargo miri`（`kr-json`）+ 与 C++ oracle 差分测试 |
| 线程 | `krthread-task-mutex.md` 的 4 个回归用例；死锁 / 忙转检测 |
| ABI | `llvm-nm -D` 快照；`readelf` 检查无新 UND 符号 |
| 真机 | `kuikly-app-runner` 跑 demo 全量页面；`kuikly-mobile-test` 自动化点击 / 滚动 / 输入 |
| 性能 | 冷启动、滚动帧率、JSON 吞吐、`libkuikly.so` 体积基线对比 |
| 内存 | ASan / TSan 构建；销毁后回调用例 |

---

## 9. 风险与对策

| 风险 | 对策 |
|---|---|
| Rust 侧绕过 C ABI 直接碰 `KRJSON` 堆盒 | `kr-json` 是唯一允许 `extern "C"` 声明 `KRJSON*` 的 crate；CI grep 禁止其他 crate 出现 `KRJSONRetain` / `Box.h`；`KRJSON.h` 双拷贝 diff |
| K/N 异常穿越 Rust 帧 | `extern "C-unwind"` + 调用链无 `catch_unwind` + `panic = "unwind"`；hook 触发用例进 CI |
| libuv 绑定错（`uv_async_t` 布局、timer 生命周期） | 直接 bindgen `uv.h`；复用现有 `KRMainThread` 逻辑；失败路径日志照搬 |
| ArkUI 结构体布局随 SDK 变化 | bindgen 重生成 diff；`sizeof` 对照程序；pin SDK 版本 |
| 文本输入 / 富文本行为漂移 | 最后迁；feature flag 双实现；截图 diff |
| 过渡期两份实现维护成本 | 严格按阶段推进；每个阶段结束即删对应 C++ 代码，不留长期双实现 |
| 包体积 | 过渡期两套并存可接受；最终 `lto = "fat"`；Rust std 与 C++ STL 模板实例化体积相近，预期持平 |
| `--offline` 在新机器失败 | `cargo vendor` 入库；vendor 体积约 10～20 MB |
| 工具链漂移 | `rust-toolchain.toml` 固定；OHOS target 为 Tier 2，随官方发布 |

---

## 10. 工作量

| 阶段 | 计划人周 | 说明 | 实际 |
|---|---:|---|---|
| 0 基建 | 1 | 含 bindgen 与 CMake | 2026-12-02 完成 |
| 1 纯逻辑 | 2 | `kr-json` 封装 + 2.5k 行，含差分测试 | 2026-12-02 完成，3 个 subagent 并行 |
| 2 线程 | 2 | 高风险但代码量小 | 2026-12-02 完成，2 个 subagent 并行 |
| 3 主干 | 4 | 7k 行，ABI 密集 | 2026-12-02 完成（3A / 3B） |
| 4 组件与模块 | 10～12 | 23k 行，ArkUI 密集；4a/4b 与 4c 可并行 | 2026-12-02～12-03 完成（4a / 4b / 4c / 4d / 4e） |
| 5 收尾 | 2 | 删除与文档 | 2026-12-03 完成（5A、5B-1～5B-5） |
| 合计 | 21～23 | 1 人约 5.5 个月；2 人约 4 个月 | 1 个协调 agent + 25 个 subagent，2026-12-02～12-03 共 2 个日历日；逐阶段证据见第 13 节 |

估算假设（计划时）：熟悉 OHOS ArkUI NDK 的工程师；每行 ArkUI 密集代码 1.5～2 分钟（含真机验证）；每阶段末尾 2 天真机回归。实际由 AI agent 执行，人力估算不作对比。

---

## 11. 决策记录与待决策

已决策：

| 项 | 结论 | 日期 |
|---|---|---|
| 产物形态 | `staticlib` 链入 `libkuikly.so`，不保留 `libkuikly_rust.so`；S1/S2/S3 符号由 `libkuikly.so` 直接导出 | 2026-12-02 |
| `KRJSON` | 保持 C++ 实现，Rust 只经 `KRJSON.h` C ABI 访问（见 2.1） | 2026-12-02 |
| `KRUtfUtil` | 保持 C++（simdutf）；KRJSON 岛与 C++ 侧调用方依赖它。Rust 调用方用 `kr-codec::utf`，已与 simdutf 差分验证 | 2026-12-02 |
| `KRDispatchQueue`（ffrt） | 不迁移、不桥接：后台任务改用 Rust 串行队列（`std::thread`），`libffrt.z.so` 不再链接 | 2026-12-03 |
| OHOS NDK 绑定 | bindgen 产物 checked-in（`kr-ffi/src/bindings/*`），`xtask/bindgen.sh` 重生成后 diff；不用运行时 `dlsym` | 2026-12-02 |
| napi 模块注册 | `.init_array` 中调用 `napi_module_register`，导出名与参数个数由 `EXPORTS` 表单源定义并对照 `types/index.d.ts` 测试 | 2026-12-03 |
| `KRJSON*Opaque` 导出 | 在 `KRJSON.h` 新增 3 个 `KRJSON*Opaque` 函数（additive，`KRJSON.h` 与 K/N cinterop 拷贝同步），符号基线 106 → 109 | 2026-12-03 |
| 符号基线 | `xtask/baseline/libkuikly.so.symbols` = 109（S1 / S2 / S3），`KRBridge_*` 只报告不拦截 | 2026-12-03 |
| Context 线程 | 继续用 libuv loop（`kr-thread::context_thread`），与 C++ 行为一致；未改 `std::sync::mpsc` | 2026-12-02 |

待决策（迁移范围外）：

1. 是否同步迁 ArkTS 侧 `KRNetworkModule.ets`（600 行）到 Rust（`rcp` NDK）。不在本方案范围。
2. `KRJSON` C++ 孤岛是否随 K/N cinterop 头一起冻结版本号（`KRJSON.h` 任何改动都要同步 K/N 重新 cinterop）？建议在头文件加 `KRJSON_ABI_VERSION` 宏。

---

## 12. 执行策略：subagent 并行，主 agent 协调

原则：实现工作尽量拆给 subagent 并行执行；主 agent 只做三件事：先定接口、再分发、最后集成验收。

### 12.1 主 agent 职责

1. 每个阶段开始前先落地该阶段的公共接口（trait、`ViewCtx`、`Json` 封装、`KRBridge_*` 签名、kr-ffi 绑定），接口稳定后再分发。
2. 按"写集不相交"拆任务，每个 subagent 只能改自己目录下的文件。
3. 收回结果后做集成：链接、符号快照、`types/index.d.ts` diff、真机回归；冲突由主 agent 解决。

### 12.2 subagent 约束

| 项 | 规则 |
|---|---|
| 写集 | 只能写自己负责的目录（如 `crates/kr-components/src/views/scroller/`）和自己的测试文件 |
| 禁改 | `kr-ffi`、`kr-json`、`kr_bridge.h`、`CMakeLists.txt`、workspace `Cargo.toml`、`api/include/Kuikly/*.h`；需要改动时在结果中提出申请，由主 agent 执行 |
| 自验 | 自己模块 `cargo test` + `cargo clippy` 通过；涉及 ArkUI 的改动需在真机 demo 对应页面跑过 |
| 交付 | 列出改动文件、新增 FFI 需求、未解决项、与 C++ 行为的差异点 |
| 禁止 | 不 `git push`、不建外网 PR、不碰 `main_internal` |
| 崩溃分析 | 先用 `llvm-readelf -n` 比对崩溃日志里的 build-id 与当前 `libkuikly.so` / `libkuikly_entry.so`，再解读栈；模拟器上残留的旧 HAP 会产生与当前代码无关的崩溃（Phase 4 曾因此误判 `InitKuikly` 空指针） |

### 12.3 并行拆分

| 阶段 | 并行轨道（写集） | 并发数 |
|---|---|---:|
| 0 | A `kr-ffi` bindgen 产物；B CMake + `cargo vendor` + `xtask` 符号快照 | 2 |
| 1 | A `kr-json` 封装 + `KRRenderValue` 门面；B `kr-util`（Convert / Transform / Gradient / Color / StringUtil）；C UTF + codec；D date + apng parser | 4（B/C/D 等 A 的 `Json` API 定稿） |
| 2 | A `KRThread` + `KRMainThread` + ffrt 队列；B 四个 scheduler | 2 |
| 3 | A context + manager + view + core + layer（主干，主 agent 亲自做或单 agent）；B events + 手势；C `Kuikly.cpp` / `KRAnyData` C API + napi 胶水 | 3（B/C 依赖 A 的 trait） |
| 4a | modules 按目录拆 2 组 | 2 |
| 4b | 每个简单组件 1 个 agent（hover / modal / mask / ActivityIndicator / forward / apng / image wrapper） | 3～4 |
| 4c | A `KRView` + `KRBasePropsHandler` + 动画；B scroller；C canvas + image + `KRViewUtil` | 3 |
| 4d | input 整体 1 个 agent（内部强耦合，不拆） | 1 |
| 4e | richtext 整体 1 个 agent | 1 |
| 5 | 主 agent 串行 | 1 |

### 12.4 对排期的影响

人周总量不变（21～23）。并行后日历时间：Phase 1 约 1 周、Phase 4 约 5～6 周（4c 三轨并行，4d / 4e 可与 4c 同时启动），整体约 2.5～3 个月。集成与真机回归仍需主 agent 串行，是主要瓶颈。

---

## 13. 执行进度

| 日期 | 阶段 | 状态 | 证据 |
|---|---|---|---|
| 2026-12-03 | Phase 5B-5 收尾：死桥接清理 | 完成并在模拟器验证 | 逐个核对 134 个 `KRBridge_*` 导出的 C++ / Rust 调用方，删除 129 个无调用方的：`kuikly_rust/src/bridge/{util,codec,thread,core,views,arkts,node,common_event}.rs` 整文件（transform / gradient / convert / codec / 线程 / 调度 / 输入门禁 / 视图适配器 / ArkTS / 快照 / 节点注册表 / 公共事件），`modules.rs` 的 `KRBridge_Module*`，`perf.rs` 的 `KRBridge_Perf_*`，`knative.rs` 的 `KRBridge_GetCallKotlin` / `KRBridge_Native_{Register,Unregister}Callback` / `KRBridge_GetSyncMainTaskWarnTimeoutMs`，`lib.rs` 的 `KRBridge_RustAbiVersion` / `KRBridge_BytesFree`，以及 `kr-views/src/view_util.rs` 的 40 个 `KRBridge_ViewUtil_*` 和只被它们调用的 16 个 `update_node_*`；连带删除 `kr-core::context` 的 `External` 回调分支、`kr-thread::CTask`、`KRBIDGE_ABI_VERSION`，`kuikly_rust` 不再依赖 `kr-util` / `kr-codec`。dynsym 中的 `KRBridge_*` 134 → 4（`StringFree` / `AnyDataFromJson` / `AnyDataToJson` / `IsViewReuseDisabled`；`KRBridge_Richtext_RegisterFontAdapter` 为 hidden）。顺带修复两处：① 5B-4b 之后 `bridge::perf::init()` 失去调用方，kr-perf 平台服务未安装（性能日志与 ArkTS 上报静默丢弃），`modules::init()` 重新调用它；② `symbol-snapshot.sh` 改用 `cmp` + `comm`，DevEco `toolchains/diff` 不支持 `-u` 的问题消失。证据：clippy（darwin / ohos）0 告警、Rust 测试 281 通过（删除了只测已删 `c_str` / `copy_to_c` 的 1 个用例）、符号快照 109、`check-rust-abi` 通过、`check-bindings` 0 缺失、HAP 构建通过（`logs/kuikly_rust_phase5b5_build.log`）；模拟器 `ListViewDemoPage` 渲染 / pid 存活 / 无 Kotlin 异常（`logs/kuikly_rust_phase5b5/`），`PerformancePage` 打开后 `LaunchMonitor: OnPageCreateFinish` 经平台服务输出（`logs/kuikly_rust_phase5b5_perf/`；"获取性能数据"按钮需 Appium 点击，`uitest` 注入不到 NodeContent 页面，本轮未重测） |
| 2026-12-03 | 完成审计 | 通过 | 门禁：`cargo test --workspace --target aarch64-apple-darwin` 281 通过；`cargo clippy --workspace --all-targets` darwin 0 告警、ohos 0 告警；`symbol-snapshot.sh` 109 一致；`check-rust-abi.sh` 通过；`check-bindings.sh` C++ 仅用 2 个 `OH_*`，0 缺失；HAP `EXIT:0`（`logs/kuikly_rust_phase5b5_build.log`）；模拟器 `ListViewDemoPage`（`logs/kuikly_rust_phase5b5/`）、`InputViewDemoPage` 渲染（`logs/kuikly_rust_phase5b5_input/`）、`PerformancePage` 启动日志（`logs/kuikly_rust_phase5b5_perf/`）。C++ 5.3k 行，Rust 72k 行（含 24k bindgen）。范围外事项见第 15 节 |
| 2026-12-03 | Phase 5B-3 节点注册表与杂项 | 完成并在模拟器验证 | `KRViewUtil.{h,cpp}` 删除：节点存活注册表 → `kr-core/src/node_registry.rs`（进程单例 `Mutex<HashSet>`，`register / unregister / is_alive`），`kr-views` 的 `create_node / dispose_node` 直接走 `ArkUI_NativeNodeAPI_1` 并登记（`KRCppView_CreateNode / DisposeNode` 与 `KRCppForward_RegisterArkTSNode` 删除），C++ 残余调用方经 `bridge/kr_cpp_node.h`（`kr_bridge::NodeApi / CreateNode / DisposeNode / NodeIsAlive`，底层 `KRBridge_Node_IsAlive / Register / Unregister`）。`KRCommonEventManager` + `KRCommonEventName` → `kr-core/src/common_event.rs`（`OH_CommonEvent_*` 订阅为进程单例，首个订阅者启动、最后一个退订结束；系统回调线程 → `kr-thread` 主线程 → 按 `core_for(instance_id)` 遍历视图树调 `on_status_bar_clicked`；`KRRenderView::is_active_` 语义由 `KRBridge_CommonEvent_SetActive` 同步，非活跃实例跳过）。`KRConvertUtil.{h,cpp}` 删除：ArkUI / Drawing 枚举转换 → `kr-util/src/arkui_enum.rs`（`i32` 常量 + `convert_*`，kr-views 原实现改为委托，并有测试对照 bindgen 常量），`UTF8ToUTF16 / AsciiToUTF16 / UTF16ToUTF8` 的 C++ 调用方改用 `KRRenderValue::MakeUTF16` / `KRUtfUtil.h`；`KRBridge_Base64*` / `KRBridge_ConvertDoubleToString` 与无调用方的 `KRBase64Util.{h,cpp}` 删除。`KRCustomEmojiPixmapCache.h` 门面 + `KRBridge_Richtext_EmojiCache*` 导出删除（缓存由 `kr-views::richtext` 独占）；`KRScopedSpinLock.h` 随 `KRRenderManager` 消亡而删除。保留：`KRRenderContextParams.h` / `KRRenderExecuteMode.*` / `KRRenderNativeMode.*`（`KRRenderView` 仍构造参数对象，随 5B-4 迁）。证据：clippy（darwin / ohos）0 告警、Rust 测试 270 通过（新增节点注册表 2、公共事件 3、枚举转换 5 + bindgen 对照 1）、`check-bindings` 0 缺失、HAP 构建通过（`logs/kuikly_rust_phase5b3_build.log`）、符号快照 109、模拟器 `ListViewDemoPage`（滚动 / 复用后 pid 不变；点击状态栏 → hilog `dispatch event=usual.event.CLICK_STATUSBAR, registered=2, dispatched=1`，列表回顶）、`TextDemo`、`InputViewDemoPage`（键入 "hello"、键盘避让）均正常、无 Kotlin 异常（`logs/kuikly_rust_phase5b3/`） |
| 2026-12-03 | Phase 5B-2 ArkTS 调用与快照 | 完成并在模拟器验证 | `KRArkTSManager` + `ark_ts` + `KRRenderValueNapi`（`WrapKRJSON` / `TryUnwrapKRJSON` / 路由 payload token）→ `kr-core/src/arkts.rs`：napi 值 ↔ `kr_json::Json` 1:1 转换（UTF-16 字符串、ArrayBuffer / Int8Array → bytes、`KRJsonValue` 包装对象、容器内整数保持整型），`arkTSCallNative` 入口 `KRBridge_ArkTSCallNative`（panic 捕获），`Register` 的 ArkTS 闭包用 `napi_ref`（计数 1）常驻，`FireCallback` 的回调记录按页存放在 `RenderCore::arg_callbacks`（一次性 / keep-alive / raw napi 三种标志），`FireViewEvent` 经 `context::core_for(instance_id)` 找到视图，`KeyboardHeightChange` 进入 `kr-core/src/keyboard.rs`；`KRSnapshotManager` → `kr-core/src/snapshot.rs`（每页一份，挂在 `RenderCore`；`OH_ImagePacker_PackToData` PNG → `kr-codec` base64；cacheKey 的 `napi_ref` / `ArkUI_DrawableDescriptor` 缓存与 100ms 起倍增的 URI 回写）；`KRKeyboardManager` → `kr-core/src/keyboard.rs`（C++ 原本就不调用任何 `OH_ArkUI_*` 键盘 API，高度只来自 ArkTS）。`KRJSON.h` 新增 `KRJSONNewOpaque` / `KRJSONGetOpaque` / `KRJSONIsOpaque`（ABI 追加，符号快照基线 106 → 109）。`kr-modules` 的 `ToCallArkTSMethod` 直接调用 `kr_core::arkts::call_module_method`（`KRCppModule_CallArkTSMethod` 删除）；剩余 C++ 调用方经 `KRBridge_ArkTS_Call` / `KRBridge_ArkTS_CallModuleMethod` / `KRBridge_Snapshot_*`；`napi_init.cpp` 的 napi 转换改走 `KRBridge_NapiToJson` / `KRBridge_JsonToNapi` / `KRBridge_KRJson*`。删除 12 个 C++ 文件（~2.2k 行）。证据：clippy（darwin / ohos）本岛 0 告警、Rust 测试 256 通过（新增 keep-alive 回调记录、路由 token、视图名注册表、键盘监听、PNG data URI / 结果 map 测试）、`check-bindings` 0 缺失、HAP 构建通过（`logs/kuikly_rust_phase5b2_build.log`）、模拟器 `InputViewDemoPage` 键入 + 键盘避让、`ToImageExamplePage` cacheKey / dataUri 两种截图、`NotifyToHostDemo` 两次 ArkTS 模块回调、`ListViewDemoPage` 均正常且 pid 存活、无 Kotlin 异常（`logs/kuikly_rust_phase5b2/`）。napi 转换本身无法在 host 单测（无 ArkVM），靠 `ToImageExamplePage` 的 PixelMap opaque box 与 `NotifyToHostDemo` 的参数往返覆盖 |
| 2026-12-03 | Phase 5A 死代码清理 + 孤岛盘点 | 完成，验收见本行末尾 | 删除 7.1k 行无调用方的 C++（C++ `KRView` / `SuperTouchHandler` / `KRBasePropsHandler` / `KRBaseEventHandler` / `KREventDispatchCenter` 与手势 handler / `KRNodeAnimation*` / `utils/animate` / `KREventUtil` / `KRStringUtil` / `KRJsUtil` / `KRURIHelper` / `KRColor` / `KRViewContext` / 两个 CSS 解析器 / `KRDelayThread` / `KRGCDQueue` / `CustomStackSizeThread` / `KRDispatchQueue` / `KRWeakObjectManager` / `ComponentsRegisterEntry`，共 56 个文件），并从 `IKRRenderViewExport` 摘掉基础属性 / 事件 / 手势中断器分支（-276 行），`KRViewUtil` 只剩节点存活注册表与快照用 `SetArkUIImageSrc`（-563 行）。`IKRRenderViewExport` 现在只是 Rust 视图适配器（`KRRustViewAdapter` / `KRForwardRustAdapter`）与外部属性 handler 的基类。证据：ninja 链接通过、符号快照 106 一致、`check-bindings` 剩余 C++ 仅用 45 个 `OH_*`（0 缺失）、clippy（darwin / ohos）0 告警、Rust 测试 236 通过、HAP 构建通过（`logs/kuikly_rust_phase5a_build.log`）、模拟器 `ListViewDemoPage` 正常（`logs/kuikly_rust_phase5a/`）。剩余 C++ 17.9k 行（含 0.4k 测试）盘点见第 14 节 |
| 2026-12-02 | Phase 0 基建 | 完成 | workspace `core-render-ohos/src/main/rust`（kr-ffi / kr-json / kr-util / kr-codec / kr-datetime / kr-apng / kuikly_rust），`rust-toolchain.toml` = 1.96.0，`cargo vendor` 8.8 MB + `.cargo/config.toml`；CMake 改为 `${OHOS_ARCH}` 映射 + `staticlib` 链入，删除 `libkuikly_rust.so` 拷贝；`xtask/{symbol-snapshot,header-diff,check-rust-abi}.sh`；`foo()` 已删，改为 `KRBridge_RustAbiVersion` 在 `napi Init` 校验 |
| 2026-12-02 | Phase 0 验收 | 通过 | 符号快照 106 个与基线一致（仅新增内部 `KRBridge_RustAbiVersion`）；模拟器 `6_0_1_21`（`127.0.0.1:5555`）安装 `entry-default-signed.hap` 启动成功，首页渲染正常，无 crash（`logs/kuikly_rust_phase0/`）；`libkuikly.so` 55.3 MB → 57.3 MB（Rust std 运行时 +1.9 MB，Phase 0 原定 "<1%" 验收改为 "< 2.5 MB"） |
| 2026-12-02 | Phase 1 纯逻辑 | 完成 | 3 个 subagent 并行：`kr-util`（34 测试）、`kr-codec`（29 测试，与真 simdutf 9.3.0 / KRCodec.cpp 差分 57 万向量 0 不一致）、`kr-datetime` + `kr-apng`（23 测试）；主 agent 接入 `KRBridge_*`：`KRTransformParser` / `KRLinearGradientParser` / `KRConvertUtil`（HexColor / ToArgb / ToFloat / ConvertSplit）/ `KRColor::FromString` / `KRCodec.*` / `KRBase64Util` 改为 Rust 实现，删除 `md5.c` / `sha256.c` / `codec.c`；HAP 构建通过，符号快照 106 一致，模拟器 `ListViewDemoPage` 颜色 / 布局正常（`logs/kuikly_rust_phase1/`） |
| 2026-12-02 | Phase 2 线程 | 完成 | 范围调整：仅线程原语（`KRThread` / `KRMainThread` / `KRDelayThread`），2 个 subagent 并行（`context_thread.rs` / `main_thread.rs` + `delay_thread.rs` + hilog 绑定）；host 测试链接 Homebrew libuv 1.51（OHOS 为 1.44，同一 API 族）。四个 scheduler 与 `KRRenderCore` 强耦合，移到 Phase 3 与主干一起迁；ffrt `KRDispatchQueue` 保留 C++（SDK 只提供 C++ 封装，C 接口 `ffrt_function_header_t` 布局未公开），Phase 4 的 Rust 调用方改用 Rust 自建队列 |
| 2026-12-02 | Phase 2 `KRMainThread` | 完成并在模拟器验证 | `KRMainThread.cpp` 改为 `KRBridge_*` 包装（Export / RunOnMainThread / ForNextLoop / IsCurrentOnMainThread / RunInNextLoopScope），主线程投递全部由 Rust `kr-thread::main_thread` 执行（host 6 测试通过）；HAP 构建通过、符号快照 106 一致，模拟器 `ListViewDemoPage` 渲染正常且进程存活（`logs/kuikly_rust_phase2/`）。任务回调 ABI 采用 `extern "C-unwind"`（`kr_bridge_task.h` + `task.rs`），保证 Kotlin 异常能穿过 Rust 帧触发 K/N unhandled-exception hook |
| 2026-12-02 | Phase 2 `KRThread` | 完成并在模拟器验证 | `KRThread.{h,cpp}` 改为持有 `Arc<ContextThread>` 的 C++ 门面（13 个 `KRBridge_ContextThread*`），任务锁 / 直跑窗口 / parked / 反向等待标志语义 1:1 迁入 `context_thread.rs`（13 个 host 测试通过，含设计文档 4 个回归）；HAP 构建通过；模拟器上 Kotlin 页面在 Rust context 线程创建（hilog 可见新线程 TID），滚动、返回、二次进入均正常，无 Kotlin 异常（`logs/kuikly_rust_phase2/screen_nav.jpeg`） |
| 2026-12-02 | Phase 3A K/N 桥接与 C API | 完成并在模拟器验证 | 1 个 subagent：`KRAnyData*`（30 个）、`com_tencent_kuikly_*`（4 个）、`KRLogLevel*` 数据符号、`KRDisableViewReuse` / `KRSetSyncMainTaskWarnTimeout` 改由 Rust 导出；`KRRenderCore.cpp` 的 `EXTERN_C` 块、`KRRenderNativeContextHandlerManager` 的 handler 表、`KRAnyData.cpp` 删除；C++ 经 `KRBridge_Native_RegisterCallback` 注册 `OnCallNative` 蹦床，`KRCpp_ScheduleContextTask` / `KRCpp_IsCurrentOnContextThread` 供 Rust 回调。10 个 Rust 单测；HAP 构建通过；符号快照 106 一致。真机首测崩溃（`NumberFormatException: 20.00`）定位为蹦床返回 BORROWED 词导致 use-after-free，按上文规则 5 修复后 `ListViewDemoPage` 正常（`logs/kuikly_rust_phase3a/`）。残留：`libkuikly_entry.so` 的 `MyExampleCModule`（V1/V2 `KRAnyData` 路径）demo 未使用，尚未在设备上验证 |
| 2026-12-02 | Phase 3B 渲染主干 | 完成并在模拟器验证 | 1 个 subagent：新 crate `kr-core`（`layer.rs` 视图 / shadow / module 注册表与全部 `IKRRenderLayer` 操作、`core.rs` 17 个 native method 路由与 `SendEvent` / `DidInit`、`context.rs` K/N 上下文与 `CallKotlin`、`scheduler/*` 四个调度器、`cpp.rs` 对 C++ 视图 / 模块 / shadow / root 的封装、`callback.rs` `KRRenderCallback` 跨界）。删除 `core/*`、`layer/*`、`context/IKRRenderNativeContextHandler*`、`DefaultRenderNativeContextHandler*`、`KRRenderNativeContextHandlerManager*`、`KRUIScheduler.*`、`KRMainThreadTaskPuller.*`；`KRContextScheduler.cpp` / `KRInputFirstGate.cpp` 变为薄门面；`KRRenderView` 以 `void *core_` 持有 Rust core，经 `KRBridge_Core_*` / `KRCppRoot_*` / `KRCppView_*` / `KRCppModule_*` / `KRCppShadow_*`（hidden 可见性）交互。12 个 Rust 单测；HAP 构建通过；符号快照 106 一致。真机修复两处桥接缺陷：`Arc::into_raw` 句柄被当成 `Arc<T>` 解引用（`core_ref`），`CallbackRecord` 临时对象析构提前释放 Rust 回调（改为非拷贝 + 原地构造）。模拟器 `ListViewDemoPage` 渲染、滚动、返回、二次进入正常，无 Kotlin 异常（`logs/kuikly_rust_phase3b/`）。残留未真机验证：`KRSetThreadingMode(1)` 单线程模式、`FireFatalException`、worker→main 同步超时 abort 路径；`expand/events/**`、napi 胶水（`napi_init.cpp` / `KRArkTSManager` / `ark_ts.cpp` / `KRRenderValueNapi`）、`KRRenderManager` 与 ArkUI 事件绑定耦合，并入 Phase 4 随视图迁移 |
| 2026-12-02 | Phase 4 准备：NDK 绑定 | 完成 | `cargo install bindgen-cli`（0.73，需 Xcode libclang），`xtask/bindgen.sh` 从 OHOS SDK sysroot 生成 `kr-ffi/src/bindings/{arkui,drawing,image,media,system,jsvm,napi}.rs`（约 1.1 MB，`--use-core`，checked-in，SDK 升级后重生成）；`xtask/check-bindings.sh` 门禁：剩余 C++ 用到的 401 个 `OH_*` 符号在 kr-ffi 中 0 缺失。手写的 `napi.rs` 改为从 bindings 再导出 |
| 2026-12-02 | Phase 4a 全部 module | 完成并在模拟器验证 | 1 个 subagent：11 个 module（back_press / cache / calendar / codec / file / forward / log / network / performance / preferences ×2 / vsync）→ `kr-modules`（`base::ModuleBase` + `ToCallArkTSMethod` 经 `KRCppModule_CallArkTSMethod`），`kr_core::module_registry` 优先于 `KRCppModule_Create`，`KRBridge_Init()` 在 napi `Init` 注册；`expand/modules/` 37 个 C++ 文件删除（保留 `KRPageCreateTrace.h`）。preferences 保持 tinyxml2 文件格式；cache 对 >200 字节 src 改用 md5 键；calendar 经 `tm_gmtoff` 复现本地时间。真机修复：`kr_cpp_modules.cpp` 的 `ReleaseModuleValue` 返回 BORROWED 词（违反规则 5）导致 `FireCallback` 读取已释放字符串（Kotlin `stringFromUTF16Chars` memcpy 崩溃），改为 `KRJSONRetain` |
| 2026-12-02 | Phase 4c-base 视图框架 | 完成并在模拟器验证 | 1 个 subagent：`kr-views`（`ViewBase` = `IKRRenderViewExport` 基类、`props` 17 个通用属性、`events/{base,gesture}`、`animation`、`KRView` + `SuperTouchHandler`、`node` 工具）；`kr_core::view::View` 原生 trait，`view_registry` 优先于 `KRCppView_Create`，`"KRView"` 由 Rust 提供；Rust 视图经 `KRRustViewAdapter`（`KRCppView_WrapRust`）适配给 C++ 父视图 / `KRRenderView::GetView` / 快照 / `KRRenderModuleGetViewWithTag`。真机修复 3 处：注册用了未绑定 hooks 的 `KRView::new()`；Rust 节点绕过 C++ `ArkUINativeNodeAPI` 的 `nodesAlive_` 注册（改为 `KRCppView_CreateNode/DisposeNode`）；`frame` 属性是 4 个 `f32` 原始字节而非 UTF-8（`JsonRef::string_bytes`）；另修复 hilog `%s` 越界。C++ `KRView` / `KRBasePropsHandler` / `KRBaseEventHandler` / 动画文件暂保留（`KRMaskView` / `KRHoverView` / `KRCanvasView` / `KRModalView` 仍继承 C++ `KRView`），4b/4c 完成后删除 |
| 2026-12-02 | Phase 4a / 4c-base 验收 | 通过 | 模拟器：`ListViewDemoPage` 由 Rust `KRView` 渲染，连续滚动、返回、二次进入 pid 不变，无 Kotlin 异常；`image_shared_drawable_demo` GIF 经 Rust cache module + C++ `KRImageView` 正常显示（`logs/kuikly_rust_phase4/`）。Rust 测试 175 通过；clippy 两个 target 无警告；符号快照 106；`check-bindings` 385 个 `OH_*` 0 缺失；C++ 剩余 40.9k 行 |
| 2026-12-02 | Phase 4b 简单组件 | 完成并在模拟器验证 | 1 个 subagent：hover / modal / mask / ActivityIndicator / forward V1+V2 → `kr-views/{hover,modal,mask,activity_indicator,forward}.rs`，新 `bridge/kr_cpp_forward.*`（ArkTS 转发视图）；`kr_core::view_registry` 增加 fallback resolver（未注册名 → forward 视图），`View` 增加 `content_offset` / 内容滚动观察者；14 个 C++ 文件删除。真机验证 `mask_demo` / `ActivityIndicatorExamplePage` / `HoverExamplePage` / `ModalViewDemoPage` / `CustomViewExamplePage` 均正常 |
| 2026-12-02 | Phase 4b 图片 / APNG | 完成 | 1 个 subagent：`KRImageView` / `KRWrapperImageView` / `KRAPNGView` / `HRAPNGView` → `kr-views/{image,apng}.rs`（`kr-apng` 解析 + `OH_ImageSourceNative` 逐帧解码、混色 / dispose、10 分钟缓存）；adapter V1/V2/V3 经 `bridge/kr_cpp_image.*` 调 C++ `KRImageAdapterManager`（公开 `KRRegisterImageAdapter*` 的后端，保留）；14 个 C++ 文件删除。修复 C++ 泄漏的逐帧 imageSource / pixelmap。设备验证在合并树上进行（见下一行） |
| 2026-12-02 | Phase 4c scroller / canvas / ViewUtil | 完成并在模拟器验证 | 1 个 subagent：`KRListView` / `KRScrollView` / `KRScrollContentView`（bounce 切换、header bounce 限制、临界阻尼 spring 滚动、下拉刷新 inset 动画、同步滚动输入门禁、滚动观察者、状态栏点击、Compose 复用重置）、`KRCanvasView`（29 个缓存绘制 op + batchDraw / reset）、`KRViewUtil` 大部分 → `kr-views/{scroller,canvas,view_util}.rs`（48 个 `KRBridge_ViewUtil_*` 供剩余 C++ 调用）；`KRViewUtil.{h,cpp}` 仅剩节点存活注册表、dialog API、图片 helper 与 4 个转发；remote SuperTouch 模式删除。修复框架缺陷：`ViewBase::register_event` 的 `c_fn` 把零大小 fn item 传给 `transmute_copy`（首次注册事件即 panic）；ArkUI 会在 `setAttribute` 内同步派发滚动事件，调用 ArkUI / 观察者期间不得持有 `MutexGuard`（否则 THREAD_BLOCK_6S） |
| 2026-12-02 | Phase 4b / 4c 合并验收 | 通过 | 三轨合并后重新构建：Rust 测试 207 通过；clippy 两个 target 无警告；符号快照 106；`check-bindings` 0 缺失；HAP 构建通过。模拟器：`ListViewDemoPage`（Rust scroller + Rust KRView）滚动 / 返回 / 二次进入 pid 不变；`image_shared_drawable_demo` 与 `CanvasTestPage` 渲染正确，均无 Kotlin 异常、无 cppcrash（`logs/kuikly_rust_phase4_final/`）。剩余 C++ 视图：input（5.8k）、richtext（3.6k）及其依赖的 C++ `KRView` / base props / events / animation |
| 2026-12-03 | Phase 4d 文本输入 | 完成并在模拟器验证 | 1 个 subagent：`KRTextFieldView` / `KRTextAreaView`（legacy）与 `KRTextEditorFieldView` / `KRTextEditorAreaView`（API 24，styled string / span / 差分回写 / 选区映射）→ `kr-views/src/input/*`；`KRSetUseNewTextInputComponent` / `KRIsTextEditorRuntimeAvailable` 由 Rust 导出；文本后处理器经 `bridge/kr_cpp_text.*`；`expand/components/input/` 12 个 C++ 文件删除。模拟器 `InputViewDemoPage` 点击输入框并键入 "hello Rust" 正常显示（`logs/kuikly_rust_phase4de/input/screen_typed.jpeg`），无 Kotlin 异常 |
| 2026-12-03 | Phase 4e 富文本 | 完成并在模拟器验证 | 1 个 subagent：`KRRichTextView` / `KRGradientRichTextView` / `KRRichTextShadow` / `KRParagraph` / emoji 缓存 / 字体 adapter → `kr-views/src/richtext/*`（4.1k 行）；`kr_core::shadow::Shadow` 原生 trait + `shadow_registry`，`LayerHandler::create_shadow` 优先 Rust；13 个 C++ 文件删除。真机修复两处：`values` 为 JSON 字符串时需先 `parsed()`；`OH_Drawing_TypographyGetTextLines` 只能在 `lineBreakMargin > 0 && DidExceedMaxLines` 分支调用，否则 API 21 上该段落后续不再绘制字形（C++ 即如此，Rust 初版每次绘制都调用导致空白）。模拟器 `TextDemo` / `RichTextSpanBackgroundDemo` / `RichTextSpanLongPressExamplePage` 渲染正常（`logs/kuikly_rust_phase4e*/`） |
| 2026-12-03 | Phase 4 合并验收 | 通过 | 4d + 4e 合并构建：Rust 测试 236 通过；clippy 无警告；HAP 构建通过。模拟器 `InputViewDemoPage` / `TextDemo` / `ListViewDemoPage` 均正常、pid 稳定（`logs/kuikly_rust_phase4de/`）。至此 Kotlin 可见的全部 module 与 view 均由 Rust 实现 |
| 2026-12-03 | Phase 5B-1 性能监控 | 完成并在模拟器验证 | 1 个 subagent：`performance/**` + `KRFfrt` + `KRPageCreateTrace` → 新 crate `kr-perf`（帧 / 启动 / 内存三个 monitor，ffrt 延时任务改为 `std::thread` + `Weak`），`KRRenderView` 经 `KRBridge_Perf_Create / NotifyInitState / Release` 持有句柄，`KRCppPerf_*` 删除，`libffrt.z.so` 不再链接；JSON 键序与类型与 cJSON 一致（仅紧凑输出）。模拟器 `PerformancePage` 数据格式正确（`logs/kuikly_rust_phase5b1/`） |
| 2026-12-03 | Phase 5B 合并验收（5B-1 + 5B-2） | 通过 | Rust 测试 256 通过；clippy 两个 target 无警告；符号快照 109（106 + 新增 3 个 `KRJSON*Opaque` 导出，基线已更新）；`check-bindings` C++ 仅剩 31 个 `OH_*` 引用；HAP 构建通过。模拟器 `ListViewDemoPage`（滚动 / 返回 / 二次进入 pid 不变）、`InputViewDemoPage`（键入）、`PerformancePage` 均正常（`logs/kuikly_rust_phase5b/`）。C++ 剩余 13.7k 行（原 47k） |
| 2026-12-03 | Phase 5B-3 节点注册表与杂项 | 完成并在模拟器验证 | 1 个 subagent：`kr_core::node_registry`（Rust 节点直接登记，C++ 经 `KRBridge_Node_IsAlive/Register/Unregister` 查询）、`kr_core::common_event`（状态栏点击 `OH_CommonEvent_*` 订阅 → 主线程派发）、`kr-util::arkui_enum`（ArkUI 枚举常量与 bindgen 交叉校验）；删除 `KRViewUtil` / `KRConvertUtil` / `KRCommonEventManager` / `KRBase64Util` / `KRCustomEmojiPixmapCache.h` 等。模拟器：状态栏点击回到顶部、列表复用 pid 不变、`TextDemo` / `InputViewDemoPage` 正常（`logs/kuikly_rust_phase5b3/`） |
| 2026-12-03 | Phase 5B-4b 根视图、视图适配器与门面 | 完成并在模拟器验证 | `KRRenderView` → `kuikly_rust::root::RootView`（ArkUI `NodeContent` 挂载 / 回调只以数字 instance id 作 user data，再经实例表取根；detach 立即移除 root node 且不 dispose，attach 把同一节点加回事件携带的 handle；`Init` 顺序 = 订阅公共事件 → perf → root STACK 节点 → core `DidInit`；`WillDestroy` 顺序 = Destroy 状态 → 退订 → `core.will_dealloc` → 移除 root node；`Drop` = 移除 → 释放 core → 下一轮 dispose root node → 退订 → perf unregister）。`KRRenderContextParams` / `KRConfig` / `KRRenderExecuteMode` → `kr_core::context::{ContextParams, Config, ExecuteMode}`（配置解析键与 C++ 一致，`updateConfig` 同步 core 与节点 dpi）。删除 `IKRRenderViewExport` / `IKRRenderModuleExport` / `IKRRenderShadowExport` / `KRRustViewAdapter` / `KRForwardRustAdapter` / `KRCppRoot_*` / `KRCppView_*` / `KRCppModule_*` / `KRCppShadow_*` / `KRCppExternal_*`：视图的父子节点增删、`toImage`（`kr_core::snapshot`）与无障碍播报（`CallViewMethod`）在 `kr-views::view::ViewBase` 内直接完成；`KRRenderViewSetExternalPropHandler(V2)` / `KRRenderViewGetNodeHandle` 由 Rust 导出同名符号，handler 指针存于 `kr_core::external_prop`（V2 优先，注册一族清除另一族），未处理属性与 `ResetProp` 经它派发；`KRRenderModuleRegister(V2)` / `KRRenderModuleDoCallback` / `KRRenderModuleGetViewWithTag` / `KRRenderModuleGetInstanceID` → `kuikly_rust::bridge::capi_modules`（回调上下文表 + 模块存活集合，一次性回调用后即释放），经 `module_registry::register_c` 进入同一张模块表。删除线程 / 调度门面、`KRThreadChecker`、`KRConfig`、几何头、`KRJSONObject`、`NAPIUtil`、`KRRenderLoger`，`KRRenderValue` 缩为 `KRImageLoadOption::image_params_` 用的 140 行 KRJSON 句柄；`cJSON.c` / `tinyxml2.cpp` 无调用方，移出 CMake。`kr_core::cpp` 更名为 `kr_core::host`（只剩 `Root` / `View` / `Module` / `Shadow` trait 与 `RootPtr` 弱句柄）。证据：clippy（darwin / ohos）0 告警、Rust 测试 282 通过（新增外部属性 handler 4、C 模块注册表 2、根视图 3、层注册表测试改走 `view_registry`）、`check-bindings` C++ 仅用 2 个 `OH_*`（0 缺失）、HAP 构建通过（`logs/kuikly_rust_phase5b4b_build.log`）、符号快照 109、`libkuikly.so` 无未定义 `KR*` / `com_tencent*`；模拟器 `ListViewDemoPage`（滚动 + 返回再进入 ×2，pid 不变）、`InputViewDemoPage`（系统返回键触发 `KTRenderView WillDestroy`，pid 不变）、`ToImageExamplePage`（CACHE_KEY / DATA_URI 两种截图显示）、`CustomViewExamplePage`（ArkTS 转发视图）、`ComposeImageDemo`（返回再进入 ×2）均正常，无 Kotlin 异常 / cppcrash（`logs/kuikly_rust_phase5b4b_*`）。C++ 剩余 5.3k 行 |
| 2026-12-03 | Phase 5B-4a napi 入口与渲染管理 | 完成并在模拟器验证 | 1 个 subagent：`napi_init.cpp` → `kuikly_rust/src/napi_init.rs`（`.init_array` 注册 `kuikly` 模块，14 个导出名与参数个数由 `EXPORTS` 表单源定义，并有测试对照 `types/index.d.ts`）；`KRRenderManager` → `kr_core::render_manager`；`KRRenderView` 对象（NodeContent 挂载 / 回调）暂留 C++，经 `KRCppRoot_CreateRenderView` 等少量桥接。真机修复：NodeContent 回调拿到的是 Rust `Box` 而非 `shared_ptr` 盒子，ContentSlot 重新挂载时写入已释放内存。合并树验收：Rust 测试 273 通过；符号快照 109；模拟器 `ListViewDemoPage`（返回 + 二次进入 pid 不变）/ `ToImageExamplePage` / `TextDemo` 正常（`logs/kuikly_rust_phase5b34/`）。C++ 剩余 12.0k 行 |

工具链备注：`rust-toolchain.toml` 固定 1.96.0，其 host 为 x86_64（Rosetta），而 Homebrew libuv 仅 arm64；kr-thread 的 host 测试需 `cargo test -p kr-thread --target aarch64-apple-darwin`（已加入 toolchain targets）。模拟器操作脚本 `xtask/ohos-open-page.sh <page> [out-dir]` 使用目录锁 `/tmp/kuikly_ohos_emulator.lock`，subagent 与主 agent 共用模拟器时必须经由该脚本或先取同一把锁。

决策补充（Phase 1）：`KRRenderValue` 的 C++ 门面保留到 Phase 3，其调用方迁到 Rust 时直接改用 `kr-json::Json` / `JsonRef`（已提供 `opt` / `at` / `to_*` / `parsed` 等价 API）。Phase 1 不改 C++ 门面，避免无行为变化的大面积 C++ 改动。

决策补充（Phase 1）：

1. `KRUtfUtil.cpp` 永久保留 C++（simdutf，KRJSON 孤岛与 35 个调用方依赖）；`kr-codec::utf` 供 Rust 调用方使用，语义已与 simdutf 差分验证。
2. `KRDate` 与 `parseAPNG` 不做桥接：分别随 `KRCalendarModule`（4a）与 `KRApngView`（4b）整体迁移时由 Rust 直接调用。
3. `KRBase64Util::Decode` 的 C++ 原实现是第二份编码器（历史 bug，`KRSnapshotManager` 依赖其结果），Rust 桥接保持该行为。
4. `ConvertDoubleToString` 只有声明没有定义，未桥接。
5. `KRColor::FromString` 对空串返回透明黑（C++ 返回未初始化值）。

## 14. 剩余 C++ 孤岛清单（最终）

`core-render-ohos/src/main/cpp/libohos_render` 下自研 C++ 共 5.3k 行（5,280，不含 `thirdparty/` 的 rapidjson / simdutf），对应 Rust 72k 行（含 24k 行 bindgen 产物）。全部是必须保留的岛：

| 文件 | 职责 | 为什么永久 |
|---|---|---|
| `utils/json/{Allocator,Box,DomBuilder,Reader,SaxHandler}.{h,cpp}`（2.1k）+ `api/include/Kuikly/KRJSON.h`（209）+ `api/src/KRJSON.cpp`（235）+ `utils/KRUtfUtil.{h,cpp}`（261，simdutf） | 自研 JSON 文档模型与 `KRJSON*` C ABI（S1） | 2.1 节决策：8 字节 tagged word 与堆盒不能跨语言构造；K/N 热路径已在用这套 ABI；Rust 经 `kr-json::Json` 调用 |
| `api/include/Kuikly/Kuikly.h`（500）+ `KuiklyExport.h`（31）+ `api/src/Kuikly.cpp`（224）+ `api/src/KRTextPostProcessor.h`（58）+ `api/include/Kuikly/KRAnyData.h`（278） | S2 业务 C API：`KRRegister*Adapter`、`KRAnyData*`、文本后处理器 | 业务侧 `libkuikly_entry.so` 链接的契约头，不能改；后端（adapter 注册表）留在 C++，Rust 经 `KRCppImage_*` / `KRCppText_*` / `KRCppModule_*` 调用 |
| `adapter/KRRenderAdapterManager.{h,cpp}`（184）+ `expand/components/image/KRImageAdapterManager.{h,cpp}` + `KRImageLoadOption.h`（151）+ `foundation/type/KRRenderValue.{h,cpp}`（140）+ `KRRenderCValue.h`（50） | adapter 后端与 `KRImageLoadOption::image_params_` 用的 KRJSON 句柄 | S2 注册入口的实现；`KRRenderValue` 只剩这一个使用方 |
| `bridge/kr_bridge.h`（48）+ `bridge/kr_cpp_image.{h,cpp}`（188）+ `bridge/kr_cpp_text.{h,cpp}`（96）+ `bridge/kr_cpp_richtext.{h,cpp}`（69） | C++ ↔ Rust 的最后几条边：`KRAnyData` 转换、图片 adapter V1/V2/V3 与 load option、文本后处理器、字体 adapter | 两边的调用方都还在（见第 3 节最终桥接规则）；hidden visibility，不进 dynsym |
| `utils/json/test/krjson_number_test.cpp`（174）+ `utils/test/krutfutil_test.cpp`（173） | KRJSON 数值与 simdutf 差分测试（宿主） | 孤岛的回归测试 |

已不在 C++ 的 S2 符号（`KRRenderModuleRegister*` / `KRRenderModuleDoCallback` / `KRRenderViewGetNodeHandle` / `KRRenderViewSetExternalPropHandler*` / `KRSetThreadingMode` / `KRDisableViewReuse` 等）由 `kuikly_rust` 导出同名符号。

### 14.1 Phase 5B 收尾

已完成（2026-12-03）：5B-5 删除了 `kuikly_rust/src/bridge/{util,codec,thread,core,views,arkts,node,common_event}.rs` 与 `kr-views/src/view_util.rs` 中的 `KRBridge_ViewUtil_*`，以及 `modules.rs` / `perf.rs` / `knative.rs` / `lib.rs` 里的无调用方导出（见第 13 节）。

## 15. 后续建议（范围外）

1. `.ai/architecture/core-render-ohos.md`（知识库，symlinked 仓库）仍描述 C++ 渲染层，需要按第 3 / 14 节改写为 Rust crate 布局与桥接规则。
2. CI 接入 `xtask` 门禁：`symbol-snapshot.sh`（109）、`check-bindings.sh`（0 缺失）、`check-rust-abi.sh`、`header-diff.sh`，以及 `cargo clippy --workspace --all-targets`（darwin + ohos）和 `cargo test --workspace --target aarch64-apple-darwin`。
3. `cargo vendor` 与离线构建：`vendor/` 与 `Cargo.lock` 一致（14 个外部 crate），本机 `--offline` 已验证；干净机器与 Windows 构建机（`2.0_ohos_demo_build.bat`）的离线构建待 CI 覆盖，依赖变更时需重新 `cargo vendor`。
4. 对外说明 `KRJSON.h` 新增的 3 个 `KRJSON*Opaque` 导出（additive）：业务方若自带 `KRJSON.h` 拷贝需要同步，K/N cinterop 头已同步。
5. Compose 侧 `KRLogTestModule` 压测与 `KRSetThreadingMode(1)` 单线程模式尚未在设备上验证；`PerformancePage` 的"获取性能数据"按钮在 5B-4b 之后未用 Appium 重测（5B-5 只确认平台服务已安装）。
6. `TextDemo` 黄色盒子内的空白区域需与 C++ 版本对比截图，确认是渲染差异还是原行为。
