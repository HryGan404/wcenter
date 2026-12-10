# wcenter

`wcenter` 是一个面向 X11 的轻量桌面工具：按一次 `Ctrl+Alt+C`，将当前窗口移动到其**工作区**中心，并保持窗口原有尺寸。

> 当前状态：功能已实现于集成分支，并通过隔离环境验证；这不等于 MVP 的目标机验收已经全部完成。固定 Trigger 居中、单实例控制、CLI、X11/EWMH 工作区几何、Pause/Resume/Quit、桌面会话 Autostart、StatusNotifier 托盘和有界诊断日志均有自动测试覆盖；隔离 Xvfb 与隔离 GNOME 42/Mutter X11 验收已通过。物理 Ubuntu/Xorg、真实托盘左/右键与宿主交互、登录会话 Autostart 和独立多显示器仍未验证，详见下文“验证状态”。

## MVP 功能

- 固定快捷键 `Ctrl+Alt+C`，单次按下触发，不提供快捷键、触发次数或计时窗口配置。
- 只移动普通、可见、支持移动的顶层窗口。
- 最大化、全屏、最小化、桌面、Dock、菜单、弹窗等窗口会被静默跳过。
- 按工作区居中，而不是按整个显示器居中；顶部栏和 Dock 占用的区域不计入中心。
- StatusNotifierItem/AppIndicator 托盘菜单提供 `Pause`/`Resume`、`Autostart` 和 `Quit`。
- 支持桌面会话级自启，默认关闭。
- 提供暂停、恢复、状态、退出和自启控制的命令行入口。
- 日志写入 `${XDG_STATE_HOME:-~/.local/state}/wcenter/wcenter.log`。

当前实现边界：固定 Trigger、单实例、Pause/Resume/Status/Quit、X11/EWMH 居中、必需能力启动门控、Autostart 文件、StatusNotifier 托盘和有界诊断日志已实现并经过本机隔离环境验证；目标物理桌面验收仍待完成。

## 首版范围

MVP 只承诺在 Ubuntu 22.04、GNOME 42、Xorg 会话中可靠运行，并要求窗口管理器支持所需的 EWMH/X11 属性。

以下内容不在首版范围内：

- Wayland、Windows、macOS 或其他桌面平台的完整支持。
- 快捷键和触发次数的自定义。
- 设置窗口、状态窗口、成功或失败通知。
- `wcenter center` 等绕过快捷键的居中命令。
- 安装包、自动更新、CI 和卸载器。
- GNOME 特定多显示器几何的完全兼容。

## 运行前提

需要：

- X11 会话，而非 Wayland。
- 支持 EWMH 的窗口管理器。
- 可用的当前用户 D-Bus session bus。
- 提供 StatusNotifierItem host 的托盘宿主；Ubuntu GNOME 可使用 `gnome-shell-extension-appindicator` 提供。缺少宿主时核心功能和 CLI 仍会运行，但没有托盘图标。

Ubuntu 22.04 上建议安装以下构建依赖：

```bash
sudo apt install build-essential pkg-config libx11-dev libgtk-3-dev libayatana-appindicator3-dev
```

构建 tray-backed 可执行文件前必须安装 `libgtk-3-dev` 和 `libayatana-appindicator3-dev`。如果这些开发包仍未安装，`cargo build --release` 会因缺少 pkg-config metadata 失败。

运行时还需要 GTK 3 和 Ayatana AppIndicator 的共享库；Ubuntu GNOME 桌面安装通常已提供它们。

## 构建与运行

```bash
cargo build --release
./target/release/wcenter
```

首次启动默认启用居中功能，但不会开启自启。按 `Ctrl+Alt+C` 触发居中。

如果已有实例正在运行，再次执行 `wcenter` 会输出 `wcenter is already running` 并成功退出，不会启动第二个实例。

## 命令行控制

所有控制命令都连接到当前会话中已有的 `wcenter` 实例；实例不存在时命令失败。

```text
wcenter                          # 启动驻留；已有实例时正常退出
wcenter pause                    # 暂停本次运行周期
wcenter resume                   # 恢复
wcenter status                   # 查看运行和自启状态
wcenter quit                     # 结束当前实例
wcenter autostart on|off|status  # 控制桌面会话自启
```

`pause` 和 `resume` 都是幂等操作。暂停只影响本次进程运行周期；重新启动 `wcenter` 后始终处于启用状态。暂停期间快捷键仍由 wcenter 持有。

`status` 会输出类似：

```text
running (active)
trigger: Ctrl+Alt+C
autostart: off
```

退出码约定：

- `0`：成功、幂等操作成功，或检测到已有实例。
- `1`：无法连接实例、快捷键注册失败或运行操作失败。
- `2`：命令行参数错误。

## 托盘

托盘菜单固定使用英文标签，并只包含：

- `Pause` 或 `Resume`
- `Autostart`
- `Quit`

左键或右键点击图标都只打开菜单，不会隐式执行居中。退出只结束当前进程，不会删除已开启的自启条目。

## 自启

自启条目固定为 `${XDG_CONFIG_HOME:-~/.config}/autostart/wcenter.desktop`，菜单和 CLI 的状态都从该文件的实际内容读取：只有存在、是有效的桌面应用条目并且带有唯一一次 `X-Wcenter-Managed=true` 标记时才算开启。固定路径上若有非 wcenter 管理的文件，程序不会覆盖或删除它。

启用时，`Exec=` 使用当前可执行文件的绝对路径。移动二进制后应重新切换自启，否则旧条目可能失效。程序不会安装系统级服务，也不会删除二进制时自动清理自启文件。

## 日志

