# Wcenter MVP 规格

状态：功能已在集成分支实现；隔离 Xvfb 与隔离 GNOME 42/Mutter X11 验收通过。物理 Ubuntu/Xorg、真实托盘宿主交互、登录会话 Autostart 和独立多显示器仍待目标机验证，因此本文件第 13 节的 MVP 完成定义尚未全部满足。
目标环境：Ubuntu 22.04、GNOME 42、Xorg、EWMH/X11。  
领域词汇：[GLOSSARY.md](../../GLOSSARY.md)。

## 1. 产品目标

`wcenter` 是一个常驻桌面的 X11 小工具。用户按一次固定快捷键 `Ctrl+Alt+C` 后，当前窗口保持尺寸不变，并被移动到其目标**工作区**中心。

首版优先验证窗口定位、快捷键和桌面驻留能力，不建设跨平台抽象、配置系统或发布流程。

## 2. 运行前提与启动

### RUNTIME-01：平台检查

进程必须连接到 X11 `DISPLAY`。Wayland 会话不在支持范围内。根窗口至少必须提供：

- `_NET_ACTIVE_WINDOW`
- `_NET_WORKAREA`
- `_NET_MOVERESIZE_WINDOW`

缺少硬性 EWMH 能力、无法连接 X server、无法连接当前用户 D-Bus session bus，或快捷键注册失败时，启动失败、写标准错误和日志，并以退出码 `1` 结束。

`_GTK_WORKAREAS`、`_NET_FRAME_EXTENTS` 和 `_GTK_FRAME_EXTENTS` 是可选能力，存在时才使用。

### RUNTIME-02：单实例

核心实例通过当前用户 session bus 上的唯一服务名声明所有权。启动顺序为：

1. 检测预期服务名是否已由有效实例持有。
2. 已持有时输出 `wcenter is already running`，退出码 `0`，不抓取按键、不写自启、不再初始化托盘。
3. 未持有时取得服务名，再注册快捷键和初始化托盘。
4. 后续初始化失败时释放服务名并结束进程。

不使用 PID 文件或额外 lock file。进程崩溃后由 D-Bus 自动释放名称。

建议稳定控制地址：

```text
bus:       org.wcenter.Wcenter
path:      /org/wcenter/Wcenter
interface: org.wcenter.Control1
```

控制接口只暴露暂停、恢复、查询状态、设置自启和退出。不得暴露居中动作，居中只能由固定快捷键触发。

### RUNTIME-03：生命周期

- 每次进程启动都处于启用状态；暂停状态不跨进程保留。
- 暂停期间继续持有快捷键 grab，但不执行窗口动作。
- `Quit` 释放快捷键 grab、注销 D-Bus 名称并结束进程。
- 自启条目与进程生命周期独立；`Quit` 不改变是否自启。
- 普通操作失败不弹通知，只写日志；CLI 操作仍通过文本和退出码报告结果。

## 3. 快捷键契约

### TRIGGER-01：固定触发

- 快捷键固定为 `Ctrl+Alt+C`。
- 每次按下即触发一次，不要求连按，不设置计时窗口。
- 不提供快捷键、按下次数或连击间隔配置。
- `Caps Lock` 和 `Num Lock` 的常见 modifier 组合必须能识别同一快捷键。
- 通过 X11 `XGrabKey` 在根窗口注册，不使用 GNOME `move-to-center` 或 GSettings 自定义快捷键作为动作实现。

### TRIGGER-02：冲突与失败

- 注册时发生 `BadAccess` 或等价错误，视为快捷键冲突。
- 启动错误只报告 `failed to register Ctrl+Alt+C (the shortcut may already be in use)` 或等价措辞，不推测占用者。
- 启动失败后不自动重试，不自动更换按键。
- 不做桌面快捷键数据库的主动冲突扫描。

### TRIGGER-03：暂停

暂停不释放 grab。基础实现收到事件后应立即结束被动 grab 并丢弃本次动作；是否把输入继续分发给焦点应用取决于重放实验结果。其用户可见语义是：`Ctrl+Alt+C` 在暂停时不会居中窗口。

### TRIGGER-04：事件重放实验

MVP 的公开契约不保证焦点应用同时收到 `Ctrl+Alt+C`。隔离实验已完成，结论记录在 [ADR-0003](../adr/0003-keep-trigger-input-non-replaying.md)：当前 X11 环境不启用重放，继续使用 `XAllowEvents(AsyncKeyboard)`。

实验事实：

- 无 grab 时，独立测试窗口收到 Ctrl、Alt、`c` 各一次 press/release。
- 有 grab 时，`AsyncKeyboard` 与 `ReplayKeyboard` 均只让测试窗口收到 Ctrl/Alt，未收到 grabbed `c`。
- wcenter 在 active 下每次接受 press 恰好居中一次，paused 下不居中。
- 连续触发未产生反馈循环，Ctrl/Alt/`c` 均能释放。

