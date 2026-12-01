# autostart 通用内核 + 宿主适配层改造分析与设计

> 状态：M1–M3 已实施（`autostart-core` / `autostart-host-gpui` 拆分完成，demo 改调 host，纯净性脚本见 `scripts/check-core-purity.sh`）
> 日期：2026-12-01
> 参照基线：`crates/compograph/docs/plan/compograph-host-portable-core-design.md`（通用内核 + 宿主适配层架构）
> 约束：不做向后兼容，不保留 legacy shim；只按职责拆分，不建 v2 替代模块

---

## 1. 结论

能改，且比 compograph 更容易改。

autostart 的 GPUI 耦合只有一处：`Autostart::enable/disable/status/is_enabled` 签名上携带的 `&mut gpui::App` 形参（实际未使用，仅作“必须在 GPUI 线程调用”的凭据）加 `ThreadId` 亲和校验。`backend/` 下三平台实现（Linux XDG、macOS SMAppService/LaunchAgent、Windows Run 注册表）与转义、引用、状态判定逻辑全部框架无关。改造即把已存在的纯计算部分与这一个框架触点断开，天然对应 compograph 的“内核零 UI 框架依赖 + host 适配层”结构。

改造后任何 Rust 程序（裸 CLI、系统服务、其他 UI 框架应用）可直接依赖内核；GPUI 应用经由薄适配层调用，行为与 API 语义不变。后续适配 Tao、winit、Slint、Tauri 等框架时，只需新增对应 host 适配层（多为线程亲和声明），内核不动。

---

## 2. 现状依赖审计

逐文件核查 `crates/autostart/src` 的框架足迹：

| 位置 | GPUI 足迹 | 性质 |
|---|---|---|
| `lib.rs` | `gpui-kit` / `gpui-fast` 二选一 feature 门控、`extern crate … as gpui` 别名 | 构建期耦合，内核化时整段移入 host |
| `autostart.rs` | 三个方法的 `&mut gpui::App` 形参（方法体内未使用，仅 `_cx`）、`ThreadId` 记录与 `check_thread`、`Autostart` 非 `Send` 声明及断言测试 | 唯一的运行时耦合，且是人为约束而非功能需要 |
| `error.rs` | `WrongThread` 变体 | host 概念，应随线程校验移入 host |
| `backend/mod.rs` | 无 | 纯分发，已是干净接缝 |
| `backend/linux.rs` | 无（仅 `std::fs`、`dirs`） | 纯净 |
| `backend/macos.rs` | 无（仅 `objc2`、`dirs`、`std::fs`） | 纯净 |
| `backend/windows.rs` | 无（仅 `windows` registry API） | 纯净 |
| `examples/autostart_demo` | `gpui-kit::platform::application().run` 事件循环壳 | 演示壳，等价于 compograph_demo，改造时改调 host 即可 |

关键事实：`enable/disable/status` 的方法体除 `check_thread` 外均直接转发 `backend`，`gpui::App` 从未被真正消费。macOS 的 `SMAppService` 调用按平台惯例期望主线程，但该约束是平台线程约束，不是 GPUI 约束，不应由 GPUI 类型来表达。

---

## 3. 目标架构

对标 compograph 的分层，autostart 拆为一个内核 crate 加宿主适配层。autostart 当前是独立小仓库（自带 `[workspace]` 与 `Cargo.lock`，非 gpui-kit workspace 成员），改造时将其根 `Cargo.toml` 转为虚拟 workspace 清单，下设成员：

```text
crates/autostart/
├── Cargo.toml              # 虚拟 workspace 清单（不再是 package）
├── crates/
│   ├── core/               # 内核：框架无关（见 §4）
│   └── host-gpui/          # GPUI 适配层：线程亲和 + App 形参转发（见 §5）
├── examples/autostart_demo/ # 改调 host-gpui，行为不变
└── docs/plan/              # 本目录
```

依赖方向与 compograph 一致，严格单向：

```text
core（零 UI 框架依赖）← host-gpui（core + gpui-pre/gpui-fast 二选一）
demo → host-gpui
未来 host-tao / host-slint 等 → core（按需新增，互不依赖）
```

硬性规则（抄 compograph 的纯净性要求）：`core` 的依赖树中不得出现任何 UI 框架（gpui、cpui、tao、winit、slint、tauri 相关）。配套一个与 `check-kernel-purity.sh` 同原理的校验脚本，对 `core` 做 `cargo tree` 扫查，CI 执行。

命名说明：按职责拆分而非按新旧拆分，不设 v2 模块。`core` 承载注册语义与三平台实现，`host-gpui` 承载 GPUI 线程语义。包名建议 `autostart-core` 与 `autostart-host-gpui`，与 compograph 的 `cg-*` / `host-gpui` 前缀习惯对齐。

---

## 4. 内核的归属（core）

以下整体搬入 `core`，逻辑不变，仅做可见性调整（`pub(crate)` 改 `pub`）：