诊断信息同时写入标准错误和 `${XDG_STATE_HOME:-~/.local/state}/wcenter/wcenter.log`。日志使用本地时间，记录生命周期、固定 Trigger 的注册与结果、窗口 ID、原始/目标坐标、跳过原因以及 X11、D-Bus、托盘、自启和日志错误；不会记录窗口标题、应用名称或其他按键。

当前日志在写入下一条消息会超过 1 MiB 时，旧文件轮转为 `wcenter.log.1`，只保留这一份旧日志。日志目录不可写时程序继续居中，信息仍写入标准错误。

构建完整 tray 支持需要 GTK 3 与 Ayatana AppIndicator 的开发文件；当前主机缺少系统 pkg-config metadata 时，开发与验收使用了 `/tmp` 中解包的 Ubuntu 22.04 开发包 sysroot，不把该临时路径写入仓库。正常的 Ubuntu 22.04 开发环境应安装 `libgtk-3-dev` 与 `libayatana-appindicator3-dev`。

## 验证状态

以下行为已由自动测试与隔离桌面验收确认：

- 真实二进制在私有 Xvfb + session D-Bus 中完成普通窗口居中、保持尺寸、Pause/Resume、Quit、重复启动、占用 Trigger 失败和无实例控制失败。
- 隔离 GNOME Shell 42.9/Mutter X11 中，GTK、Chromium 风格普通客户端与 WezTerm 窗口经真实 `Ctrl+Alt+C` 居中且尺寸不变；有外框时中心误差为 0 px。
- 同一隔离会话中，顶部栏和左侧 Dock 将工作区收缩为 `(70,27,1210,997)`，GTK/终端居中目标使用该工作区，而非 `(0,0,1280,1024)` 的整屏中心。
- 真实 Chrome app window 在隔离会话中启动即最大化，被记录为 `Maximized` 并跳过，未取消最大化或改变尺寸；最小化窗口在 Mutter 中发布 `_NET_WM_STATE_HIDDEN`，真实 Trigger 因无当前窗口而静默跳过。
- 合成 X11 验收覆盖 normal、maximized、fullscreen、hidden、desktop、Dock、dialog、client-geometry fallback、超大窗口等量溢出、负坐标工作区，以及下一次 Trigger 重新读取工作区和桌面。
- StatusNotifier host 存在时托盘注册并可通过真实 StatusNotifier/dbusmenu D-Bus 调用执行 Pause/Resume/Autostart/Quit；host 缺失时警告并继续核心/CLI；host 运行中消失后不动态恢复。
- Autostart、日志轮转/失败降级、D-Bus 单实例和 Trigger 重放结论均有自动测试。

以下事项未在本次环境完全验证或需要目标机复核：

- 当前主机是 TurboVNC/Xvnc 上的 GNOME 42.9/Mutter，而不是物理 Ubuntu/Xorg；未在真实物理 Xorg 上重复键盘 grab、装饰和焦点行为。
- 隔离 GNOME Shell 刚就绪时立即启动 wcenter 已成功进入 active 并注册 Trigger；仍需要在实体登录会话确认 Autostart 与 Mutter 的实际启动顺序。
- GNOME/Mutter 测试使用私有嵌套 GNOME Shell；真实 GNOME 托盘图标的左/右键点击和桌面登录 Autostart 启动未人工操作。托盘菜单项通过 StatusNotifier/dbusmenu 真实 DBus 调用验证。
- Chromium/Electron 普通窗口的几何路径由受控 Chromium 风格 X11 客户端覆盖；真实 Chrome app window 本次只产生了“启动即最大化并跳过”样例，未取得其非最大化居中样例。
- 「切换桌面」在合成 X11 中通过改变 `_NET_CURRENT_DESKTOP` 和对应 per-desktop 工作区验证；GNOME 实体 workspace/display-layout 切换仍属于目标机验收。显示器布局变化通过运行中替换 `_NET_WORKAREA`/`_GTK_WORKAREAS_D0` 证明下一次 Trigger 会重新读取，但没有热插拔物理显示器。
- 独立多显示器与 GNOME 特定 `_GTK_WORKAREAS_D<n>` 到 monitor 的完整映射未做实体验收；单逻辑屏幕是当前可靠支持范围。

## 已知限制

- `Ctrl+Alt+C` 通过 X11 grab 注册。MVP 不保证焦点应用也能收到该快捷键；快捷键已被其他 X11 客户端占用时启动失败，并在标准错误与日志中报告，不会自动重试或改用其他按键。
- `ReplayKeyboard` 隔离实验未通过：独立目标进程未收到被 grab 的 `c`，只收到 Ctrl/Alt，未满足恰好一次应用按键要求。因此保留 `AsyncKeyboard` 的独占式输入语义；详见 [ADR-0003](docs/adr/0003-keep-trigger-input-non-replaying.md)。公开契约仍不保证焦点应用收到 `Ctrl+Alt+C`。
- 没有 frame extents 时，使用客户端绝对几何计算中心；GNOME 合成器绘制的阴影不纳入验收。
- 单一逻辑屏幕是可靠验收范围。独立多显示器会按窗口与工作区的交集选择目标，但不能保证 GNOME 特定布局完全正确。
- `_GTK_WORKAREAS_D<n>` 的已验证格式是 `CARDINAL[4] = x,y,w,h`；缺失或格式无效时回退到当前桌面的 `_NET_WORKAREA`。
- 托盘宿主在运行中消失时不会动态恢复；重新启动进程时才会再次尝试注册。

详细行为、几何算法和验收标准见 [MVP 规格](docs/specs/mvp.md)。