维护约束：

- 继续使用非重放语义，只保留固定 X11 grab 这一个公开 Trigger 路径。
- allow-events 失败只写日志，daemon 继续运行。
- 若未来希望启用重放，必须先用两个独立进程重新证明应用恰好收到一次 Trigger、wcenter 恰好居中一次、暂停只转发不居中、无反馈循环和卡键，并新增 ADR。不得借此增加 D-Bus、CLI 或托盘居中入口。
- 无论采用哪种输入语义，暂停状态都不得执行居中。

## 4. 目标窗口

按下快捷键时立即读取 `_NET_ACTIVE_WINDOW`，不延迟、不追踪历史焦点。若当前窗口是 wcenter 自身，静默跳过。

一个窗口只有同时满足以下条件才是**可居中窗口**：

- 位于 `_NET_CLIENT_LIST` 中，是顶层客户端窗口。
- 窗口已映射且不是 `_NET_WM_STATE_HIDDEN`。
- 窗口类型为 `_NET_WM_WINDOW_TYPE_NORMAL`；按 EWMH 语义，缺少类型时可视为普通窗口。显式包含 `NORMAL` 时，还可同时包含唯一的兼容类型 `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE`。
- `_NET_WM_ALLOWED_ACTIONS` 明确包含 `_NET_WM_ACTION_MOVE`。
- 不包含 `_NET_WM_STATE_MAXIMIZED_HORZ`、`_NET_WM_STATE_MAXIMIZED_VERT` 或 `_NET_WM_STATE_FULLSCREEN`。
- 不是 `_NET_WM_WINDOW_TYPE_DESKTOP`、`DOCK`、`TOOLBAR`、`MENU`、`UTILITY`、`SPLASH`、`DIALOG`、`DROPDOWN_MENU`、`POPUP_MENU`、`TOOLTIP`、`NOTIFICATION`、`COMBO` 或 `DND`。
- 除 `NORMAL` 和上述 `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE` 兼容类型外，不包含未知类型；`_KDE_NET_WM_WINDOW_TYPE_OVERRIDE` 单独出现不构成普通窗口。

条件不满足时静默跳过，并在日志中记录原因。不取消最大化、不切换到其他工作区、不寻找上一个焦点窗口。

## 5. 工作区与几何

### GEO-01：实时读取

每次触发都必须重新读取当前桌面、窗口位置/尺寸、frame extents 和工作区。不得缓存启动时的显示布局或面板布局。

### GEO-02：工作区来源

1. 若 `_GTK_WORKAREAS` 存在、格式已验证有效，并且能可靠映射到逻辑显示器工作区，则使用每屏工作区候选。
2. 否则读取 `_NET_WORKAREA` 中当前桌面对应的矩形，作为唯一回退工作区。

`_NET_WORKAREA` 是每桌面一个矩形，不得假定它天然按物理显示器拆分。`_GTK_WORKAREAS` 的数据布局必须在实现前通过 X11 探针确认；格式未知或项目无法通过验证时，不得猜测解析。

工作区必须已排除顶部栏、Dock 等占用区域。目标是工作区中心，不是整个显示器中心。

### GEO-03：目标工作区选择

对每个候选工作区，计算它与窗口外框的交集面积，选择面积最大的候选。

若交集为零或出现并列，优先使用环境可明确识别的逻辑主工作区；如果无法明确识别，则按候选属性的稳定顺序选择第一个，并在日志中记录使用了回退。该选择只用于独立多显示器尽力兼容，不扩大单逻辑屏幕的承诺。

### GEO-04：外框

外框读取优先级：

1. `_NET_FRAME_EXTENTS`，格式为 `[left, right, top, bottom]`。
2. `_GTK_FRAME_EXTENTS`，格式相同。
3. 两者都缺失时，直接使用客户端绝对几何。

存在 extents 时：

```text
outer_x = client_x - left
outer_y = client_y - top
outer_w = client_w + left + right
outer_h = client_h + top + bottom
```

### GEO-05：位置公式

工作区使用 `(wa_x, wa_y, wa_w, wa_h)`，外框使用 `(outer_w, outer_h)`。目标外框左上角为：

```text
target_x = wa_x + floor((wa_w - outer_w) / 2)
target_y = wa_y + floor((wa_h - outer_h) / 2)
```

要求：

- 使用整数向下取整，不使用 float。
- 允许负坐标；工作区或显示器位于负坐标时仍按公式计算。
- 窗口大于工作区时仍按中心对齐，允许等量溢出到两侧或上下方，不夹紧、不缩放。
- 通过 EWMH `_NET_MOVERESIZE_WINDOW` 请求移动，保持窗口宽度和高度不变。
- 坐标必须换算成该消息的客户端/外框语义后发送；最终可观察结果是外框中心与工作区中心对齐。
- 外部 `wmctrl` 或 `xdotool` 只能用于测试对照，不能成为运行时依赖。

