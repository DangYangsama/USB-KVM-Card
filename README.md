# USB KVM Card

基于 **CH582F** 的 USB KVM 方案：目标电脑的画面通过 HDMI 采集卡进入本机，本机的键盘和鼠标经 CH582F 固件以标准 USB HID 设备注入目标电脑。

- `Firmware/` — CH582F 固件（C + PlatformIO）
- `Client/` — Windows 桌面客户端（Rust + egui）

## 功能

**客户端**

- 枚举并连接 UVC 采集设备，选择分辨率、帧率与像素格式（Auto / MJPEG / YUYV / NV12）。
- Fit / Stretch 两种画面显示模式，实时 FPS 统计，一键截图。
- 绝对坐标鼠标、滚轮与键盘转发；默认 `F12` 释放鼠标，窗口失焦时自动释放。
- 预设快捷键、自定义组合键、文本输入（可选择适合 BIOS/UEFI 的慢速节奏）。
- 查询键盘 LED（Num / Caps / Scroll）、切换 USB 数据通道、重启 MCU。
- 深色 / 浅色主题，配置自动保存。

**固件**

- CH582F @ 60 MHz，双 USB 端口：控制端（厂商 HID）+ 被控端（键盘 / 绝对坐标鼠标）。
- 10 字节命令协议，支持键盘、鼠标、LED、复位、WS2812B 灯珠与 USB 切换。
- UART1 115200 调试日志；可选硬件 USB 数据切换。

## 快速开始

### 1. 固件

需要 [PlatformIO](https://platformio.org/)。

```bash
cd Firmware
pio run
# 连接 WCH-Link 等下载器后烧录：
pio run -t upload
```

### 2. 客户端

需要 Windows 10/11 与 [Rust](https://rustup.rs/)。`Client/rust-toolchain.toml` 固定使用 Rust 1.100.1，首次构建时 rustup 会自动安装。

```bash
cd Client
cargo run --release -p kvm-desktop
```

生成的程序为 `Client/target/release/usb-kvm-card.exe`。

## 使用

1. 目标机 HDMI 输出接入 USB 采集卡，采集卡接入本机。
2. CH582F 的控制端 USB 接入本机，被控端 USB 接入目标机。
3. 启动客户端，在左上角选择采集设备；连接成功后点击 **Start control**。
4. 移动鼠标、输入键盘即可操作目标机；按 `F12`（可在设置中修改）退出控制。
5. 快捷键、文本发送与 USB 切换位于右侧面板和 **Controls** 菜单。

## 目录结构

```text
.
├── Firmware/                  CH582F 固件
│   ├── src/                   USB、KVM 协议与板级代码
│   └── include/
├── Client/                    Rust workspace
│   ├── crates/kvm-core/       协议、键鼠状态机、几何与配置（无 UI/OS 依赖）
│   ├── crates/kvm-ui/         egui 界面与交互
│   └── crates/kvm-desktop/    Windows 入口：HID、视频采集、配置持久化
└── .github/workflows/         Windows CI（fmt、clippy、测试、wasm 检查）
```

## 协议与硬件

| USB 端口 | VID:PID | 用途 |
| --- | --- | --- |
| 控制端 | `413D:2107` | 厂商 HID（Usage Page `0xFF00`），接收 10 字节命令 |
| 被控端 | `413D:2108` | 键盘 + 绝对坐标鼠标，供目标机识别 |

命令字节：`1` 键盘、`2` 鼠标、`3` 键盘 LED、`4` MCU 复位、`5` WS2812B、`6` USB 切换。完整定义见 `Client/crates/kvm-core/src/protocol.rs` 与 `Firmware/src/kvm.c`。

板级引脚：WS2812B 数据 `PA13`；USB 切换 `PB4`（电源）、`PB7`（选择）、`PA12`（使能）；UART1 调试波特率 `115200`。

## 配置

客户端配置保存在：

```text
%APPDATA%\USB-KVM-Card\config.json
```

若文件无法解析，客户端会保留备份并使用默认配置。设置对话框中可导入 / 导出 JSON，或导入旧版 YAML 配置。

## 开发

```bash
cd Client
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p kvm-core -p kvm-ui --target wasm32-unknown-unknown
```

## 说明

- 客户端目前仅支持 Windows（HID 与 Media Foundation 采集）。
- 采集卡需被系统识别为标准 UVC 设备；可用的分辨率与帧率取决于采集卡。
- 文本输入按 US-QWERTY 布局发送，不受支持的字符会在发送前提示。
- 当前版本：`1.0.0`。
