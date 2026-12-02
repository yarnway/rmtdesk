# RMTDesk — 跨平台高性能原生远程桌面（C11 + Rust）

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**RMTDesk** 是一款面向 Windows 与 macOS 的高性能原生远程桌面应用，采用 **Rust 核心引擎 + 跨平台统一 C ABI 硬件抽象层（Windows C11 / macOS Objective-C）** 实现，彻底告别 `.NET` / `WebView2` / `Electron`，开箱即用支持 **9 位短设备 ID + 临时/永久自定义验证码** 极速远控。

- 源码仓库：[https://github.com/yarnway/rmtdesk](https://github.com/yarnway/rmtdesk)
- 架构设计：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- 开源协议：[MIT License](LICENSE)

---

## v0.14.0 更新

- **导航与设置重构**：将「设置」入口固定至左侧导航栏左下角（窄屏置顶右上角），将「关于」完整整合至「设置 → 关于」子页签，支持新版本红点提示联动。
- **原生矢量图标与视觉升级**：新增 28 枚抗锯齿纯几何矢量图标与专属 RMTDesk 品牌徽章（`icons.rs`），全面覆盖侧边栏、分段页签、卡片标题徽章、圆角输入框内嵌动作（粘贴/查看/隐藏）、设备搜索与空态插画、文件接收目录卡片及远控悬浮工具栏，在保持高专业度的同时显著提升视觉层次感与各 DPI 清晰度。

## v0.13.0 更新

- 设置和关于入口移至导航底部，版本号显示在关于页。
- 多显示器会话可从顶部标签切换单个屏幕或全部屏幕。
- 保留鼠标拖动与按键事件的发送顺序，修复 TCP 中继部分读取和丢帧时的解码恢复。

## v0.12.0 更新

- 首页精简在线状态与接收协助卡。共享开始前的授权界面和会话内保留屏幕切换。
- 在「设置 → 常规 → 文件接收」选择、打开或恢复接收目录。更改立即用于随后开始的接收，已开始的传输继续写入开始时选定的目录。
- 「关于」统一使用产品信息、软件更新和开源项目卡片，支持窄窗口与深浅主题。
- Windows 10/11 使用常规 x64 MSI。Windows 7 SP1 x64 使用单独的兼容包，视频档位最高为 1080p。

## v0.11.0 更新

- 首页分别提供「连接其他设备」与「接受远程协助」入口。紧凑窗口可从顶部直接切换两项任务。对方使用手动确认时可留空验证码，连接失败原因保留在表单中。
- 粘贴邀请可同时填入设备 ID 与验证码。切换到另一台设备时清除上一台设备的验证码。
- 「我的设备」支持按备注、设备 ID 或系统搜索。常用设备置顶后立即重新排序，选择设备后可直接输入验证码。
- 改进键盘焦点、文本对比度与 Windows 辅助功能支持。设置文件采用原子替换，减少写入中断造成的配置损坏。

## 核心特性

1. **全新统一极简视觉系统（Midnight Slate & Cobalt / Porcelain Cloud & Sapphire）**：
   - 重新设计深浅双色体系与统一层级卡片，移除左下角信令 `IP:端口` 与退出按钮（内置信令默认后台静默常驻，统一由系统托盘右键退出），支持 `460×360` 至 4K 全屏自由缩放与尺寸记忆。
2. **双层级安全连接策略 + 自定义验证码（设置 / 修改 / 点击查看）+ 观看模式**：
   - **安全设置**：支持「允许他人远程协助」、主下拉框选择 **连接方式**（`验证码连接`[默认] / `本机手动确认` / `验证码+本机确认`）、次级下拉框选择 **验证码类型**（`同时使用两种验证码`[默认] / `仅使用临时验证码` / `仅使用自定义验证码`），以及「被远程协助时允许文件互传」权限开关。
   - **自定义验证码**：支持在主页与安全页一键设置、修改与点击查看/隐藏（DPAPI 加密持久化）。
   - **常规 / 键盘设置与观看模式**：系统级开机自启动（`--minimized` 托盘静默运行）、防止电脑休眠、剪贴板邀请自动识别、功能快捷键与 3 档远控 macOS 按键映射，以及只看不控的**观看模式**。
   - 采用统一 **Obsidian Emerald（深色）/ Porcelain Teal（浅色）** 设计语言，全面重制圆角聚焦输入框（内嵌「粘贴 / 显示 / 隐藏」操作与 9 位 ID 自动分组）、平滑胶囊开关、分段控制器、层级阴影卡片及状态徽章。
   - 终端与主窗口支持**任意比例自由拖动缩放并自动记忆尺寸**，具备多断点响应式布局（窄屏 `<720px` 自动切换顶部紧凑导航、`<680px` 自动单列纵排、2K/4K 居中限宽，远控悬浮胶囊同步紧凑自适应）。
   - 优化渲染管线：**事件驱动帧唤醒**（新解码帧到达即时重绘、静态画面低功耗休眠）+ **无阻塞 UI 锁快照缓存**，大幅降低空闲与远控 CPU/GPU 占用。
2. **极简 9 位数字设备 ID + 临时/永久自定义验证码**：
   - 本机设备 ID 简化为易读易记的 **9 位数字**（分组显示如 `482 917 305`，支持点击铭牌一键复制），基于 DPAPI / Keychain 保护的 Ed25519 公钥确定性派生，重启或覆盖升级均保持不变。
   - 同时支持 **8 位动态临时验证码**（单次连接自动刷新）与 **用户自定义永久验证码**（类固定密码、DPAPI 加密持久化、支持开启无人值守免确认直连，可在主界面一键切换或修改）。
3. **默认内置信令常驻 + 系统托盘右键完全退出**：
   - 应用启动后**默认自动拉起内置信令与中继服务**并保持信令在线，同一局域网开箱即连；支持在「设置」中切换自定义公网信令服务器。
   - 点击窗口关闭默认隐藏至 **Windows 系统托盘** 保持信令在线，且被控分发器 24/7 在 Tokio 后台响应（无人值守直连无需唤醒窗口，交互确认自动弹窗）；**右键系统托盘图标 →「退出 RMTDesk（停止所有服务）」** 将立即释放所有会话、关闭内置服务端口并完全退出。
4. **画质档位随网络信号自动调整（Auto ABR）与完整多显示屏支持**：
   - 默认启用 **「自动（按网速）」** 画质档位：实时结合丢包率、RTT 与帧解码吞吐自动平滑升降码率与分辨率档位（`高清 ↔ 均衡 ↔ 流畅`），并支持多屏可视化拓扑切换与全景联合视图。
5. **设置 / 关于 / 原生 WinHTTP 在线升级 + 零依赖 MSI**：
   - 内置原生 **WinHTTP HTTPS 客户端**，在「关于」页一键检查 GitHub Releases 最新版本、流式下载 `.msi` 并调起在线覆盖升级；安装包内置 `WixUtilExtension` 自动关闭托盘驻留进程，升级与卸载零残留。
6. **硬件加速视频管线 + 实时音频 + 加密文件传输**：
   - **Async Hardware H.264 MFT**（优先 NVENC / QSV / AMF，含 SSE2 SIMD 色彩转换）+ **WASAPI 48kHz 立体声音频**（4:1 IMA-ADPCM + DTX）+ **三层链路（UDP P2P → UDP 中继 → TCP 中继）**、60 秒无感断线重连、端到端加密（Ed25519 + X25519 + ChaCha20-Poly1305）与 SHA-256 拖拽文件传输。

---

## 快速构建、基准测试与使用

### 环境要求
- **Windows**：Rust 稳定版（`x86_64-pc-windows-msvc`）+ MSVC Build Tools + Windows 10/11 SDK
- **macOS**：Rust 稳定版 + Xcode Command Line Tools

### 获取源码与编译测试（Windows PowerShell）

```powershell
git clone https://github.com/yarnway/rmtdesk.git
cd rmtdesk

# 1. 运行全链路自动化测试（9位ID + 永久验证码 + Auto ABR + NVENC H.264 + WASAPI + 文件传输 + 无感重连 + 三层链路）
.\scripts\test-e2e.ps1

# 2. 编译 Release 原生二进制并打包零依赖 x64 MSI 安装包到 dist/
.\scripts\build-native.ps1

# 3. 运行本机硬件编解码、WASAPI、P2P 文件传输与无感重连实机基准测试
.\dist\rmtdesk-client.exe --self-test-benchmark | Out-String

# 4. 在干净环境验证 Windows MSI 安装、覆盖升级、设备 ID 保留、防降级和卸载
.\scripts\test-installer.ps1 -PreviousMsi <old.msi> -CurrentMsi .\dist\RMTDesk-0.14.0-x64.msi

# 5. 构建 Windows 7 SP1 兼容包
rustup toolchain install nightly --profile minimal --component rust-src
.\scripts\build-native.ps1 -Windows7
```

兼容包位于 `dist/RMTDesk-0.14.0-win7-x64.msi`，以 Rust 的 `x86_64-win7-windows-msvc` 目标构建。Windows 7 SP1 需要可用的 OpenGL 显示驱动和 Media Foundation（N/KN 版本需安装 Media Feature Pack）。在线检查更新还需要系统支持 TLS 1.2 和当前根证书。Windows 7 SP1 真机验证待完成。

### 使用方式

1. **开箱即用（局域网 / 本机）**：
   - 安装并打开 `RMTDesk`，内置信令服务默认自动启动并在系统托盘常驻在线；
   - 另一台电脑在 **「设置 → 信令与网络」** 填写本机局域网地址（如 `192.168.1.100:21116`）并保存重连，即可直接通过 **9 位设备 ID + 验证码** 发起远控。
2. **自定义永久验证码**：
   - 在「接受远程协助」或「设置 → 安全」中设置 6–32 位自定义验证码。是否需要本机确认由「连接方式」决定。
3. **公网部署独立信令与中继服务（可选）**：
   ```powershell
   .\dist\rmtdesk-server.exe --tcp-bind 0.0.0.0:21116 --udp-bind 0.0.0.0:21116 --token your-secret
   ```
   放行服务器 TCP `21116` 与 UDP `21116` 端口即可。
4. **单机双开本地调试**：
   ```powershell
   Start-Process .\dist\rmtdesk-client.exe -ArgumentList '--data-dir .\tmp-host --allow-multiple'
   Start-Process .\dist\rmtdesk-client.exe -ArgumentList '--server 127.0.0.1:21116 --data-dir .\tmp-viewer --allow-multiple'
   ```

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
