# wcenter

[English](README.md) | 简体中文

`wcenter` 是一个 Linux X11 桌面小工具。按下 `Ctrl+Alt+C`，它会把当前窗口移到其工作区
的中心，窗口大小不变。工作区会排除顶部栏和 Dock 占用的区域。

## 功能

- 快捷键固定为 `Ctrl+Alt+C`，目前还不支持自定义。
- 只处理普通、可见、允许移动的窗口。最大化、全屏、隐藏、桌面、Dock、菜单和弹窗会被跳过。
- 提供托盘菜单、命令行控制、桌面会话自启和诊断日志。
- 用会话 D-Bus 名称保证同一会话只运行一个实例。

## 支持范围

支持环境是 Ubuntu 22.04 x86_64 的 X11 会话。deb 构建与结构检查已在 Ubuntu 22.04 x86_64
上通过，应用行为已通过隔离 Xvfb、GNOME 42/Mutter X11，以及物理 Ubuntu/Xorg 验收，
包括真实登录会话 Autostart、托盘图标鼠标交互和独立多显示器测试。Ubuntu 24.04 和
26.04 x86_64 可能可以运行，但没有完成验收。Wayland、Windows、macOS 和非 x86_64
架构不在支持范围内。

运行环境需要支持 EWMH 的窗口管理器，以及当前用户的 D-Bus session bus。托盘功能还需要
StatusNotifier/AppIndicator 宿主；没有宿主时，其余功能不受影响。

推送匹配版本的标签会触发 Debian 包（`.deb`）发布流程。AppImage 暂未提供。

## 安装

