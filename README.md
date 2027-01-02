# USB KVM Card

基于 **CH582F** 的 USB KVM 方案：目标电脑的画面通过 HDMI 采集卡进入本机，本机的键盘和鼠标经 CH582F 固件以标准 USB HID 设备注入目标电脑。

- `Firmware/` — CH582F 固件（C + PlatformIO）
- `Client/` — 桌面端（Windows 原生）与网页端（WebAssembly 跨平台）客户端（Rust + egui）
- `MS2109/` — MS2109 采集芯片 EEPROM 固件（`ms2109-pro.bin`）

## 功能

**客户端**

- 枚举并连接 UVC 采集设备，选择分辨率、帧率与像素格式（桌面端支持 Auto / MJPEG / YUYV / NV12；网页端通过 WebGL2 零拷贝纹理直传画面）。
- 桌面端（Windows 原生 WASAPI）与网页端（Web Audio）均支持采集卡 USB 音频监听与工具栏一键静音/开启开关（默认静音，关闭回声消除/降噪/自动增益以保留原声，支持自动匹配或手动切换音频输入设备）。
- Fit / Stretch 两种画面显示模式，实时 FPS 统计；支持**快速截图（免弹窗自动保存到指定目录）**、**一键复制截图到剪贴板**与传统弹窗另存为（右键截图按钮或在设置中可切换默认行为与保存目录）。
- **音视频录屏**：网页端基于浏览器原生 `MediaRecorder` 零依赖录制音视频流（自动导出 MP4 / WebM）；桌面端基于 Windows Media Foundation 原生编码导出 H.264 + AAC MP4，支持录屏时同步收录采集卡音频，适合复现装机与启动故障过程。
- 绝对坐标鼠标、滚轮与键盘转发；默认 `F12` 释放鼠标，窗口失焦时自动释放。
- 控制期间接管本机键盘：桌面端使用低级键盘钩子，网页端在控制态拦截浏览器快捷键并在全屏下联动 `Keyboard Lock` 锁定系统快捷键。
- **鼠标 Boot / Report 双模**：`Auto` 按目标机实际协议自动切换；BIOS/UEFI 下使用相对指针并锁定本机光标（网页端使用 Pointer Lock + `unadjustedMovement`），桌面下使用绝对坐标；也可手动强制任一模式。
- 相对模式支持灵敏度调节、亚像素累加与大幅位移拆包，无视频信号时仍可盲控目标机。
- 预设快捷键、自定义组合键、文本输入（可选择适合 BIOS/UEFI 的慢速节奏）。
- 查询键盘 LED（Num / Caps / Scroll）、切换 USB 数据通道、重启 MCU。
- 深色 / 浅色主题，配置自动保存，桌面版与网页版 `config.json` 可互相导入导出。
- 界面支持简体中文与 English，首次启动为中文；工具栏的 **EN / 中** 按钮或 **设置 → 界面 → 语言** 可即时切换，选择会写入配置。

**固件**

- CH582F @ 60 MHz，双 USB 端口：控制端（厂商 HID）+ 被控端（键盘 / 相对鼠标 / 绝对鼠标复合设备）。
- `IF1` 为无 Report ID 的 4 字节 Boot 超集相对鼠标（`03/01/02`，`[buttons, dx, dy, wheel]`），`IF2` 为 6 字节 Report 绝对鼠标（`03/00/00`）。
- 按接口隔离 HID 状态，支持 `GET/SET_PROTOCOL`、`GET/SET_IDLE`、`GET_REPORT`，复位与重新配置默认回到 Report 协议。
- 10 字节命令协议，支持键盘、相对/绝对鼠标、鼠标配置查询、LED、复位、WS2812B 灯珠与 USB 切换。
- 可选 `Dual / BootOnly / AbsOnly` 受控侧拓扑，切换时仅重新枚举被控端 USB，控制端全程在线；拓扑可写入 DataFlash 掉电保存。
- UART1 115200 调试日志；HW Rev 2 硬件 USB 数据切换（双 LM73100 + TS3USB221A 冷切换与掉电保护）。
- PA13 WS2812B 自治灯效：目标机状态呼吸、键鼠唤醒彩虹及锁定键 / USB 切换 / 拓扑重枚举提示。