当没有 frame extents 时，以 `xwininfo` 等可观察的客户端绝对几何作为外框回退，不补猜 GNOME 装饰尺寸。

## 6. 托盘

### TRAY-01：协议与菜单

使用 StatusNotifierItem/AppIndicator 协议。菜单固定为三项英文标签：

```text
Pause        (active 时；paused 时改为 Resume)
Autostart    (复选状态来自实际文件)
Quit
```

- 左键和右键都只打开菜单，不直接居中或切换暂停。
- 不提供 `Center now` 或状态/设置窗口。
- 不显示成功、失败或普通跳过通知。

### TRAY-02：宿主缺失

启动时若找不到 StatusNotifierWatcher/Host：

- 写标准错误和日志警告。
- 继续启动核心功能、快捷键和 D-Bus 控制。
- 不弹窗、不把托盘缺失视为启动失败。

运行中宿主消失时不动态重建托盘；进程重启后再尝试注册。

## 7. 自启

### AUTO-01：文件与默认值

- 自启默认关闭。
- 路径固定为 `${XDG_CONFIG_HOME:-~/.config}/autostart/wcenter.desktop`。
- 设置状态以该文件实际存在、内容有效且带有 `X-Wcenter-Managed=true` 标记为准，不单独持久化意图。
- 只实现桌面会话级自启，不创建 systemd 系统服务。

### AUTO-02：写入规则

启用时：

1. 检查当前可执行文件路径存在且可执行。
2. 原子写入 managed autostart 条目。
3. `Exec=` 使用带正确引用的当前可执行文件绝对路径。
4. 使用例如 `X-Wcenter-Managed=true` 标记所有权。

禁用时只删除由 wcenter 管理的固定文件。若固定路径已有无法识别为 wcenter 管理的文件，不得覆盖或删除；保持原状态并写日志。

写入或删除失败时，菜单状态仍从文件实际内容读取，并记录错误。不尝试系统级安装。移动可执行文件不会自动更新已有自启条目。

## 8. CLI

### CLI-01：入口

稳定入口只有 6 个顶层入口：

```text
wcenter
wcenter pause
wcenter resume
wcenter status
wcenter quit
wcenter autostart on|off|status
```

`wcenter` 是启动入口；`pause`、`resume`、`status`、`quit` 和 `autostart` 是控制入口。控制命令必须连接当前会话已有实例；实例不存在时返回 `1`。控制命令不得为了执行操作而启动第二个核心实例。

### CLI-02：输出

`status` 固定输出：

```text
running (active|paused)
trigger: Ctrl+Alt+C
autostart: on|off
```

`pause`、`resume` 和自启切换为幂等操作，成功时返回 `0`。`quit` 请求被接受并完成连接返回后返回 `0`。首版不承诺 JSON 输出。

### CLI-03：退出码

- `0`：成功、幂等操作成功，或普通启动检测到已有实例。
- `1`：快捷键注册、D-Bus 连接、状态查询、自启操作或退出请求失败。
- `2`：命令行参数错误。

不得提供绕过固定快捷键的 `center` 子命令。

## 9. 日志

### LOG-01：位置与轮转

- 同时写标准错误和 `${XDG_STATE_HOME:-~/.local/state}/wcenter/wcenter.log`。
- 时间使用本地时间。
- 当前日志和旧日志的单文件上限均为 1 MiB（1,048,576 字节）。
- 只保留当前 `wcenter.log` 和一份 `wcenter.log.1`。
- 写入会导致当前文件超限时，先以原子或等价安全方式把当前文件替换为 `wcenter.log.1`，再创建新文件写入。
- 不创建时间戳归档，不保留更多历史。

### LOG-02：内容

至少记录：

- 启动、退出和暂停/恢复状态变化。
- 固定快捷键名称及注册成功/失败。
- 每次 Trigger 的当前窗口 ID、原坐标和目标坐标。
- 静默跳过的原因。
- X11、D-Bus、托盘、自启和日志操作错误。

不得记录窗口标题、应用名称或用户输入的其他按键。固定快捷键名称属于应用配置，可以记录。

日志目录或文件不可写时，核心功能继续运行并只写标准错误；日志故障本身不得阻止窗口居中。

## 10. 架构

MVP 为 Rust 单可执行程序：

- `x11rb`：X11、EWMH 属性、`XGrabKey` 和窗口移动。
- GTK 3 + Ayatana AppIndicator：StatusNotifierItem/AppIndicator 托盘。
- session D-Bus：单实例和控制接口。
- Rust 原生文件/日志能力：XDG Autostart 和轮转日志。