从 [GitHub Releases](https://github.com/HryGan404/wcenter/releases) 下载 `wcenter_<version>_amd64.deb` 和 `SHA256SUMS`，
放到同一目录后执行：

```bash
sha256sum -c SHA256SUMS
sudo apt install ./wcenter_0.1.1_amd64.deb
wcenter --version
```

deb 会把程序安装到 `/usr/bin/wcenter`，并安装桌面入口、英文与中文 README、许可证和
版权文件。它不会自动启动程序、开启 Autostart，也不会创建系统服务。

在 Ubuntu GNOME 上，托盘图标需要 `gnome-shell-extension-appindicator`。

### 从源码构建

以下命令以 Ubuntu 22.04 为例。先安装构建依赖和 Rust 1.85.0：

```bash
sudo apt update
sudo apt install build-essential pkg-config libx11-dev libgtk-3-dev libayatana-appindicator3-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup toolchain install 1.85.0 --profile minimal --component rustfmt --component clippy
```

在仓库根目录构建并运行：

```bash
cargo +1.85.0 build --release --locked
./target/release/wcenter
```

如果希望从任意目录调用 `wcenter`，可以把程序安装到用户目录：

```bash
install -Dm755 target/release/wcenter "$HOME/.local/bin/wcenter"
```

请确认 `$HOME/.local/bin` 已经加入 `PATH`。开启 Autostart 时，条目里的 `Exec=` 会写入
当前可执行文件的绝对路径，所以移动文件后需要重新执行 `wcenter autostart off` 和
`wcenter autostart on`。

## 快速开始

请先确认当前桌面使用 X11/Xorg，然后启动 `wcenter`：

```bash
wcenter
```

程序会一直驻留，运行期间不会返回终端提示。切到一个普通应用窗口，把窗口拖离中心，
再按 `Ctrl+Alt+C`，窗口会移到当前工作区中心。停止程序：

```bash
wcenter quit
```

## 使用方法

### 快捷键

`Ctrl+Alt+C` 由 `wcenter` 独占注册。每次按键都会重新读取当前窗口和工作区。

窗口需要同时满足以下条件才会移动：

- `_NET_ACTIVE_WINDOW` 指向该窗口；
- 窗口在窗口管理器的客户端列表里；
- 窗口可见，且没有隐藏；
- 窗口没有最大化、没有全屏，并且允许移动；
- 显式包含 `_NET_WM_WINDOW_TYPE_NORMAL` 时，只能再附带
  `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE`，并且必须显式允许 `_NET_WM_ACTION_MOVE`；
- 窗口不是对话框、菜单、提示框、桌面、Dock 或其他特殊窗口。

不满足条件的窗口会被跳过，原因写入日志。快捷键如果已经被其他 X11 客户端占用，
`wcenter` 会启动失败，不会自动更换快捷键。

### 命令行

```text
wcenter [--version|pause|resume|status|quit]
wcenter autostart on|off|status
```

| 命令 | 说明 |
| --- | --- |
| `wcenter` | 启动常驻实例；已有实例时直接退出 |
| `wcenter --version` | 输出 `wcenter <version>` |
| `wcenter pause` | 暂停当前运行周期 |
| `wcenter resume` | 恢复当前运行周期 |
| `wcenter status` | 输出运行状态、快捷键和自启状态 |
| `wcenter quit` | 结束当前实例 |
| `wcenter autostart on` | 开启 Autostart |
| `wcenter autostart off` | 关闭 Autostart |
| `wcenter autostart status` | 输出 Autostart 状态 |

除了 `--version`，控制命令都需要当前会话里已经有一个 `wcenter` 实例。

`wcenter status` 的输出格式如下：

```text
running (active)
trigger: Ctrl+Alt+C
autostart: off
```

`pause` 和 `resume` 可以重复执行。暂停只影响当前进程，重新启动后会恢复为启用状态。
暂停期间，快捷键 grab 仍然由 `wcenter` 持有，但不会触发居中。

退出码：

| 退出码 | 含义 |
| --- | --- |
| `0` | 操作成功、重复执行的操作成功，或者检测到已有实例 |
| `1` | 无法连接实例、快捷键注册失败或运行操作失败 |
| `2` | 命令行参数错误 |

### 托盘

应用和托盘共用 03 Aperture 单色图标。支持符号图标的桌面可按主题着色。
托盘同时根据 GTK 主题提供石墨黑或白色版本。若面板使用独立主题且不支持
符号图标着色，实际对比度取决于面板背景。

托盘菜单固定为英文，只有 `Pause`/`Resume`、`Autostart` 和 `Quit`。StatusNotifier 菜单
不提供居中动作。图标注册成功后，如果托盘宿主暂时断开，宿主恢复时图标会自动重新出现。

### 自启

Autostart 条目固定为：

```text
${XDG_CONFIG_HOME:-$HOME/.config}/autostart/wcenter.desktop
```

`wcenter` 只会修改或删除有效的 Autostart 条目。条目必须包含 `[Desktop Entry]` 分组、
`Type=Application`、非空的 `Name`、绝对路径形式的 `Exec`，并且包含一次且仅一次
`X-Wcenter-Managed=true` 标记。解析时也拒绝重复的分组或关键字段。如果该路径上已经
存在其他文件，程序不会覆盖它。卸载 deb 也不会删除用户已经开启的自启条目。实例运行时，
可在卸载前执行：

```bash
wcenter autostart off
```

### 日志

日志同时写到标准错误和：

```text
${XDG_STATE_HOME:-$HOME/.local/state}/wcenter/wcenter.log
```

日志会记录程序生命周期、快捷键注册结果、窗口 ID、原始坐标、目标坐标、工作区、
窗口跳过原因，以及 X11、D-Bus、托盘、Autostart 和日志错误。不会记录窗口标题、
应用名称或其他按键。

单个日志文件最多占用 1 MiB。超出限制后，旧文件轮转为 `wcenter.log.1`，只保留这一份。
日志无法写入时，诊断信息仍然输出到标准错误。

## 实现与架构

### 触发流程

```text
Ctrl+Alt+C
    │
    ▼
X11 被动按键抓取 ──────► ApplicationService
                              │
                    ┌─────────┼──────────┐
                    ▼         ▼          ▼
              当前窗口快照  工作区选择  窗口移动
              EWMH/RandR    GTK/EWMH   _NET_MOVERESIZE_WINDOW
```

一次触发的处理过程如下：

1. `X11WindowSystem` 在根窗口注册 `Ctrl+Alt+C`。
2. `ApplicationService` 检查当前是否暂停。
3. 从 `_NET_ACTIVE_WINDOW` 读取当前窗口。
4. 检查映射状态、窗口类型、`_NET_WM_STATE` 和 `_NET_WM_ALLOWED_ACTIONS`。
5. 读取 `_GTK_WORKAREAS_D<n>`；属性缺失或格式不正确时，读取当前桌面的 `_NET_WORKAREA`。
6. 结合客户区坐标和 `_NET_FRAME_EXTENTS`/`_GTK_FRAME_EXTENTS` 计算窗口外框和目标位置。
7. 通过 `_NET_MOVERESIZE_WINDOW` 请求窗口管理器移动窗口，并传入原客户区尺寸。

如果窗口与多个工作区相交，程序选择交集最大的工作区。交集并列时，如果 RandR 报告的
主工作区也在并列候选中，就使用主工作区；否则使用索引最小的候选。完全没有交集时，
程序优先使用可识别的主工作区，主工作区不可用时再使用索引最小的候选。

### 模块

```text
src/
├── main.rs              # 进程入口和退出码
├── cli.rs               # 命令行解析与输出格式
├── application.rs       # 运行状态、居中规则和统一请求接口
├── system.rs            # WindowSystem trait 和窗口系统数据
├── lib.rs               # 共享库入口
├── bin/
│   └── wcenter-installer.rs  # Windows MSI 安装辅助程序
├── effects.rs           # 共享副作用接口
├── effects/
│   ├── autostart.rs     # 托管的自启动配置
│   └── diagnostics.rs   # 运行时诊断
├── platforms.rs         # Platform 模块选择
└── platforms/
    ├── windows.rs       # Windows 入口
    ├── linux.rs         # Linux 入口
    ├── linux/
    │   ├── daemon.rs    # 常驻进程和事件循环
    │   ├── control.rs   # D-Bus 所有权和控制接口
    │   ├── x11.rs       # X11/EWMH 适配器
    │   ├── tray.rs      # StatusNotifier/dbusmenu 适配器
    │   ├── autostart.rs # XDG Autostart 文件
    │   └── logging.rs   # 标准错误与轮转日志
    └── windows/
        ├── cli.rs       # Windows 命令分发
        ├── runtime.rs   # 常驻进程和事件循环
        ├── control.rs   # 命名管道控制接口
        ├── window.rs    # Win32 窗口适配器
        ├── hotkey.rs    # Win32 Trigger 和消息窗口
        ├── tray.rs      # 通知区域适配器
        ├── autostart.rs # 当前用户 Run 值
        ├── diagnostics.rs
        ├── installer.rs
        └── path.rs
```

`ApplicationService` 保存 Active/Paused 状态，并处理
`Pause`、`Resume`、`Status`、`Autostart`、`Trigger` 和 `Quit` 请求。快捷键、CLI、
托盘和 D-Bus 都通过这个服务处理操作。

`system.rs` 定义 `WindowSystem`，`platforms/linux/x11.rs` 实现这个接口。EWMH 属性读取、
快捷键抓取、几何计算和移动请求都在 X11 适配器里。`platforms/linux/control.rs` 使用
`org.wcenter.Wcenter`、`/org/wcenter/Wcenter` 和 `org.wcenter.Control1`
提供 D-Bus 控制接口。

### 启动过程

启动时，程序先申请会话 D-Bus 名称。如果名称已被占用，就直接退出，不会连接 X11。
取得名称后，程序依次连接 X11、检查必需的 EWMH 能力、注册 `Ctrl+Alt+C`、初始化托盘，
最后进入事件循环。

快捷键冲突会让启动失败。托盘初始化失败只记录日志，不影响核心功能。运行期间出现单次
快捷键处理错误时，程序会记录日志并继续运行。

## 开发

Ubuntu 和 Windows 开发机使用同一套[开发验证流程](docs/verification.md)。
安装 Rust 1.85.0、rustfmt、Clippy 和 Python 3.10 以上版本。Ubuntu 还需要以下依赖。

```bash
sudo apt update
sudo apt install build-essential pkg-config libx11-dev libgtk-3-dev \
  libayatana-appindicator3-dev desktop-file-utils dbus-x11 xvfb x11-utils xdotool
```

在已激活的 Python 虚拟环境中运行以下命令。Windows 请使用原生 PowerShell 和
MSVC 工具链。日常检查不会安装软件包或操作正在运行的 wcenter 实例。

```text
python -m pip install PyYAML==6.0.2
python scripts/verify.py
```

Ubuntu 可额外执行 `python scripts/verify.py --cross-windows`。Windows 原生测试和
物理桌面验收的范围见[验收清单](docs/windows-11-physical-acceptance.md)。

在 Ubuntu 上构建和检查 deb：

```bash
./scripts/package-deb.sh
./scripts/check-deb.sh
./scripts/checksums.sh
```

如果 Git 没有可用的维护者身份，打包脚本可通过 `WCENTER_MAINTAINER_EMAIL`（以及可选的
`WCENTER_MAINTAINER_NAME`）提供 Debian Maintainer。

deb 会生成到 `dist/`。检查脚本会核对控制字段、声明依赖、每个已解析 ELF 库的所属包、
关键运行时库及其包归属、安装路径、目录和文件权限、Desktop Entry，并运行打包后的
`wcenter --version`。

### 代码约定

`ApplicationService` 负责 Active/Paused 状态和居中规则。窗口系统、Autostart 和日志分别
通过 `WindowSystem`、`Autostart` 和 `Diagnostics` 接口接入。每次 Trigger 都要重新读取
当前窗口和工作区，公开的居中入口只有 `Ctrl+Alt+C`。

桌面兼容性、快捷键行为和发布基线发生变化时，需要在 `docs/adr/` 中新增决策记录。
领域术语见 [GLOSSARY.md](GLOSSARY.md)，行为规格见 [docs/specs/mvp.md](docs/specs/mvp.md)。

### 提交与发布

提交信息使用 Conventional Commits，例如：

```text
feat: support a new window eligibility rule
fix: keep tray state in sync after autostart failures
docs: clarify installation prerequisites
```

CI 在 Ubuntu 22.04 上检查格式、运行 Clippy 和测试、构建 release 程序与 deb，并生成
SHA256 校验文件。`ubuntu-22.04` runner 已进入弃用流程，必须在 GitHub 于 2027 年 4 月
停用前迁移。

发布标签使用 `v<semver>` 格式。标签版本必须与 `Cargo.toml`、`CHANGELOG.md` 及两个
README 中的版本化下载示例一致。完整流程见 [docs/releasing.md](docs/releasing.md)。

## 已知限制

- 不支持 Wayland。
- 不保证焦点应用也能收到 `Ctrl+Alt+C`。
- 单一逻辑屏幕是可靠支持范围。
- 独立多显示器会根据窗口与工作区的交集选择目标，但 GNOME 特定布局仍为尽力支持。
- 缺少 frame extents 时使用客户区几何计算。合成器绘制的阴影不参与计算。
- 如果启动时没有托盘宿主，需在宿主可用后重启 `wcenter` 才能显示图标。
- 目前还不提供 AppImage、自动更新或设置界面。

## 验证状态

已在 Xvfb、私有 D-Bus 会话和 GNOME 42.9/Mutter X11 环境中验证普通窗口居中、尺寸保持、
工作区计算、Pause/Resume、Quit、单实例、快捷键冲突、StatusNotifier 控制、Autostart
文件管理和日志轮转。

物理 Ubuntu/Xorg 主机、真实登录会话 Autostart、托盘图标的鼠标交互和独立物理多显示器
均已在目标 Ubuntu 22.04/Xorg 机器上通过验收。

## 许可证

wcenter 使用 [MIT License](LICENSE)。
