# RMTDesk — 跨平台高性能原生远程桌面（C11 + Rust）

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**RMTDesk** 是一款面向 Windows 与 macOS 的高性能原生远程桌面应用，参考现代低延迟远控架构设计：彻底告别 `.NET` / `WebView2` / `Electron`，采用 **Rust 核心引擎 + 跨平台统一 C ABI 硬件抽象层（Windows C11 / macOS Objective-C）** 实现，同时支持 **「设备 ID + 8 位动态验证码」临时协助**与**「我的设备 / 无人值守密码」高频远控**。

- 源码仓库：[https://github.com/yarnway/rmtdesk](https://github.com/yarnway/rmtdesk)
- 架构设计：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- 开源协议：[MIT License](LICENSE)

---

## 核心特性（v0.6.0）

1. **完整多显示屏支持（单屏切换 + 全景联合视图 + 可视化拓扑）**：
   - 自动识别所有物理/虚拟显示器真实型号、分辨率及相对空间坐标，支持控制端顶部悬浮栏 **可视化多屏布局拓扑面板**、一键 `◀ / ▶` 循环切屏、**「全部屏幕（虚拟桌面全景联合视图）」** 及会话内热插拔刷新显示器列表；被控端亦可在同意弹窗与共享状态栏随时切换共享屏幕。
   - 多屏全虚拟桌面精准键鼠绝对坐标映射（兼容负坐标副屏与混合 DPI 缩放），并修复混合显卡（核显 + 独显）DXGI 设备名精准匹配。
2. **硬件加速视频管线（Windows NVENC / QSV / AMF + SSE2 SIMD）**：
   - **Async Hardware H.264 MFT**：Windows C11 媒体层原生解锁异步硬件编码器（优先 **NVIDIA NVENC / Intel QSV / AMD AMF**，不可用时自动回退低延迟软件 H.264），支持会话内动态码率调节（ABR）与毫秒级关键帧（IDR/PLI）恢复。
   - **SSE2 SIMD 色彩空间转换**：`BGRA ↔ NV12 ↔ RGBA` 全路径手写 SSE2 向量化转换，大幅降低 1080p60 / 1440p60 / 4K60 帧转换开销。
   - **多显卡 DXGI Desktop Duplication**：通过 `IDXGIFactory1` 遍历多适配器/多显示器捕获（含零闪烁光标合成与 GDI 自动兜底）。
3. **实时系统音频传输（WASAPI Loopback + 4:1 IMA-ADPCM）**：
   - C11 原生 WASAPI Loopback 捕获被控端 48kHz 立体声系统音频 + 低延迟 WASAPI 渲染回放（70ms 抖动上限防漂移）。
   - 协议层内置 4:1 立体声 IMA-ADPCM 编码与 DTX 静音抑制，控制端顶部悬浮胶囊支持一键静音与音量滑块调节。
4. **三层自适应链路 + 会话内无感断线自动重连 + 毫秒级取消/优雅退出**：
   - **Tier-1 直连 UDP P2P → Tier-2 UDP 零知识中继 → Tier-3 TCP 保底中继**，配置 2 MiB UDP 收发套接字缓冲（`SO_RCVBUF`/`SO_SNDBUF`）。
   - **无感自动重连**：会话建立后签发 60 秒滚动 `reconnect_token`，网络波动时自动按 P2P → UDP 中继 → TCP 中继逐级恢复，**无需重输验证码**；连接/等待期间支持毫秒级取消，活跃会话关闭窗口弹出安全确认弹窗并优雅释放所有连接与按键状态。
5. **文件传输（拖拽 + 原生选择器 + SHA-256 校验）与双向自动剪贴板**：
   - 支持直接拖拽文件到远程画面或点击「📁 发送文件」调用系统文件选择器加密传输，具备 256 KiB 缓冲写入、路径穿越防护、`.part` 原子落盘、重名自动避让与 SHA-256 校验。
   - 支持开启/关闭双向自动剪贴板同步（基于 Win32 `GetClipboardSequenceNumber` 零轮询开销变化检测）。
6. **零信任端到端加密（E2EE）与零依赖原生 MSI（Windows x64）**：
   - Ed25519 设备身份由 **Windows DPAPI / macOS Keychain** 加密保存在独立 `RMTDesk\data` 目录，X25519 + ChaCha20-Poly1305 端到端加密。
   - WiX 3.14 Per-User 安装包（`RMTDesk-0.6.0-x64.msi`），内嵌应用图标，**零 `.NET` / 零 `WebView2` 依赖**，支持从 v0.5.0 无缝覆盖升级并自动迁移保留原有 DPAPI 设备 ID。

---

## 快速构建、基准测试与使用

### 环境要求
- **Windows**：Rust 稳定版（`x86_64-pc-windows-msvc`）+ MSVC Build Tools + Windows 10/11 SDK
- **macOS**：Rust 稳定版 + Xcode Command Line Tools

### 获取源码与编译测试（Windows PowerShell）

```powershell
git clone https://github.com/yarnway/rmtdesk.git
cd rmtdesk

# 1. 运行全链路自动化测试（加密协议 + NVENC H.264 + WASAPI + ADPCM + 文件传输 + 断线无感重连 + 三层链路）
.\scripts\test-e2e.ps1

# 2. 编译 Release 原生二进制并打包零依赖 x64 MSI 安装包到 dist/
.\scripts\build-native.ps1 -Version 0.6.0

# 3. 运行本机硬件编解码（1080p60/1440p60/4K60）、WASAPI、P2P 文件传输与无感重连实机基准测试
.\dist\rmtdesk-client.exe --self-test-benchmark | Out-String

# 4. 运行 Windows MSI 安装 / 升级（DPAPI 设备 ID 保留）/ 防降级 / 零残留卸载 QA
.\scripts\test-installer.ps1 -PreviousMsi <old.msi> -CurrentMsi .\dist\RMTDesk-0.6.0-x64.msi
```

### 使用方式

1. **公网部署信令与中继服务（可选）**：
   ```powershell
   .\dist\rmtdesk-server.exe --tcp-bind 0.0.0.0:21116 --udp-bind 0.0.0.0:21116 --token your-secret
   ```
   放行服务器 TCP `21116` 与 UDP `21116` 端口即可。
2. **局域网零配置使用**：
   - 在任意一台电脑运行 `rmtdesk-client.exe`，进入左侧「网络与服务」，点击 **「启动本机信令与中继服务」**；
   - 另一台电脑在「网络与服务」填入显示的局域网地址（如 `192.168.1.100:21116`）并保存重连。
3. **发起远程连接**：
   - 被控端在「远程控制」点击 **「生成验证码」**，将设备 ID 和 8 位验证码发给对方（或点击 **「复制完整邀请」**）；
   - 控制端粘贴邀请或手动输入设备 ID + 验证码，点击 **「发起远程连接」**，被控端确认显示器、键鼠与音频权限即可开始低延迟远控。
4. **单机双开本地调试**：
   ```powershell
   Start-Process .\dist\rmtdesk-client.exe -ArgumentList '--embedded-server --data-dir .\tmp-host --allow-multiple'
   Start-Process .\dist\rmtdesk-client.exe -ArgumentList '--server 127.0.0.1:21116 --data-dir .\tmp-viewer --allow-multiple'
   ```

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
