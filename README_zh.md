> 本项目基于 [longbridge/gpui-autostart](https://github.com/longbridge/gpui-autostart) 修改。

[English](README.md) | 简体中文

# autostart

原生开机自启（登录时启动）集成，拆分为框架无关内核与轻量宿主适配层。

- 通过平台原生登录项机制注册应用：macOS 上使用 `SMAppService`（带 `LaunchAgent` 回退），Windows 上使用 `HKCU\...\Run` 注册表项，Linux 上使用 XDG autostart `.desktop` 文件。
- `autostart-core`：不依赖任何 UI 框架。任何 Rust 程序（裸 CLI、后台服务、基于任意桌面框架的应用）都可直接使用；其句柄是 `Send + Sync` 的。
- `autostart-host-gpui`：GPUI 适配层。它增加 GPUI 线程检查，每个操作都接受所选 GPUI flavor 的 `gpui::App`。`Autostart` 句柄不是 `Send`：请在 GPUI 线程上创建和使用它，与其他进入应用状态的句柄一致。

## 用法

框架无关（任意 Rust 程序）：

```toml
[dependencies]
autostart-core = "0.1"
```

```rust
use autostart_core::Autostart;

let autostart = Autostart::builder()
    .with_app_name("Mail")
    .with_args(["--minimized"])
    .build()?;

if !autostart.is_enabled()? {
    autostart.enable()?;
}
```

GPUI 应用：

```toml
[dependencies]
gpui-kit = "0.8"
autostart-host-gpui = { version = "0.1", default-features = false, features = ["gpui-kit"] }
```

```rust
use autostart_host_gpui::Autostart;

let autostart = Autostart::builder()
    .with_app_name("Mail")
    .with_args(["--minimized"])
    .build()?;

if !autostart.is_enabled(cx)? {
    autostart.enable(cx)?;
}
```

`app_name` 是注册项的名称（注册表值名称、`.desktop` 文件名、`LaunchAgent` label）。Linux 与 macOS 会清洗名称，Windows 保留原文，因此同一名称在各平台下的存储键可能不同。可执行文件默认取 `std::env::current_exe()`，且必须是绝对路径。`status` 只报告注册项是否存在，不比对已存可执行路径与参数是否与当前配置一致。`enable` 和 `disable` 是幂等的：`enable` 会以当前设置刷新注册，`disable` 在没有注册项时同样成功。

## 框架集成

内核句柄是 `Send + Sync` 且不产生回调，因此不需要泵、唤醒或重绘钩子。每个宿主适配层仅透传内核并附加创建线程检查（`Rc` 加线程身份，误用报 `WrongThread`），在各自框架下恰好落在主线程或 UI 线程，同时满足 macOS 登录项的线程期望。GPUI 宿主每个调用都接受所选 flavor 的 `gpui::App` 以便钉死在 GPUI 线程；CPUI 与 egui 宿主不接受框架类型。内核与宿主之间没有共享服务，同进程混用各层依然一致；`hosts` 探针命令经四层构建同一注册并断言标识与状态一致，全程只读。

## 选择 GPUI flavor（仅 host crate）

| feature | GPUI flavor |
| --- | --- |
| `gpui-kit`（默认） | GPUI Kit（`gpui-pre`） |
| `gpui-fast` | GPUI Fast |

请关闭默认 features 并恰好启用一个。flavor 必须与应用自身构建所用的 GPUI 一致，因为每个操作都接受该 flavor 的 `gpui::App`。`autostart-core` 没有 flavor：它完全不依赖 UI 框架。

## 平台机制

`RegistrationMechanism::Native` 是各平台的主路径。其余机制通过 `AutostartBuilder::with_mechanism` 显式选择，在当前平台不支持时由 `build()` 直接报错，不做静默降级。

| 平台 | 机制 |
| --- | --- |
| macOS | `SMAppService`（macOS 13+）；否则使用 `~/Library/LaunchAgents/<label>.plist`（仅 `Native`） |
| Windows | `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run` 注册表值（`Native`），或登录触发的任务计划（`ScheduledTask`） |
| Linux | `$XDG_CONFIG_HOME/autostart/<id>.desktop`（`Native`）、systemd 用户单元（`SystemdUserUnit`），或 Flatpak 后台门户（`FlatpakPortal`，置于 `flatpak-portal` feature 之后） |

`ScheduledTask` 通过 `with_scheduled_task_options` 接受 `ScheduledTaskOptions`：登录延迟与提权运行级别。在非管理员进程中注册提权任务仍会成功；登录后的实际启动需要用户在 UAC 中批准。

## 平台说明

- **macOS**：`AutostartStatus::RequiresApproval` 表示注册存在但用户尚未批准该登录项；请引导用户前往 系统设置 → 通用 → 登录项。`SMAppService` 要求应用经过代码签名，注册的是主应用包，不消费自定义可执行路径与额外参数；`LaunchAgent` 回退才会存储它们。请在主线程调用（GPUI 适配层已保证）。两种路径都在下次登录生效。`LaunchAgent` 回退（在 `SMAppService` 不可用时使用）只写入 plist 并让系统在下次登录时加载，不会运行 `launchctl`。若应用在 `SMAppService` 主路径下需要启动参数，请用一个小型启动脚本或启动器包装后注册——本库不代为拼装启动器。受管理的描述文件（MDM）可以在不碰注册的情况下整体拦截登录项，此时状态仍报告为存在。
- **Windows**：状态仅反映 `Run` 注册表值。启动批准状态、组策略和安全软件可以在不触碰 `Run` 键的情况下阻止启动。启动文件夹快捷方式不在本库注册范围内；`autostart_demo` 探针对其只读上报，且对未公开的 `StartupApproved` 二进制只报告存在性、不做解析判定。
- **Linux**：状态反映 `.desktop` 文件自身的禁用键（`Hidden`、`X-GNOME-Autostart-enabled`）与其 `TryExec` 目标：目标缺失或不可执行即报不存在，无该字段的老条目保持原语义。显示条件与桌面环境在条目之外拥有的开关不会被跟踪。没有自启动运行器的会话（平铺合成器、容器、无头服务器）会接受条目但不会真正启动。
- **systemd 用户单元（Linux）**：写入 `~/.config/systemd/user/<id>.service` 并通过 `systemctl --user` 启用。单元名与 `.desktop` 文件名一致，两种机制指向同一个标识。没有 systemd 用户会话时（`systemctl` 缺失或无 `XDG_RUNTIME_DIR`）操作报错，而非静默成功。状态读取单元文件加 `systemctl --user is-enabled`。
- **Flatpak 门户（Linux，`flatpak-portal` feature）**：在 Flatpak 沙箱内（要求 `/.flatpak-info`）请求 `org.freedesktop.portal.Background` 自启动。禁用即以 `autostart=false` 重新请求覆盖；门户没有独立的撤销调用。状态无法通过门户查询，此时明确报错而非给出误导性状态。仅主命令会传递给门户；沙箱内的可见性由门户裁决。

## 示例

一个无窗口的 CLI，用于启用、禁用和查询注册状态：

```sh
cargo run -p autostart_demo -- status
cargo run -p autostart_demo -- enable
cargo run -p autostart_demo -- disable
# 往返验证：启用 → 断言平台痕迹 → 禁用 → 断言痕迹消失
cargo run -p autostart_demo -- verify
# 一次覆盖当前平台支持的全部机制
cargo run -p autostart_demo -- verify --mechanism all
# 通过可选机制执行同一往返验证
cargo run -p autostart_demo -- verify --mechanism systemd-user-unit   # Linux
cargo run -p autostart_demo -- verify --mechanism scheduled-task      # Windows
# 跨宿主对等：经 core/cpui/egui/gpui 比较同一标识与只读状态，不改变注册
cargo run -p autostart_demo -- hosts
# 只读的环境与痕迹报告，不改变任何注册
cargo run -p autostart_demo -- probe
```

## License

Apache-2.0
