# 老沙按键宏（keysender）

KDE Wayland / Windows 上的游戏按键宏工具：按配置好的序列向游戏窗口反复
发送按键与鼠标点击，全局热键开关，可限定只在目标窗口聚焦时发送。
旧暗黑3「老沙」按键宏的 Rust 重写。

> 注意：本项目大量使用 AI 工具；另外作者因工作原因已完全转向 Linux，
> Windows 环境没有实测，遇到问题欢迎反馈。

![单个窗口的界面：左半边暗色主题、右半边亮色主题，中间红色分界线与滑杆手柄，像 before/after 对比](assets/readme-themes.png)

## 能做什么

- **序列**：多个配置并列（标签页），一个配置里多条序列。
  - 循环模式：步骤表——按键、随后等待、按住时长、随机延迟——循环执行；
  - 按住模式：单个键（或鼠标键）在发送开启期间一直按住。
- **全局热键**：多个触发方式并行，如 `F3|F9|mouse4`。键盘触发注册为系统
  全局快捷键，鼠标触发在物理鼠标上监听——游戏拿到焦点时也灵。
- **独立快捷键**：每条序列卡片上有一个圆点（开 / 关开关）和独立快捷键
  输入框：圆点点击可临时关掉某条序列，设置了独立快捷键（如 `F5`）后在
  游戏里按它也切同一个开关。序列仍受全局热键控制，宏开启时被关掉的序列
  不执行；关掉的状态写进配置文件，重启后保持，整组卡片灰掉禁用。不同序
  列可以共用同一个键，但不能与全局热键重复。
- **目标窗口**：配置 `window` 后，只在标题或类名匹配它的窗口聚焦时发送。
- **快速暂停**：左键双击后暂停发送几秒，不用关掉宏也能喘口气。
- **随机延迟**：每步触发前重抽一个 `[0, N]` 秒的随机数，节奏不会均匀得
  像机器人。
- **界面**：暗 / 亮主题一键切换、accent 色可配、中英文界面、底部日志
  面板；配置文件路径做成头部按钮，点击换文件，悬停看完整路径。窗口标题
  为本地化程序名、署名与版本号，如「老沙按键宏 - By Oldsand v0.2.0」。

## 平台实现

操作系统接缝全部收在 `src/platform/` 里，engine 与界面不感知平台：

| | Linux（KDE Wayland） | Windows |
| --- | --- | --- |
| 注入按键 | uinput 虚拟键盘鼠标 | `SendInput`（带扫描码，读扫描码的游戏也收得到） |
| 监听物理鼠标 | evdev 直读 `/dev/input` | Raw Input（`WM_INPUT`） |
| 全局热键 | KWin 脚本（D-Bus）快捷键 | `RegisterHotKey` |
| 窗口焦点 | KWin 脚本上报焦点变化 | 轮询前台窗口 |
| 选文件对话框 | kdialog / zenity | 系统打开文件对话框 |
| 单实例 | D-Bus 名占用 | 命名互斥体 |

Linux 需要两样权限：用户对 `/dev/uinput` 可写（例如 udev 规则
`KERNEL=="uinput", TAG+="uaccess"`），对 `/dev/input` 可读（例如在
`input` 组里）。注入走虚拟设备，合成器把它当真实硬件，游戏照常收到。

Windows 后端按同一接口实现，`cargo check` / `cargo clippy --target
x86_64-pc-windows-msvc` 零告警；键名表带单元测试，在 Windows 侧运行。

## 运行

```sh
cargo build --release                  # 产物在 target/release/keysender
cargo run --release                    # 用当前目录的 oskeyhelper.toml
cargo run --release -- 别的.toml       # 指定配置文件
```

配置只找当前目录：没有就以一套空配置启动，退出时把 `oskeyhelper.toml`
写到当前目录，下次就有得载入了。暗 / 亮的主题选择与游戏配置分开记，
放在 `~/.config/keysender`（Windows 是 `%APPDATA%\keysender`）。

一份可以直接用的配置：

```toml
hotkey = "F3|mouse4"       # 全局开关，多个触发方式并行
window = "Diablo IV"       # 目标窗口：标题或类名含它才发送
require_focus = true
hold = 0.05                # 默认按住时长（秒）
quick_pause = 2.0          # 左键双击后暂停的秒数，0 关闭
double_click = 0.3         # 双击判定：两次点击的最大间隔

[[configs]]                # 一个配置一个标签页
name = "老沙刷怪"

[[configs.keys]]           # 一条序列一张卡片
name = "站桩输出"
steps = [
  { key = "1", wait = 0.31 },
  { key = "shift+3", wait = 1.0, hold = 0.1, random_delay = 0.2 },
]

[[configs.keys]]
name = "捡装备"
mode = "hold"              # 发送期间一直按住 lmb
steps = [{ key = "lmb" }]

[[configs.keys]]
name = "独立爆发"
independent_key = "F5"     # 二级开关：点圆点或按此键关掉 / 恢复这条序列
# off = true               # 关掉的状态会写进文件，重启后保持
steps = [
  { key = "q", wait = 0.2 },
]
```

键名：`a`-`z`、`0`-`9`、`F1`-`F24`、常见别名（`escape`、`return`、
`pgup`…）、小键盘（`kp_1`…）、标点（`minus`、`slash`…）、鼠标（`lmb`、
`rmb`、`mmb`、`mouse4`、`mouse5`）、修饰键 `shift` / `ctrl` / `alt` /
`super`。顶层 `[[keys]]` 也认：直接在顶层写键位的文件会变成一个无名
配置。

界面上「应用并保存」会校验表单、把运行中的引擎切过去（原本开着发送就保
持开着）并重写文件；手写文件里的注释不保留。

## 目录

| 文件 | |
| --- | --- |
| `src/keys.rs` | 键名 / 鼠标名的语法：拆分组合、热键与按住键的规则 |
| `src/config.rs` | TOML 配置、校验、保存 |
| `src/lang.rs` + `lang/*.toml` | 界面语言；配置里 `language = "en"`（默认）或 `"zh"` |
| `src/engine.rs` | 序列 / 按住线程、鼠标策略、运行状态 |
| `src/platform/` | 平台接缝：`linux/`（uinput、evdev、KWin）与 `windows/`（SendInput、Raw Input、RegisterHotKey） |
| `src/ui.rs` | 窗口 |

`cargo test` 里有一个测试把真实配置经 uinput 发出去再读回来；用户读不了
`/dev/input` 下的虚拟设备时（比如不在 `input` 组）它会自行跳过。

## 开发环境

qwen4-35b-a3b + basalt + opencode