实现应将平台相关部分与纯几何/状态逻辑分离，至少形成窗口系统适配、触发状态、工作区选择、自启和日志边界，便于未来增加其他平台，但首版不得声称已经支持其他平台。

详见 [ADR-0001](../adr/0001-use-x11-ewmh-for-centering.md) 和 [ADR-0002](../adr/0002-use-x11-grab-for-the-fixed-trigger.md)。

## 11. 测试与验收

### TEST-01：自动测试

以下纯逻辑必须有单元测试，不要求 CI：

- 工作区候选交集面积、并列、零交集和回退。
- 居中公式的向下取整、负坐标、窗口大于工作区和等量溢出。
- frame extents 存在与缺失时的外框计算。
- 窗口类型、state 和 allowed action 的资格判断。
- 启用/暂停状态转换与幂等操作。
- D-Bus 控制命令到内部动作的映射。
- 自启文件创建、删除、拒绝覆盖无关文件及失败保持状态。
- 日志达到 1 MiB 后的单旧档轮转。

### TEST-02：本机手动矩阵

在 Ubuntu GNOME/Xorg 上至少验证：

- GTK/GNOME 应用、Electron/Chromium 类应用和终端各一个普通窗口。
- 按一次 `Ctrl+Alt+C` 后窗口不改变尺寸并居中。
- 最大化、全屏和最小化窗口静默跳过。
- 顶部栏和 Dock 不纳入中心；窗口中心落在 `_NET_WORKAREA` 描述的工作区内。
- 窗口大于工作区时两侧/上下等量溢出。
- 不设置 frame extents 的窗口按客户端几何验收。
- 暂停时快捷键不移动窗口，恢复后重新生效。
- 重复启动只保留一个实例。
- 菜单中的暂停/恢复、自启和退出生效。
- 无托盘宿主时核心和 CLI 仍可用。
- 模拟快捷键被占用时启动失败。
- 当前窗口不是可居中窗口时静默跳过。
- 跨桌面切换和显示布局变化后，下一次 Trigger 使用实时工作区。

可使用合成 X11 测试窗口覆盖“大于工作区”的边界。独立多显示器应做手动尽力验证，但单逻辑屏幕是阻塞验收条件。

### TEST-03：精度

- 有外框 extents 时，外框中心与工作区中心误差不超过 2 px。
- 无外框 extents 时，客户端绝对几何中心与工作区中心误差不超过 2 px。
- 合成器阴影、圆角和视觉装饰不纳入误差评估。
- 每个样例在日志中记录原坐标和目标坐标，便于复核。

### TEST-04：快捷键重放探针

使用相互独立的测试进程记录按键事件。已提交的隔离测试锁定当前决议：

- active 时测试窗口收到 0 次 Trigger，wcenter 每次 press 恰好居中一次。
- paused 时测试窗口收到 0 次 Trigger，窗口完全不移动。
- 连续三次触发得到三次居中，不产生额外反馈，且所有注入修饰键与 `c` 都释放。
- 未来若重放实验通过并改变 ADR，此测试也必须同时改为断言测试窗口恰好收到一次 Trigger press/release；不能只放宽现有断言。

该探针继续作为维护门禁，不是 MVP 的公开功能承诺。

## 12. 已知限制

- 不保证应用同时收到快捷键。
- 不支持 Wayland 或其他平台。
- 不提供快捷键、次数、计时窗口或自定义动作。
- 没有设置窗口、状态窗口、通知或菜单中的立即居中。
- 快捷键冲突不会自动重试或备用。
- 多逻辑显示器和 GNOME 特定工作区几何为尽力兼容。
- `_GTK_WORKAREAS_D<n>` 的 `CARDINAL[4] = x,y,w,h` 格式已在隔离 Xvfb 与 GNOME/Mutter 环境中探测；独立显示器到对应 work area 的完整映射仍未在目标机确认。
- 托盘宿主缺失时没有图形图标，也没有动态恢复。
- 无安装器；删除二进制不会自动关闭自启。

## 13. MVP 完成定义

只有满足以下全部条件，MVP 才算完成。当前实现尚未全部满足这些条件：

1. 源码可在 Ubuntu 22.04/GNOME 42/Xorg 环境构建；构建机需安装 GTK 3 和 Ayatana AppIndicator 开发包。
2. 单元测试通过。
3. `wcenter` 启动、单实例、快捷键居中、暂停/恢复、退出、自启和日志均通过手动验收。
4. 托盘存在时菜单可用；托盘宿主缺失时降级路径可用。
5. 窗口移动精度满足 TEST-03。
6. 重放实验已得出明确结论；无论成功或失败，都不改变本规格的公开快捷键契约。
