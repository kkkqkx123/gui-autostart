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

## 选择 GPUI flavor（仅 host crate）

| feature | GPUI flavor |
| --- | --- |
| `gpui-kit`（默认） | GPUI Kit（`gpui-pre`） |
| `gpui-fast` | GPUI Fast |

请关闭默认 features 并恰好启用一个。flavor 必须与应用自身构建所用的 GPUI 一致，因为每个操作都接受该 flavor 的 `gpui::App`。`autostart-core` 没有 flavor：它完全不依赖 UI 框架。

## 平台机制

| 平台 | 机制 |
| --- | --- |
| macOS | `SMAppService`（macOS 13+）；否则使用 `~/Library/LaunchAgents/<label>.plist` |
| Windows | `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run` 注册表值 |
| Linux | `$XDG_CONFIG_HOME/autostart/<id>.desktop` |

## 平台说明

- **macOS**：`AutostartStatus::RequiresApproval` 表示注册存在但用户尚未批准该登录项；请引导用户前往 系统设置 → 通用 → 登录项。`SMAppService` 要求应用经过代码签名，注册的是主应用包，不消费自定义可执行路径与额外参数；`LaunchAgent` 回退才会存储它们。请在主线程调用（GPUI 适配层已保证）。两种路径都在下次登录生效。`LaunchAgent` 回退（在 `SMAppService` 不可用时使用）只写入 plist 并让系统在下次登录时加载，不会运行 `launchctl`。
- **Windows**：状态仅反映 `Run` 注册表值。启动批准状态、组策略和安全软件可以在不触碰 `Run` 键的情况下阻止启动。
- **Linux**：状态反映 `.desktop` 文件自身的禁用键（`Hidden`、`X-GNOME-Autostart-enabled`）与其 `TryExec` 目标：目标缺失或不可执行即报不存在，无该字段的老条目保持原语义。显示条件与桌面环境在条目之外拥有的开关不会被跟踪。

## 示例

一个无窗口的 CLI，用于启用、禁用和查询注册状态：

```sh
cargo run -p autostart_demo -- status
cargo run -p autostart_demo -- enable
cargo run -p autostart_demo -- disable
```

## License

Apache-2.0
