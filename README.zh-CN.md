# wcenter

![wcenter 标志](docs/assets/wcenter.svg)

在 Windows 11 和 Ubuntu X11 上按 Ctrl+Alt+C，一键居中当前窗口，保持窗口大小不变。

[English](README.md) · 简体中文

wcenter 在后台运行。按下快捷键，当前窗口就会移到工作区中央，避开任务栏、面板和 Dock 预留的空间。
如果窗口横跨两块屏幕，wcenter 会选择与窗口重叠面积更大的工作区。

## 目录

- [安装](#安装)
  - [依赖](#依赖)
  - [Windows 11](#windows-11)
  - [Ubuntu X11](#ubuntu-x11)
- [使用](#使用)
  - [命令行](#命令行)
- [支持范围](#支持范围)
- [故障排查](#故障排查)
- [参与贡献](#参与贡献)
- [许可证](#许可证)

## 安装

### 依赖

- **Windows 11 x64** — 安装 Visual Studio C++ 生成工具、Windows SDK 和
  [rustup](https://rustup.rs/)，选择 x64 MSVC 工具链。
- **Ubuntu 22.04 x86_64** — 登录时选择「Ubuntu on Xorg」，运行
  `echo "$XDG_SESSION_TYPE"` 确认输出为 `x11`。运行 wcenter 需要兼容 EWMH
  的窗口管理器和会话 D-Bus。GNOME 上的托盘图标还需要 `gnome-shell-extension-appindicator`。

### Windows 11

下载并解压当前版本的源码，或使用本地已有的仓库。在仓库根目录打开 PowerShell，编译可执行文件。

```powershell
rustup toolchain install 1.85.0 --profile minimal
cargo +1.85.0 build --locked --release --bin wcenter
```

在资源管理器中双击 `target\release\wcenter.exe` 启动。启动后可在任务栏通知区域找到 wcenter 图标。

### Ubuntu X11

从 [GitHub Releases](https://github.com/HryGan404/wcenter/releases) 下载同一版本的
`.deb` 和 `SHA256SUMS`。在下载目录中校验文件并安装软件包。下面以 0.1.1 为例。

```bash
sha256sum -c SHA256SUMS && sudo apt install ./wcenter_0.1.1_amd64.deb
```

从应用菜单启动 wcenter，或在终端运行 `wcenter`。

## 使用

选中一个普通应用窗口，把它拖到屏幕一侧，按下 <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>C</kbd>。
窗口会移到工作区中央。每次按键只移动一次，之后仍可自由拖动窗口。

wcenter 只处理可见且允许移动的普通应用窗口。最大化、全屏、最小化的窗口以及菜单和对话框都会留在原位。

在托盘菜单中，选择 **Pause** 暂停居中，选择 **Resume** 恢复，勾选 **Autostart** 开启登录自启，
选择 **Quit** 退出。暂停期间快捷键仍由 wcenter 占用，重启程序后自动恢复居中功能。

### 命令行

启动 wcenter 后，另开一个终端即可查看状态、开启登录自启。在 Windows 上，请在仓库根目录执行以下命令。

```powershell
.\target\release\wcenter.exe status
.\target\release\wcenter.exe autostart on
```

在 Ubuntu 上，直接使用安装好的命令。

```bash
wcenter status
wcenter autostart on
```

| 参数 | 作用 |
| --- | --- |
| 无参数 | 启动 wcenter，已有实例运行时直接退出 |
| `status` | 查看运行状态、快捷键和登录自启设置 |
| `pause` / `resume` | 暂停或恢复窗口居中 |
| `autostart on` / `autostart off` | 开启或关闭登录自启 |
| `autostart status` | 查看登录自启设置 |
| `quit` | 退出当前实例 |
| `--version` | 查看版本，无需启动实例 |

登录自启会记录可执行文件的绝对路径。移动程序或卸载 deb 前，请在程序运行时用
`autostart off` 关闭自启。移动后，从新位置启动程序，再按需开启自启。

## 支持范围

当前稳定版暂不支持 Windows 11 x64，请使用 [Windows 源码构建](#windows-11)。
[deb 包](#ubuntu-x11)适用于 Ubuntu 22.04 x86_64 的 X11 会话。暂不支持 Wayland 和 macOS。

## 故障排查

如果 wcenter 无法启动，请检查其他应用是否占用了固定快捷键 `Ctrl+Alt+C`。
如果按键后窗口没有移动，请确认 `status` 输出为 `running (active)`，再用未最大化的普通窗口试一次。

日志会记录快捷键冲突和跳过窗口的原因，不记录窗口标题或应用名称。

| 桌面平台 | 日志路径 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\wcenter\logs\wcenter.log` |
| Ubuntu | `${XDG_STATE_HOME:-$HOME/.local/state}/wcenter/wcenter.log` |

## 参与贡献

欢迎在 [GitHub Issues](https://github.com/HryGan404/wcenter/issues) 提问或报告问题。
如遇窗口定位问题，请附上桌面环境、显示器布局和复现步骤。

欢迎提交 Pull Request。提交信息请遵循 [Conventional Commits](https://www.conventionalcommits.org/)。
提交前请按[开发验证指南](docs/verification.md)安装依赖，在 Windows 或 Ubuntu 上运行 `python scripts/verify.py`。

## 许可证

[MIT](LICENSE) © 2026 HryGan404。
