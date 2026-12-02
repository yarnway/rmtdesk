# RMTDesk — 跨平台高性能原生远程桌面（C11 + Rust）

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**RMTDesk** 是一款面向 Windows 与 macOS 的高性能原生远程桌面应用，采用 **Rust 核心引擎 + 跨平台统一 C ABI 硬件抽象层（Windows C11 / macOS Objective-C）** 实现，彻底告别 `.NET` / `WebView2` / `Electron`，开箱即用支持 **9 位短设备 ID + 临时/永久自定义验证码** 极速远控。

- 源码仓库：[https://github.com/yarnway/rmtdesk](https://github.com/yarnway/rmtdesk)
- 架构设计：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- 开源协议：[MIT License](LICENSE)

---

## 核心特性（v0.7.0）

1. **极简 9 位数字设备 ID + 临时/永久自定义验证码**：
   - 本机设备 ID 简化为易读易记的 **9 位数字**（分组显示如 `482 917 305`），基于 DPAPI / Keychain 保护的 Ed25519 公钥确定性派生，重启或覆盖升级均保持不变。
   - 同时支持 **8 位动态临时验证码**（单次连接自动刷新）与 **用户自定义永久验证码**（类固定密码、DPAPI 加密持久化、支持开启无人值守免确认直连，可在主界面一键切换或修改）。
2. **默认内置信令常驻 + 系统托盘右键完全退出**：
   - 应用启动后**默认自动拉起内置信令与中继服务**并保持信令在线，同一局域网开箱即连；支持在「设置」中切换自定义公网信令服务器。
   - 点击窗口关闭默认隐藏至 **Windows 系统托盘** 保持信令在线（再次启动程序或左键托盘图标即刻唤醒）；**右键系统托盘图标 →「退出 RMTDesk（停止所有服务）」** 将立即优雅释放所有会话、关闭内置信令服务与端口并完全退出进程。
3. **画质档位随网络信号自动调整（Auto ABR）**：
   - 默认启用 **「自动（按网速）」** 画质档位：实时结合丢包率、RTT 与帧解码吞吐，既动态调节编码码率，也在网络波动时自动平滑升降分辨率与帧率档位（如 `高清 → 均衡 → 流畅`，链路恢复后自动回升），同时支持在远控顶栏手动锁定 `均衡 / 高清 / 2K超清 / 流畅`。
4. **完整多显示屏支持（单屏切换 + 全景联合视图 + 可视化拓扑）**：
   - 自动识别所有物理/虚拟显示器真实型号、分辨率及相对空间坐标，支持控制端悬浮顶栏 **可视化多屏布局拓扑面板**、一键 `◀ / ▶` 循环切屏、**「全部屏幕（全景联合视图）」** 及会话内热插拔刷新显示器列表；精准映射混合 DPI 与负坐标副屏键鼠坐标。
5. **极简专业界面 + 设置 / 关于 / 在线检查与升级**：
   - 全新精简四栏侧边导航（`远程控制` / `我的设备` / `设置` / `关于`），去除冗余提示文案，底部浮动轻提示 3 秒自动消隐。
   - 内置原生 **WinHTTP HTTPS 客户端**，支持在「关于」页一键 **检查 GitHub Releases 最新版本**、显示更新日志与实时下载进度条，并直接唤起 `.msi` 安装程序完成**在线平滑覆盖升级**。
6. **硬件加速视频管线 + 实时音频 + 加密文件传输 + 零依赖原生 MSI**：
   - **Async Hardware H.264 MFT**（优先 NVENC / QSV / AMF，含 SSE2 SIMD 色彩转换）+ **WASAPI 48kHz 立体声音频**（4:1 IMA-ADPCM + DTX）+ **三层链路（UDP P2P → UDP 中继 → TCP 中继）** 与 60 秒无感断线重连。
   - 端到端加密（Ed25519 + X25519 + ChaCha20-Poly1305）、拖拽加密文件传输（SHA-256 校验）及双向自动剪贴板。
   - 零 `.NET` / 零 `WebView2` 依赖的 Per-User Windows x64 MSI 安装包（`RMTDesk-0.7.0-x64.msi`），支持无缝升级与零残留卸载。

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
.\scripts\build-native.ps1 -Version 0.7.0

# 3. 运行本机硬件编解码、WASAPI、P2P 文件传输与无感重连实机基准测试
.\dist\rmtdesk-client.exe --self-test-benchmark | Out-String

# 4. 运行 Windows MSI 安装 / 覆盖升级（9位设备 ID 保留）/ 防降级 / 零残留卸载 QA
.\scripts\test-installer.ps1 -PreviousMsi <old.msi> -CurrentMsi .\dist\RMTDesk-0.7.0-x64.msi
```

### 使用方式

1. **开箱即用（局域网 / 本机）**：
   - 安装并打开 `RMTDesk`，内置信令服务默认自动启动并在系统托盘常驻在线；
   - 另一台电脑在 **「设置 → 信令与网络」** 填写本机局域网地址（如 `192.168.1.100:21116`）并保存重连，即可直接通过 **9 位设备 ID + 验证码** 发起远控。
2. **自定义永久验证码**：
   - 在主界面右侧选择 **「永久验证码」**，点击 **「保存永久码」** 输入 6~32 位固定验证码并可勾选「免确认直连」，保存后即长期有效。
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
