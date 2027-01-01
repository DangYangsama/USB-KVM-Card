//! English source strings key the Chinese table; unknown keys fall back to English.

use std::collections::HashMap;
use std::sync::LazyLock;

use kvm_core::config::LanguagePref;
use kvm_core::plan::{TextPlanError, MAX_TEXT_CHARS};
use kvm_core::{Chord, LinkState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lang(LanguagePref);

impl Lang {
    pub const CHINESE: Self = Self(LanguagePref::Chinese);
    pub const ENGLISH: Self = Self(LanguagePref::English);

    pub const fn new(pref: LanguagePref) -> Self {
        Self(pref)
    }

    pub const fn pref(self) -> LanguagePref {
        self.0
    }

    /// Translate one interface string; unknown keys stay English.
    pub fn t(self, english: &'static str) -> &'static str {
        match self.0 {
            LanguagePref::English => english,
            LanguagePref::Chinese => zh(english),
        }
    }
}

/// Chinese table lookup that falls back to the English key.
fn zh(english: &'static str) -> &'static str {
    ZH_MAP.get(english).copied().unwrap_or(english)
}

static ZH_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| ZH_TABLE.iter().copied().collect());

static ZH_TABLE: &[(&str, &str)] = &[
    ("USB KVM control", "USB KVM 控制"),
    ("Full screen (F11)", "全屏 (F11)"),
    ("Settings", "设置"),
    ("Send text", "发送文本"),
    ("Custom chord", "自定义组合键"),
    ("Configuration imported", "配置已导入"),
    ("Reboot MCU", "重启 MCU"),
    ("Show or hide the control panel", "显示或隐藏控制面板"),
    ("Save a screenshot of the video", "保存当前画面截图"),
    ("Switch language", "切换语言"),
    ("Language", "语言"),
    ("No video device", "无视频设备"),
    ("CAPTURE DEVICE", "采集设备"),
    ("No capture device found", "未发现采集设备"),
    ("Refresh device list", "刷新设备列表"),
    ("Disconnect video", "断开视频"),
    (
        "Resize window to the video (1:1)",
        "按视频原始尺寸调整窗口 (1:1)",
    ),
    ("Controls", "控制"),
    ("Local tools", "本机工具"),
    ("On-screen keyboard", "屏幕键盘"),
    ("Calculator", "计算器"),
    ("Snipping tool", "截图工具"),
    ("Notepad", "记事本"),
    ("Start remote control", "开始远程控制"),
    ("Stop remote control", "停止远程控制"),
    ("Custom chord…", "自定义组合键…"),
    ("Send text…", "发送文本…"),
    ("Keyboard LEDs…", "键盘指示灯…"),
    ("USB data switch…", "USB 数据切换…"),
    ("Reload keyboard / mouse", "重新加载键盘 / 鼠标"),
    ("Release all keys", "释放所有按键"),
    ("Reboot MCU…", "重启 MCU…"),
    ("All keys released", "已释放所有按键"),
    ("Close", "关闭"),
    ("Cancel", "取消"),
    ("Apply", "应用"),
    ("Done", "完成"),
    ("Clear", "清除"),
    ("Paste", "粘贴"),
    ("Send", "发送"),
    ("Capture", "录制"),
    ("Cancel task", "取消任务"),
    ("Start control", "开始控制"),
    ("Stop", "停止"),
    ("Stop control", "停止控制"),
    ("Reconnect keyboard / mouse", "重新连接键盘 / 鼠标"),
    ("Controlling", "控制中"),
    ("Not controlling", "未在控制"),
    ("Paused", "已暂停"),
    ("Relative pointer, cursor locked", "相对指针，光标已锁定"),
    ("Use the stop button to release", "可用停止按钮释放"),
    (
        "Start control to forward keyboard and mouse",
        "开始控制以转发键盘和鼠标",
    ),
    ("An input task owns the keyboard", "输入任务正在占用键盘"),
    ("A dialog is taking local input", "对话框正在接收本机输入"),
    ("Bring this window to the front", "请将本窗口切到前台"),
    ("Connect a video device first", "请先连接视频设备"),
    (
        "Keyboard/mouse device is not ready",
        "键盘/鼠标设备尚未就绪",
    ),
    ("Mouse", "鼠标"),
    (
        "Absolute on the desktop, relative in BIOS/UEFI",
        "桌面下使用绝对坐标，BIOS/UEFI 下使用相对指针",
    ),
    ("Report-protocol absolute pointer", "Report 协议绝对指针"),
    (
        "Boot/Report relative pointer with a locked cursor",
        "Boot/Report 协议相对指针，并锁定本机光标",
    ),
    (
        "switching the controlled USB topology…",
        "正在切换受控端 USB 拓扑…",
    ),
    (
        "absolute only · this firmware has no relative mode",
        "仅绝对模式 · 此固件不支持相对模式",
    ),
    ("target USB ready", "目标端 USB 已就绪"),
    ("target USB not configured", "目标端 USB 未配置"),
    ("Not queried yet", "尚未查询"),
    ("Reading…", "读取中…"),
    ("sending input task", "正在发送输入任务"),
    ("local input", "本机输入"),
    ("window unfocused", "窗口未聚焦"),
    ("no video", "无视频"),
    ("device error", "设备错误"),
    ("Shortcuts", "快捷键"),
    ("This preset has no chord yet", "此预设尚未设置组合键"),
    ("Keyboard LEDs", "键盘指示灯"),
    ("Num Lock", "数字锁定"),
    ("Caps Lock", "大写锁定"),
    ("Scroll Lock", "滚动锁定"),
    ("ON", "开"),
    ("off", "关"),
    ("USB data switch", "USB 数据切换"),
    ("Host", "本机"),
    ("Target", "目标机"),
    ("Off", "断开"),
    ("Reading the current state…", "正在读取当前状态…"),
    ("Target online", "目标机已连接"),
    ("Target offline", "目标机未连接"),
    ("Target USB detected", "已检测到目标机接入"),
    ("Cooling down…", "冷却中…"),
    ("Switching (power reset)…", "正在切换（断电复位）…"),
    (
        "Target not detected (USB2 disconnected or powered off)",
        "未检测到目标机（USB2 未插线或目标机已关机）",
    ),
    (
        "Target not connected; cannot switch to Target",
        "目标机未连接，无法切换到目标机",
    ),
    (
        "USB switch is busy or cooling down; please retry shortly",
        "USB 切换正忙或处于冷却期，请稍后重试",
    ),
    (
        "Target USB power lost: shared USB port safely disconnected",
        "目标机 USB 掉电：共享 USB 口已安全断开",
    ),
    (
        "Switches the board's shared USB data port (for example a flash drive) between this \
         computer (Host), the controlled one (Target), or neither. The emulated keyboard and \
         mouse always stay connected to the controlled computer. The switch is confirmed with a \
         follow-up query.",
        "把板卡上共享的 USB 数据口（例如 U 盘）切换到本机、目标机或两端断开。模拟的键盘和鼠标\
         始终连接在目标机上。切换后会再次查询以确认结果。",
    ),
    (
        "This computer owns the shared USB port",
        "共享 USB 口连接到本机",
    ),
    (
        "The controlled computer owns the shared USB port",
        "共享 USB 口连接到目标机",
    ),
    (
        "The shared USB port is detached from both sides",
        "共享 USB 口与两端均已断开",
    ),
    ("Reading the current mode…", "正在读取当前模式…"),
    ("Select a mode", "请选择模式"),
    ("USB switch was not confirmed", "USB 切换未确认"),
    ("the target re-enumerated", "目标机已重新枚举"),
    ("waiting for the target", "等待目标机"),
    ("Opening video device", "正在打开视频设备"),
    ("The capture device is starting", "采集设备正在启动"),
    ("Video device error", "视频设备错误"),
    ("No video signal", "无视频信号"),
    ("Choose a capture device to begin", "选择一个采集设备开始"),
    ("Choose capture device", "选择采集设备"),
    ("LIVE", "实时"),
    ("CONTROL OFF", "控制关闭"),
    ("Control paused", "控制已暂停"),
    ("Click the video to start controlling", "点击画面开始控制"),
    ("Video", "视频"),
    ("Keyboard", "键盘"),
    ("configured", "已配置"),
    ("Firmware mouse state unknown", "固件鼠标状态未知"),
    ("Connected", "已连接"),
    ("Disconnected", "已断开"),
    ("Connecting", "连接中"),
    ("Ready", "就绪"),
    ("Keyboard and mouse ready", "键盘和鼠标已就绪"),
    ("connected", "已连接"),
    ("No video device is connected", "未连接视频设备"),
    ("No video frame to capture yet", "暂无可截取的视频画面"),
    ("Clipboard is empty or unavailable", "剪贴板为空或不可用"),
    (
        "Target uses the Report protocol: absolute pointer enabled.",
        "目标机使用 Report 协议：已启用绝对指针。",
    ),
    (
        "Target uses the Boot mouse protocol: relative pointer enabled. The local cursor is \
         locked while controlling; press F12 to release it.",
        "目标机使用 Boot 鼠标协议：已启用相对指针。控制期间本机光标将被锁定；按 F12 释放。",
    ),
    (
        "Six keys are already held; the new key was not sent",
        "已按住六个按键，新按键未发送",
    ),
    (
        "This firmware has no relative mouse interface; update the firmware to use it",
        "此固件没有相对鼠标接口，请升级固件后使用",
    ),
    (
        "The controlled mouse has no relative interface in this topology",
        "当前拓扑下受控端鼠标没有相对接口",
    ),
    (
        "The controlled mouse has no absolute interface in this topology",
        "当前拓扑下受控端鼠标没有绝对接口",
    ),
    (
        "Keyboard/mouse device is not connected",
        "键盘/鼠标设备未连接",
    ),
    (
        "The mouse topology change was not confirmed",
        "鼠标拓扑修改未确认",
    ),
    (
        "MCU reset requested; reconnecting…",
        "已请求复位 MCU，正在重新连接…",
    ),
    (
        "Another input task is still running",
        "另一个输入任务仍在运行",
    ),
    (
        "This firmware cannot report mouse modes. Relative mode needs a firmware update; \
         absolute control still works.",
        "此固件无法报告鼠标模式。相对模式需要升级固件；绝对控制仍可正常使用。",
    ),
    ("Device", "设备"),
    ("Not selected", "未选择"),
    ("Mode", "模式"),
    ("Highest available", "最高可用"),
    ("Reading the device's modes…", "正在读取设备支持的模式…"),
    ("This device reported no modes", "此设备未报告任何模式"),
    ("Select a capture device first", "请先选择采集设备"),
    (
        "That mode list belongs to another device",
        "该模式列表属于其他设备",
    ),
    ("Running now", "当前运行"),
    ("Format", "格式"),
    ("Scaling", "缩放"),
    (
        "Connect the capture device on start",
        "启动时自动连接采集设备",
    ),
    ("Control", "控制"),
    ("Stop control key", "停止控制按键"),
    (
        "Start control when the video connects",
        "视频连接后自动开始控制",
    ),
    (
        "Release keys when the window loses focus",
        "窗口失去焦点时释放按键",
    ),
    ("Ignore OS auto repeat", "忽略系统按键重复"),
    (
        "Sync Caps / Num Lock with this computer on control",
        "进入控制态时自动同步本机 Caps / Num Lock",
    ),
    ("Mouse mode", "鼠标模式"),
    ("Relative sensitivity", "相对灵敏度"),
    (
        "Auto uses absolute coordinates on the desktop and switches to a locked relative \
         pointer when the target enters BIOS/UEFI Boot protocol. Relative mode also works \
         without video.",
        "自动模式在桌面下使用绝对坐标，并在目标机进入 BIOS/UEFI Boot 协议时切换为锁定的相对\
         指针。相对模式在没有视频信号时也可使用。",
    ),
    ("Controlled USB topology", "受控端 USB 拓扑"),
    (
        "Boot mode sends exactly 3 bytes (legacy BIOS workaround)",
        "Boot 模式仅发送 3 字节（旧版 BIOS 兼容）",
    ),
    ("Remember the topology on the card", "将拓扑记忆到板卡"),
    (
        "re-enumerating the controlled USB…",
        "正在重新枚举受控端 USB…",
    ),
    ("Current topology is unknown", "当前拓扑未知"),
    ("Apply topology", "应用拓扑"),
    (
        "Every key here is observed as a physical key, including the right Ctrl key. Moving \
         the pointer off the video also stops forwarding.",
        "这里的每个按键都按物理键识别，包括右 Ctrl。把指针移出画面也会停止转发。",
    ),
    ("Shortcut presets", "快捷键预设"),
    ("Name", "名称"),
    ("Press keys…", "请按组合键…"),
    ("Delete this preset", "删除此预设"),
    ("Add preset", "添加预设"),
    ("Reset to defaults", "恢复默认"),
    ("Interface", "界面"),
    ("Theme", "主题"),
    ("Panel width", "面板宽度"),
    ("Show control panel", "显示控制面板"),
    ("Configuration file", "配置文件"),
    ("Export JSON…", "导出 JSON…"),
    ("Import JSON…", "导入 JSON…"),
    ("Settings applied", "设置已应用"),
    (
        "Characters are typed on a US layout. Newlines send Enter; everything else is \
         pre-checked before the first report is sent.",
        "字符按 US 键盘布局发送。换行会发送 Enter；其余字符在发出第一份报文前会先做检查。",
    ),
    (
        "Text to type on the remote computer",
        "要在目标机上输入的文本",
    ),
    (
        "Slow pace (for BIOS/UEFI and legacy systems)",
        "慢速节奏（适用于 BIOS/UEFI 和旧系统）",
    ),
    (
        "Auto-compensate when target Caps Lock is ON",
        "目标机开启 Caps Lock 时自动补偿大小写",
    ),
    (
        "Caps Lock is ON in the controlled computer: letter case will be compensated automatically.",
        "目标机的大写锁定已开启：发送时将自动补偿字母大小写。",
    ),
    (
        "Caps Lock is ON in the controlled computer: typed letters will arrive with inverted case.",
        "目标机的大写锁定已开启：输入的字母将出现大小写反转。",
    ),
    (
        "Target keyboard LED state unknown",
        "目标机键盘指示灯状态未知",
    ),
    (
        "Press the keys you want to send; modifiers are captured as modifiers. Use the key pad \
         for combinations Windows would intercept. Esc clears the chord.",
        "按下要发送的按键，修饰键会被识别为修饰键。对于 Windows 会截获的组合，请使用下方的\
         按键面板。按 Esc 可清空组合键。",
    ),
    (
        "Click a key the host would intercept. The physical key for these combinations is taken \
         by Windows before this window sees it.",
        "点击本机会截获的按键。这些组合的物理按键在窗口收到之前就被 Windows 拿走了。",
    ),
    (
        "Reported by the firmware, not by this computer; refreshed while this window is open.",
        "由固件报告，而非本机检测；此窗口打开期间会自动刷新。",
    ),
    (
        "The imported values are already applied and written to the new JSON configuration.",
        "导入的值已经应用，并写入了新的 JSON 配置。",
    ),
    ("Open settings", "打开设置"),
    (
        "The MCU restarts and the control interface disappears for a moment. Remote control \
         stops and every held key is released.",
        "MCU 将重启，控制接口会短暂消失。远程控制会停止，所有按住的按键都会被释放。",
    ),
    ("Absolute", "绝对"),
    ("Relative", "相对"),
    ("Auto", "自动"),
    ("Empty", "空"),
    ("Fit", "适应"),
    ("Stretch", "拉伸"),
    ("Dark", "深色"),
    ("Light", "浅色"),
    ("Dual (relative + absolute)", "双模（相对 + 绝对）"),
    ("Boot mouse only", "仅 Boot 鼠标"),
    ("Absolute mouse only", "仅绝对鼠标"),
    ("Controller", "控制端"),
    ("Controlled", "被控端"),
    ("Print Screen", "打印屏幕"),
    ("Esc", "Esc"),
    ("Right Ctrl", "右 Ctrl"),
    ("Disabled", "禁用"),
    ("Select & connect KVM device", "选择并连接 KVM 设备"),
    (
        "Enter full screen to lock system shortcuts",
        "切换全屏可锁定系统快捷键",
    ),
    (
        "Click the video to lock cursor for relative mouse",
        "点击画面锁定光标进入相对鼠标模式",
    ),
    ("Browser negotiated", "由浏览器自动协商"),
    ("Audio", "音频"),
    ("Audio device", "音频设备"),
    ("Auto (match capture card)", "自动（匹配采集卡）"),
    ("Monitoring volume", "监听音量"),
    ("Monitor capture audio", "监听采集卡音频"),
    ("Mute capture audio", "静音采集卡音频"),
    ("No audio input device found", "未发现音频输入设备"),
    ("Refresh audio devices", "刷新音频设备"),
    ("Monitoring", "监听中"),
    ("Muted", "已静音"),
    (
        "Capture audio starts muted by default. Use the toolbar speaker button to listen.",
        "采集卡音频默认静音，点击工具栏扬声器按钮可一键开启或关闭监听。",
    ),
    (
        "Right-click to choose an audio device",
        "右键可选择音频输入设备",
    ),
    ("Audio monitoring stopped", "已关闭音频监听"),
    (
        "WebHID requires a Chromium browser (Chrome / Edge)",
        "WebHID 需要 Chromium 内核浏览器（Chrome / Edge）",
    ),
    ("Quick save (no dialog)", "快速保存（免弹窗）"),
    ("Copy to clipboard", "复制到剪贴板"),
    ("Save dialog", "弹窗另存为"),
    ("MP4", "MP4"),
    ("WebM", "WebM"),
    ("Screenshot copied to clipboard", "截图已复制到剪贴板"),
    (
        "Quick screenshot (auto-save without dialog)",
        "快速截图（免弹窗自动保存）",
    ),
    ("Copy screenshot to clipboard", "一键复制截图到剪贴板"),
    ("Save screenshot as…", "截图另存为…"),
    (
        "Right-click for more screenshot options",
        "右键可切换模式或选择保存目录",
    ),
    ("Default click action", "默认点击行为"),
    ("Choose save folder…", "选择保存目录…"),
    ("Open save folder", "打开保存目录"),
    ("No video frame to record yet", "暂无可录制的视频画面"),
    ("Click to stop and save recording", "点击停止并保存录屏"),
    ("Record audio and video", "录制音视频"),
    (
        "Right-click for recording options",
        "右键可设置录屏音频与格式",
    ),
    ("Include capture audio", "同时录制采集卡音频"),
    (
        "Include capture audio when recording",
        "录屏时同时录制采集卡音频",
    ),
    ("Recording format", "录屏格式"),
    ("Capture & Recording", "截图与录屏"),
    ("Screenshot click", "截图按钮行为"),
    ("Save folder", "保存目录"),
    ("Open", "打开"),
    ("Reset", "恢复默认"),
    ("Choose…", "选择…"),
    ("Default (Pictures/KVM-Card)", "默认目录（图片/KVM-Card）"),
    (
        "Quick screenshots and recordings are saved automatically without a dialog into the folder above.",
        "快速截图与录屏文件将免弹窗自动保存到上述目录。",
    ),
    (
        "Recordings use the browser's native MediaRecorder and export as MP4 or WebM when stopped.",
        "网页端使用浏览器原生 MediaRecorder 录制音视频流，停止后自动导出为 MP4 或 WebM。",
    ),
];

impl Lang {
    fn choose(self, english: impl FnOnce() -> String, chinese: impl FnOnce() -> String) -> String {
        match self.0 {
            LanguagePref::English => english(),
            LanguagePref::Chinese => chinese(),
        }
    }

    pub fn video_line(self, summary: &str) -> String {
        self.choose(
            || format!("Video: {summary}"),
            || format!("视频：{summary}"),
        )
    }

    pub fn keyboard_mouse_line(self, message: &str) -> String {
        self.choose(
            || format!("Keyboard/mouse: {message}"),
            || format!("键盘/鼠标：{message}"),
        )
    }

    pub fn usb_path(self, path: &str) -> String {
        self.choose(
            || format!("USB path: {path}"),
            || format!("USB 通路：{path}"),
        )
    }

    pub fn controlled_topology(self, topology: &str, suffix: &str) -> String {
        self.choose(
            || format!("Controlled USB topology: {topology} ({suffix})"),
            || format!("受控端 USB 拓扑：{topology}（{suffix}）"),
        )
    }

    pub fn usb_switch_failed(self, message: &str) -> String {
        self.choose(
            || format!("USB switch failed: {message}"),
            || format!("USB 切换失败：{message}"),
        )
    }

    pub fn report_not_sent(self, message: &str) -> String {
        self.choose(
            || format!("Report not sent, control stopped: {message}"),
            || format!("报文未发送，控制已停止：{message}"),
        )
    }

    pub fn sent(self, sent: u32, total: u32) -> String {
        self.choose(
            || format!("Sent {sent}/{total}"),
            || format!("已发送 {sent}/{total}"),
        )
    }

    pub fn task_finished(self, sent: u32, total: u32) -> String {
        self.choose(
            || format!("Task finished ({sent}/{total})"),
            || format!("任务完成（{sent}/{total}）"),
        )
    }

    pub fn cancelled_after(self, sent: u32, total: u32) -> String {
        self.choose(
            || format!("Cancelled after {sent}/{total}"),
            || format!("已取消，发送 {sent}/{total}"),
        )
    }

    pub fn task_cancelled_after(self, sent: u32, total: u32) -> String {
        self.choose(
            || format!("Task cancelled after {sent}/{total}"),
            || format!("任务已取消，发送 {sent}/{total}"),
        )
    }

    pub fn task_failed(self, message: &str) -> String {
        self.choose(
            || format!("Task failed: {message}"),
            || format!("任务失败：{message}"),
        )
    }

    pub fn config_not_saved(self, message: &str) -> String {
        self.choose(
            || format!("Configuration not saved: {message}"),
            || format!("配置未保存：{message}"),
        )
    }

    pub fn saved(self, path: &str) -> String {
        self.choose(|| format!("Saved {path}"), || format!("已保存 {path}"))
    }

    pub fn screenshot(self, message: &str) -> String {
        self.choose(
            || format!("Screenshot: {message}"),
            || format!("截图：{message}"),
        )
    }

    pub fn switching_usb(self, topology: &str) -> String {
        self.choose(
            || format!("Switching the controlled USB to {topology}"),
            || format!("正在将受控端 USB 切换到 {topology}"),
        )
    }

    pub fn typing(self, characters: u32) -> String {
        self.choose(
            || format!("Typing {characters} character(s)"),
            || format!("正在输入 {characters} 个字符"),
        )
    }

    pub fn paused(self, reason: &str) -> String {
        self.choose(
            || format!("Paused · {reason}"),
            || format!("已暂停 · {reason}"),
        )
    }

    pub fn mouse_detail(self, mode: &str, protocol: &str, ready: &str) -> String {
        self.choose(
            || format!("{mode} · target {protocol} protocol · {ready}"),
            || format!("{mode} · 目标端 {protocol} 协议 · {ready}"),
        )
    }

    pub fn mouse_detail_unknown(self, mode: &str) -> String {
        self.choose(
            || format!("{mode} · firmware state unknown"),
            || format!("{mode} · 固件状态未知"),
        )
    }

    pub fn relative_locked_release(self, key: &str) -> String {
        self.choose(
            || format!("Relative pointer, cursor locked · press {key} to release"),
            || format!("相对指针，光标已锁定 · 按 {key} 释放"),
        )
    }

    pub fn press_key_to_release(self, key: &str) -> String {
        self.choose(
            || format!("Press {key} to release the mouse"),
            || format!("按 {key} 释放鼠标"),
        )
    }

    pub fn current(self, value: &str) -> String {
        self.choose(|| format!("Current: {value}"), || format!("当前：{value}"))
    }

    pub fn mouse_mode_chip(self, mode: &str) -> String {
        self.choose(|| format!("Mouse {mode}"), || format!("鼠标 {mode}"))
    }

    pub fn mouse_status_tip(
        self,
        topology: &str,
        ready: &str,
        mouse_protocol: &str,
        keyboard_protocol: &str,
    ) -> String {
        self.choose(
            || {
                format!(
                    "{topology} · {ready} · mouse {mouse_protocol}, keyboard {keyboard_protocol}"
                )
            },
            || format!("{topology} · {ready} · 鼠标 {mouse_protocol}，键盘 {keyboard_protocol}"),
        )
    }

    pub fn slots(self, count: usize) -> String {
        self.choose(|| format!("{count} slots"), || format!("{count} 个槽位"))
    }

    pub fn recording(self, name: &str) -> String {
        self.choose(
            || format!("Recording “{name}”"),
            || format!("正在录制“{name}”"),
        )
    }

    pub fn preset(self, number: usize) -> String {
        self.choose(|| format!("Preset {number}"), || format!("预设 {number}"))
    }

    pub fn current_target_mouse(self, topology: &str, protocol: &str) -> String {
        self.choose(
            || format!("Current: {topology} · target mouse {protocol}"),
            || format!("当前：{topology} · 目标端鼠标 {protocol}"),
        )
    }

    pub fn untypable(self, count: usize, preview: &str) -> String {
        self.choose(
            || format!("{count} character(s) cannot be typed: {preview}"),
            || format!("{count} 个字符无法输入：{preview}"),
        )
    }

    pub fn too_long(self, count: usize, limit: usize) -> String {
        self.choose(
            || format!("{count} characters, the limit is {limit}"),
            || format!("{count} 个字符，上限为 {limit}"),
        )
    }

    pub fn supported_chars(self, count: usize) -> String {
        self.choose(
            || format!("{count} supported character(s)"),
            || format!("{count} 个可用字符"),
        )
    }

    pub fn chord_modifiers(self, raw: u8, keys: usize) -> String {
        self.choose(
            || format!("modifiers {raw:#04X} · {keys} key(s)"),
            || format!("修饰键 {raw:#04X} · {keys} 个按键"),
        )
    }

    pub fn text_plan_error(self, error: &TextPlanError) -> String {
        match error {
            TextPlanError::Unsupported(chars) => self.choose(
                || {
                    format!(
                        "{} character(s) cannot be typed on a US keyboard",
                        chars.len()
                    )
                },
                || format!("{} 个字符无法用 US 键盘输入", chars.len()),
            ),
            TextPlanError::TooLong(len) => self.choose(
                || format!("The text is too long: {len} characters, the limit is {MAX_TEXT_CHARS}"),
                || format!("文本过长：{len} 个字符，上限为 {MAX_TEXT_CHARS}"),
            ),
        }
    }
    pub fn audio_line(self, message: &str) -> String {
        self.choose(
            || format!("Audio: {message}"),
            || format!("音频：{message}"),
        )
    }

    pub fn audio_monitoring_active(self, device: &str) -> String {
        self.choose(
            || format!("Audio monitoring ON · {device} (click to mute)"),
            || format!("音频监听已开启 · {device}（点击静音）"),
        )
    }

    pub fn target_lock_status(self, key: &str, state: &str) -> String {
        self.choose(
            || format!("Target {key}: {state}"),
            || format!("目标机{key}：{state}"),
        )
    }

    pub fn save_folder_set(self, path: &str) -> String {
        self.choose(
            || format!("Save folder: {path}"),
            || format!("保存目录：{path}"),
        )
    }

    pub fn recording_started(self, format: &str, with_audio: bool) -> String {
        if with_audio {
            self.choose(
                || format!("Recording started ({format}, with audio)"),
                || format!("开始录屏（{format}，含音频）"),
            )
        } else {
            self.choose(
                || format!("Recording started ({format}, video only)"),
                || format!("开始录屏（{format}，仅视频）"),
            )
        }
    }

    pub fn recording_active_tip(self, format: &str, with_audio: bool) -> String {
        if with_audio {
            self.choose(
                || format!("Recording · {format} (video + audio)"),
                || format!("正在录屏 · {format}（视频 + 音频）"),
            )
        } else {
            self.choose(
                || format!("Recording · {format} (video only)"),
                || format!("正在录屏 · {format}（仅视频）"),
            )
        }
    }

    pub fn recording_saved(self, path: &str, duration: &str, size: &str) -> String {
        self.choose(
            || format!("Recording saved: {path} ({duration}, {size})"),
            || format!("录屏已保存：{path}（{duration}，{size}）"),
        )
    }

    pub fn recording_failed(self, message: &str) -> String {
        self.choose(
            || format!("Recording: {message}"),
            || format!("录屏：{message}"),
        )
    }
}

/// Translated link state; a failure keeps the backend's technical message.
pub fn link_state(l: Lang, state: &LinkState) -> String {
    match state {
        LinkState::Disconnected => l.t("Disconnected").to_string(),
        LinkState::Connecting => l.t("Connecting").to_string(),
        LinkState::Ready => l.t("Ready").to_string(),
        LinkState::Failed(message) => message.clone(),
    }
}

/// Chord label for the interface; only the empty chord needs translating.
pub fn chord_label(l: Lang, chord: &Chord) -> String {
    if chord.is_empty() {
        l.t("Empty").to_string()
    } else {
        chord.label()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::Path;

    #[test]
    fn chinese_is_the_default_and_english_is_the_source() {
        // Not a literal lookup, so the source scan below stays exhaustive.
        const UNTRANSLATED: &str = "not in the table";
        assert_eq!(Lang::default(), Lang::CHINESE);
        assert_eq!(Lang::CHINESE.pref(), LanguagePref::Chinese);
        assert_eq!(Lang::ENGLISH.pref(), LanguagePref::English);
        assert_eq!(Lang::CHINESE.t("Settings"), "设置");
        assert_eq!(Lang::ENGLISH.t("Settings"), "Settings");
        assert_eq!(Lang::CHINESE.t(UNTRANSLATED), UNTRANSLATED);
    }

    #[test]
    fn the_table_has_no_duplicate_keys_and_no_empty_values() {
        let mut seen = HashSet::new();
        for (english, chinese) in ZH_TABLE {
            assert!(!english.is_empty(), "empty English key");
            assert!(!chinese.is_empty(), "empty translation for {english:?}");
            assert!(
                seen.insert(*english),
                "duplicate translation for {english:?}"
            );
        }
    }

    #[test]
    fn formatted_messages_follow_the_language() {
        assert_eq!(Lang::CHINESE.usb_path("目标机"), "USB 通路：目标机");
        assert_eq!(Lang::ENGLISH.usb_path("Target"), "USB path: Target");
        assert_eq!(Lang::CHINESE.paused("窗口未聚焦"), "已暂停 · 窗口未聚焦");
        assert_eq!(
            Lang::ENGLISH.paused("window unfocused"),
            "Paused · window unfocused"
        );
        assert_eq!(Lang::CHINESE.task_finished(3, 5), "任务完成（3/5）");
        assert_eq!(Lang::ENGLISH.task_finished(3, 5), "Task finished (3/5)");
        assert_eq!(Lang::CHINESE.typing(7), "正在输入 7 个字符");
        assert_eq!(Lang::ENGLISH.typing(7), "Typing 7 character(s)");
    }

    #[test]
    fn every_literal_lookup_in_the_crate_is_translated() {
        // A missing translation silently stays English; this scan makes it a test failure.
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut checked = 0;
        for entry in std::fs::read_dir(source).expect("read src") {
            let path = entry.expect("entry").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read source");
            for key in literal_lookups(&text) {
                assert!(
                    ZH_MAP.contains_key(key.as_str()),
                    "{} looks up {key:?} without a Chinese translation",
                    path.display()
                );
                checked += 1;
            }
        }
        assert!(checked > 100, "the scan found only {checked} lookups");
    }

    /// Decodes every `"..."` passed to `.t(` the way Rust does.
    fn literal_lookups(text: &str) -> Vec<String> {
        let mut keys = Vec::new();
        let mut rest = text;
        while let Some(index) = rest.find(".t(\"") {
            rest = &rest[index + 4..];
            let chars: Vec<char> = rest.chars().collect();
            let mut key = String::new();
            let mut position = 0;
            while position < chars.len() {
                match chars[position] {
                    '"' => break,
                    '\\' => {
                        position += 1;
                        match chars.get(position) {
                            Some('n') => key.push('\n'),
                            Some('t') => key.push('\t'),
                            Some('r') => key.push('\r'),
                            Some('\\') => key.push('\\'),
                            Some('"') => key.push('"'),
                            Some('\'') => key.push('\''),
                            Some('\n' | '\r') => {
                                while chars.get(position + 1).is_some_and(|ch| ch.is_whitespace()) {
                                    position += 1;
                                }
                            }
                            Some(other) => key.push(*other),
                            None => break,
                        }
                    }
                    other => key.push(other),
                }
                position += 1;
            }
            keys.push(key);
        }
        keys
    }
}