- 注册数据与行为：`AutostartConfig`、`AutostartStatus`（含 `is_enabled` 判定）、构建器校验（空名拒绝、相对路径拒绝、默认 `current_exe`）。
- 平台分发：`backend/mod.rs` 的 `registration_id` 与 `PlatformAutostart` 分发保持原样。
- 三平台实现：Linux 的 `.desktop` 生成、转义与引用、`Hidden` / `X-GNOME-Autostart-enabled` 状态判定；macOS 的 `SMAppService` 注册注销与状态映射、LaunchAgent plist 生成与转义；Windows 的 Run 键读写与命令行引用。含其全部单测。
- 错误子集：`UnsupportedPlatform`、`InvalidConfig`、`Native`、`NativeMessage`。`WrongThread` 不进内核。
- `registration_id` 的平台 sanitization 语义。

内核 `Autostart` 的形态变化只有两点：去掉 `Rc` + `ThreadId` 包装（改为普通值语义，可推导 `Send + Sync`，平台内部类型均为可跨线程值），方法签名去掉 `&mut gpui::App`。裸 CLI 与系统服务直接依赖 `core` 即可工作，无需任何适配器——这是与 compograph（内核仍需 host 做反应式布线）不同的地方，也是本改造性价比最高的一点。

---

## 5. 宿主适配层的归属（host-gpui）

`host-gpui` 是薄转发层，只做两件事，禁止容纳任何平台逻辑：

- 持有 `core::Autostart` 与创建线程 `ThreadId`，对外暴露与现状同名同语义的 `enable/disable/status/is_enabled/registration_id`，形参保留 `&mut gpui::App`，方法内先做线程校验再转发内核。`WrongThread` 错误与非 `Send` 断言随之搬入本层。
- 保留现状的双风味 feature 开关（默认 `gpui-kit`，可选 `gpui-fast`，互斥 `compile_error` 与 `extern crate … as gpui` 别名）。内核侧彻底删除该开关。

这样 GPUI 应用的调用代码除依赖路径外零改动；`gpui-pre` 快照升级时只需动 host 层，与 compograph 升级 gpui pin 时只影响 host 的策略一致。现状 `autostart_demo` 的 `application().run` 壳与 `verify` 的平台足迹独立断言保留，仅把 `Autostart` 类型来源切换为 host。

---

## 6. GPUI 之外框架的接入方式

内核 API 不携带任何框架类型后，新框架的接入分两种情形，均无需改内核：

- 多数情形（Tao、winit、Tauri 后端、纯后台服务）：直接依赖 `core`，在框架的主循环或命令处理函数中调用即可。若目标框架有 UI 线程约束（如 Slint 的 UI 线程），则新增一个与 `host-gpui` 同构的十行级薄 host（持有 core + 线程校验 + 该框架的上下文形参），禁止把框架事件、渲染、订阅机制漏进内核。
- 只有当某框架要求常驻监听或回调订阅（如登录项变更通知）时，才需要在其 host 内补充订阅转发，形态参照 compograph `host-gpui` 的 hub 转发。当前三平台机制均为同步查询式，暂无此需求，不预建抽象。

不建议在内核中定义通用 `AppContext` trait 去兼容所有框架：autostart 的框架相关语义只有“调用线程正确”一条，不值得为其引入动态分发；各 host 的显式薄包装比 trait 更清晰，也与 compograph“宿主差异只允许存在于 host 与应用层”的禁令一致。

---

## 7. 实施步骤与验收

| 步骤 | 内容 | 验收 |
|---|---|---|
| M1 | 建 workspace：根转虚拟清单，新增 `core`（搬 §4 内容，去 gpui 依赖）、`host-gpui`（搬 §5 内容，保留双风味 feature）；demo 改调 host | `cargo tree -p autostart-core` 无框架依赖；纯净性脚本通过；demo 四命令行为不变 |
| M2 | 线程语义收尾：core 断言 `Send + Sync`，host 保留非 `Send` 断言与跨线程调用测试；`WrongThread` 从 core 错误枚举移除 | 跨线程误用在 host 层可测报错，core 可在后台线程调用 |
| M3 | 文档与发布：更新 autostart README（core 直用 vs host-gpui 两种用法）、DEMO 说明；刷新 `Cargo.lock`；核对 gpui 快照 pin 与 gpui-kit 主仓一致 | `cargo clippy --all-targets`、`cargo test` 通过；快照 pin 与主仓一致 |

兼容性声明：本项目开发期不做向后兼容。旧 `gpui-autostart` 包名与其携带 `&mut App` 的 core API 一并退役，由 `autostart-core` + `autostart-host-gpui` 接替，不提供兼容 shim。迁移即改依赖路径，调用点除类型来源外不变。

---

## 8. 风险与开放点

- macOS 主线程要求：`SMAppService` 按平台惯例期望主线程调用。core 文档需写明该平台约束，host-gpui 的线程校验恰好覆盖 GPUI 主线程场景；未来裸线程调用者需自行保证，必要时在 core 内对 macOS 做主线程断言而非依赖框架类型。
- 包名与发布节奏：若 `autostart-core` / `autostart-host-gpui` 作为新包名发布，需按仓库既有版本序从 1 起步，并同步 `tray`、`global-hotkey`、`gpui-image` 等卫星仓的 gpui 快照 pin 检查习惯（同快照同提交）。
- 同类推广：`tray`、`global-hotkey` 与 autostart 同为平台集成型卫星仓，且框架耦合面同样集中在事件循环与线程模型上，本次拆分出的 workspace 布局与纯净性脚本可作为它们的改造模板，但不在本期范围内。