## 快速开始

### 1. 固件

需要 [PlatformIO](https://platformio.org/)。默认构建环境为 **`ch582f`**（HW Rev 2 硬件，默认 `-DKVM_USB_CONTROLLER_PORT=2`；如需调换 USB1/USB2 角色可在 `platformio.ini` 中将 `KVM_USB_CONTROLLER_PORT` 改为 `1`）：

```bash
cd Firmware
pio run
# 连接 WCH-Link 等下载器后烧录：
pio run -t upload
```

### 2. 桌面端客户端（Windows）

需要 Windows 10/11 与 [Rust](https://rustup.rs/)。`Client/rust-toolchain.toml` 固定使用 Rust 1.100.1，首次构建时 rustup 会自动安装。

```bash
cd Client
cargo run --release -p kvm-desktop
```

生成的程序为 `Client/target/release/usb-kvm-card.exe`。

不想装 Rust 的话，可以直接从 [Releases](../../releases) 下载打包好的 `usb-kvm-card-vX.Y.Z.exe`：单文件、免安装、无需管理员权限；它没有代码签名，首次运行可能出现 SmartScreen 提示，选择「仍要运行」即可。

### 3. 网页端客户端（跨平台免安装：Windows / macOS / Linux / ChromeOS）

网页端为纯静态 WebAssembly 应用，复用 `kvm-core` 与 `kvm-ui`，通过 **WebHID + WebGL2 零拷贝视频 + Web Audio** 直接访问硬件，无需安装驱动或后台服务（支持安装为 PWA 独立窗口）。

- **浏览器要求**：桌面版 Chromium 内核浏览器（Chrome / Edge / Brave / Opera）；需在安全上下文（`https://` 或 `http://localhost` / `http://127.0.0.1`）下打开（Firefox / Safari 暂不支持 WebHID）。
- **在线版（GitHub Pages）**：直接打开 https://dangyangsama.github.io/USB-KVM-Card/ 即可使用（首次连接在右侧卡片点击「选择并连接 KVM 设备」授权 `413D:2107`）。
- **离线静态包**：从 [Releases](../../releases) 下载 `usb-kvm-card-web-vX.Y.Z.zip`，解压后在目录内启动本地静态服务（切勿直接双击 `file://` 打开）：
  ```bash
  python3 -m http.server 8080 --bind 127.0.0.1
  # 或使用 Node.js：
  npx serve -l 8080 .
  ```
  然后用 Chrome / Edge 访问 `http://127.0.0.1:8080`。
- **本地开发构建**：安装 [Trunk](https://trunkrs.dev/) 后运行：
  ```bash
  cd Client/crates/kvm-web
  trunk serve
  ```

### 4. MS2109 采集芯片固件

`MS2109/ms2109-pro.bin` 是烧录给 MS2109 HDMI 采集芯片的 2 KB EEPROM 固件，来自 [matiaspl/ms2109-pro](https://github.com/matiaspl/ms2109-pro) 的 commit [`01307307acbf5ee5aa6a49ae6ad1de27dfd1b817`](https://github.com/matiaspl/ms2109-pro/commit/01307307acbf5ee5aa6a49ae6ad1de27dfd1b817)。

### 5. HW Rev 2 硬件自环测试工具（Windows）

`Client/crates/kvm-selftest` 是面向 HW Rev 2 量产固件的单机自环测试 CLI（`kvm-selftest.exe`），覆盖双 `CH334F` 枚举、HDMI 视音频闭环、双口 HID 键鼠与 LED、PER USB 1 GiB 无缓冲双侧压测、`U8 (LM73100)` 防倒灌、WS2812B 四色自检、DataFlash 跨复位持久化与可选 UART1 启动校验：

```powershell
cd Client
cargo build --release -p kvm-selftest
.\target\release\kvm-selftest.exe --board-id REV2-001
```

## 使用

1. 目标机 HDMI 输出接入 USB 采集卡，采集卡接入本机。
2. CH582F 的控制端 USB 接入本机，被控端 USB 接入目标机。
3. 启动客户端（网页端首次需点击「选择并连接 KVM 设备」完成 WebHID 授权），在左上角选择采集设备；连接成功后点击 **开始控制**（Start control）。
4. 移动鼠标、输入键盘即可操作目标机；按 `F12`（可在设置中修改）退出控制。网页端建议切换全屏以启用 `Keyboard Lock` 锁定系统快捷键，并可点击工具栏扬声器图标一键开启/静音采集卡音频监听。
5. 目标机进入 BIOS/UEFI 时，固件会上报 `SET_PROTOCOL(0)`，`Auto` 模式自动切换为相对指针并锁定本机光标；按 `F12` 释放。桌面环境下自动回到绝对坐标。
6. 快捷键、文本发送与 USB 切换位于右侧面板和 **控制**（Controls）菜单；鼠标模式与受控侧拓扑在右侧 **鼠标**（Mouse）行和设置对话框中调整。
7. 切换界面语言：点击右上角 **EN**（英文）或 **中**（中文）按钮，或在 **设置 → 界面 → 语言** 中选择；默认中文。

## 目录结构

```text
.
├── Firmware/                  CH582F 固件
│   ├── src/                   USB、KVM 协议与板级代码
│   └── include/
├── Client/                    Rust workspace
│   ├── crates/kvm-core/       协议、键鼠状态机、几何与配置（无 UI/OS 依赖）
│   ├── crates/kvm-ui/         egui 界面与交互
│   ├── crates/kvm-desktop/    Windows 桌面入口：hidapi、Media Foundation 采集、本地持久化
│   ├── crates/kvm-web/        浏览器 WebAssembly 入口：WebHID、WebGL2 零拷贝视频、音频监听、PWA
│   └── crates/kvm-selftest/   HW Rev 2 单机 PCB 硬件自环测试工具（Windows CLI，`kvm-selftest.exe`）
├── MS2109/                    MS2109 采集芯片 EEPROM 固件（ms2109-pro.bin）
└── .github/workflows/         CI（client.yml）、GitHub Pages（web-pages.yml）与打 tag 发版（release.yml）
```

## 协议与硬件

| USB 端口 | VID:PID | 用途 |
| --- | --- | --- |
| 控制端 | `413D:2107` | 厂商 HID（Usage Page `0xFF00`），接收 10 字节命令 |
| 被控端 | `413D:2108` | 键盘 + 相对鼠标 + 绝对鼠标（`bcdDevice` 随拓扑变化） |

被控端接口：

| 接口 | 角色 | Class / SubClass / Protocol | 端点 | 报文 |
| --- | --- | --- | --- | --- |
| `IF0` | Boot 键盘 | `03 / 01 / 01` | `EP1 IN` | 8 字节 |
| `IF1` | Boot/Report 相对鼠标 | `03 / 01 / 02` | `EP2 IN` | 4 字节 `[buttons, dx, dy, wheel]` |
| `IF2` | Report 绝对鼠标 | `03 / 00 / 00` | `EP3 IN` | 6 字节 `[buttons, x16, y16, wheel]` |

命令字节：`1` 键盘、`2` 绝对鼠标、`3` 键盘 LED、`4` MCU 复位、`5` WS2812B、`6` USB 切换、`7` 相对鼠标、`8` 鼠标配置。完整定义见 `Client/crates/kvm-core/src/protocol.rs` 与 `Firmware/src/kvm.c`。

`CMD_MOUSE_CFG (8)` 帧：`B[2]=0x00` 查询，`B[2]=0x01` 设置（`B[3]=topology`, `B[4]=flags`），应答 `B[2]=0x80`, `B[3]=topology`, `B[4]=flags`, `B[5]=mouse_proto`, `B[6]=kb_proto`, `B[7]=configured`。`topology`：`0` Dual、`1` BootOnly、`2` AbsOnly；`flags`：`bit0` Boot 模式只发 3 字节，`bit1` 写入 DataFlash。

`CMD_USB_SWITCH (6)` 帧：`B[2]=0` 断开、`1` 控制端（Master）、`2` 被控端（Slave）、`3` 查询。状态帧 `B[2]=3`, `B[3]=power`, `B[4]=select`, `B[5]=enable`, `B[6]=2`（`hw_rev`，HW Rev 2）, `B[7]=hw_flags`（`bit0` `PA4`/`U6`、`bit1` `PA5`/`U8`、`bit2` `PB4` 消抖 `SLV_VBUS`、`bit3` `busy`、`bit4` `cooldown`）、`B[8]=state_cfg`（`bits 0..1` `target_mode`、`bits 2..4` `fsm_phase`、`bits 5..7` 预留 `t2_preset`）、`B[9]=diag`（`bits 0..3` `last_error`：`0=OK, 1=NO_SLAVE_VBUS, 2=BUSY, 3=SLV_VBUS_LOST, 4=INVALID_ARG`；`bits 4..7` 4-bit 递增 `event_seq`），且状态变化、拒切与掉电保护时由固件主动推送。

板级引脚（HW Rev 2）：
- 公共：WS2812B 数据 `PA13`；UART1 调试口 `PA8`/`PA9`（波特率 `115200`）。
- USB 与 PER 切换：双 `CH334F` 端口默认映射为 `USB2`（`PB13/PB12`）控制端、`USB1`（`PB11/PB10`）被控端（可通过 `-DKVM_USB_CONTROLLER_PORT` 配置）；PER USB 切换使用 `PA4`（`U6`/`MST_VBUS` 理想二极管使能）、`PA5`（`U8`/`SLV_VBUS` 使能）、`PA14`（`U4 TS3USB221A S`）、`PA15`（`U4 OE#`）、`PB4`（`SLV_VBUS` 1:1 分压浮空输入检测）。采用 Break-Before-Make 冷切换（`T1=10 ms / T2=200 ms / T3=30 ms / T4=350 ms`）与 `PB4` 20 ms 消抖掉电安全断开保护。

### WS2812B 灯效

- L1：未枚举时琥珀色 2.8 秒呼吸，已配置后休眠为紫色 4 秒呼吸，Boot 协议为青色 2.2 秒呼吸，Report 协议为冰蓝色 2.8 秒呼吸；四种状态的呼吸最低点均完全熄灭。
- L2：模式 D，键盘状态变化、鼠标移动 / 点击 / 滚轮唤醒匀速彩虹，每 16 ms 色相加 2；停止操作 1.5 秒后用 300 ms 渐变回 L1，重复的静止报文不会续亮。
- L3：Caps Lock 开启薄荷绿四闪、关闭珊瑚红四闪（均降低饱和度，避免纯绿 / 纯红），每次亮 128 ms、间隔灭 112 ms，总长 848 ms；Num Lock 保持开启暖金双闪、关闭冰蓝单闪。USB 通道切至控制端青色双闪、被控端翠绿双闪、断开红色渐暗，拒切或运行期掉电保护为红色快速三闪（亮 60 ms / 灭 60 ms × 3，总长 300 ms）；拓扑重枚举期间紫色快闪，成功后翠绿单闪；Ctrl + Alt + Del 红蓝短脉冲。
- 三层共用 HSV 峰值亮度 `100` 和 Gamma 2.2 校正，呼吸 / 渐隐仍按包络变化；上电稳定 100 ms 后有约半秒的彩虹自检。
- 保持原有 `CMD_PIXEL (5)` 的 `G,R,B` 原始字节语义，异步更新并静态覆盖自治灯效直到复位；不解析额外模式 / 亮度 / 持久化字段，也不修改客户端。
- 发送器驻留 SRAM，保留并恢复中断使能状态，帧后至少保持低电平 300 µs；相同颜色不重复发送。

## 配置

桌面端配置保存在：

```text
%APPDATA%\USB-KVM-Card\config.json
```

网页端配置保存在浏览器的 `localStorage`（`usb-kvm-card.config`）。若配置无法解析或版本高于当前客户端，两端都会自动保留备份并使用默认配置。设置对话框中可导入 / 导出 JSON，桌面版与网页版 `config.json` 完全互通。

界面语言保存在 `interface.language`，取值为 `"chinese"`（默认）或 `"english"`。也可以直接在界面中切换，无需手动编辑 JSON。

## 开发

固件主机单测（VS x64 开发者命令提示符，在仓库根目录执行；产物写入固件构建目录）：

```bat
cl /nologo /std:c11 /W4 /wd4244 /I Firmware\tests\stubs /I Firmware\include Firmware\tests\test_led_fx.c Firmware\src\led_fx.c /Fo:Firmware\.pio\ /Fe:Firmware\.pio\test_led_fx.exe
Firmware\.pio\test_led_fx.exe

cl /nologo /std:c11 /W4 /wd4244 /I Firmware\tests\stubs /I Firmware\include Firmware\tests\test_usb_switch.c Firmware\src\usb_switch.c /Fo:Firmware\.pio\ /Fe:Firmware\.pio\test_usb_switch.exe
Firmware\.pio\test_usb_switch.exe
```

```bash
cd Client
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p kvm-core -p kvm-ui -p kvm-web --target wasm32-unknown-unknown
cargo clippy -p kvm-web --target wasm32-unknown-unknown -- -D warnings
```

网页端本地调试（`Client/crates/kvm-web`）：

```bash
trunk serve
```

## 发版

推一个与 `Client/Cargo.toml` 中 workspace 版本一致的 tag，`release.yml` 会同时编译 Windows release 版 exe 与跨平台网页端离线静态压缩包并挂到对应的 Release 上（GitHub Pages 在线版会在 `main` 分支的 `Client/**` 改动推送时由 `web-pages.yml` 自动更新）：

```bash
git tag v2.2.0       # 必须等于 Client/Cargo.toml 的版本号
git push origin v2.2.0
```

tag 与版本号不一致时工作流会在上传前失败；`v2.2.0-beta.1` 这类带 `-` 的 tag 会发布为 pre-release。产物包括 `usb-kvm-card-vX.Y.Z.exe`（未签名）与 `usb-kvm-card-web-vX.Y.Z.zip`。

## 说明

- 桌面客户端（`kvm-desktop`）支持 Windows（HID 与 Media Foundation 采集）；网页端（`kvm-web`）支持 Windows / macOS / Linux / ChromeOS 上的桌面版 Chromium 浏览器（Chrome / Edge / Brave / Opera）。
- 采集卡需被系统识别为标准 UVC 设备；可用的分辨率与帧率取决于采集卡。
- 文本输入按 US-QWERTY 布局发送，不受支持的字符会在发送前提示。
- Windows 按 `VID + PID + bcdDevice` 缓存复合设备布局；固件会随受控侧拓扑递增 `bcdDevice`（Dual `0x0200` / BootOnly `0x0201` / AbsOnly `0x0202`），无需手动删除设备。
- 相对鼠标依赖本方案的新固件；客户端连续三次查询不到鼠标配置时会自动降级为绝对模式并提示升级固件。
- 当前版本：`2.2.0`。

## 致谢

本项目在设计与实现过程中参考了开源项目 [Jackadminx/KVM-Card-Mini](https://github.com/Jackadminx/KVM-Card-Mini) 的整体方案、通信协议与基础固件，特此向原作者表示感谢。
