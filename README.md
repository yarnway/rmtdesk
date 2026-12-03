# RMTDesk

RMTDesk 是一款开源的原生远程桌面工具，提供远程协助、桌面控制和只读观看。两端连接到同一台信令服务后，即可通过设备 ID 和验证码发起会话，也可以由被控端手动确认。信令和中继服务可随客户端启动，也可独立部署。

[下载最新版本](https://github.com/yarnway/rmtdesk/releases/latest) · [架构设计](docs/ARCHITECTURE.md) · [反馈问题](https://github.com/yarnway/rmtdesk/issues) · [MIT License](LICENSE)

## 下载与平台支持

| 平台 | v1.0.0 下载 | 验证状态 |
| --- | --- | --- |
| Windows 11 x64 | [标准安装包](https://github.com/yarnway/rmtdesk/releases/download/v1.0.0/RMTDesk-1.0.0-x64.msi) | 已验证安装升级及远程会话 |
| Windows 10 x64 | [标准安装包](https://github.com/yarnway/rmtdesk/releases/download/v1.0.0/RMTDesk-1.0.0-x64.msi) | 实机验证待完成 |
| Windows 7 SP1 x64 | [兼容安装包](https://github.com/yarnway/rmtdesk/releases/download/v1.0.0/RMTDesk-1.0.0-win7-x64.msi) | 已构建，实机验证待完成 |
| macOS | [从源码构建](#从源码构建) | 实机验证待完成 |

Windows 7 SP1 需要可用的 OpenGL 驱动和 Media Foundation。N/KN 版本需安装相应的 Media Feature Pack。Windows 客户端可在「设置 → 关于」检查更新，应用在启动安装前会核对 GitHub Release 提供的 SHA-256 摘要。

## 快速连接

以下步骤适用于两台处于同一局域网的 Windows 电脑。远程会话的两端必须连接到同一台信令服务。

1. **打开被控端。** 使用默认配置启动 RMTDesk，客户端会启动内置服务。记下这台电脑的局域网 IP 地址，并确认协助端可以访问该地址的 TCP 和 UDP `21116` 端口。
2. **配置协助端。** 如果 RMTDesk 已运行，先从系统托盘退出，再用 PowerShell 启动。把示例 IP 换成被控电脑的地址。使用自定义安装目录时，请替换可执行文件路径。

   ```powershell
   & "$env:LOCALAPPDATA\RMTDesk\rmtdesk-client.exe" --server 192.168.1.100:21116
   ```

3. **发起会话。** 两端显示「在线」后，被控端在「接受远程协助」中提供 9 位设备 ID 和临时验证码，或点击「复制邀请」。协助端填入设备 ID 和验证码，也可以把邀请直接粘贴到设备 ID 输入框。选择「观看」或「控制」后发起连接。被控端设为仅手动确认时，协助端可以留空验证码，由被控端批准连接。

## 会话功能

- **访问权限** — 支持临时验证码和自定义验证码，可要求被控端手动确认。观看模式适用于只需查看画面的场景。
- **画面与连接** — 支持多显示器标签及全部屏幕视图，画质随网络状况自动调整。默认优先尝试 UDP 直连，再尝试 UDP 中继和 TCP 中继。
- **键鼠、声音与文件** — 支持键鼠操作、剪贴板同步和文件传输。文件接收目录可在设置中更改。远端声音默认关闭，可通过会话工具栏开启。
- **会话恢复** — 链路中断时保留最后一帧与显示器标签，并自动尝试重连。
- **客户端设置** — 支持简体中文和英文、深浅主题、最近连接设备及系统代理。

## 自建信令与中继服务

独立服务负责设备注册、连接协商和中继转发。远程会话采用端到端加密，中继转发加密流量。

在安装目录或构建产物目录运行 `rmtdesk-server.exe`。以下示例使用 TCP 和 UDP `21116` 端口，并用共享令牌限制设备注册。将示例值替换为部署使用的地址和令牌。

```powershell
# 在服务端运行
.\rmtdesk-server.exe --tcp-bind 0.0.0.0:21116 --udp-bind 0.0.0.0:21116 --token "<部署令牌>"

# 在两台客户端分别运行
& "$env:LOCALAPPDATA\RMTDesk\rmtdesk-client.exe" --server rmt.example.com:21116 --token "<部署令牌>"
```

在服务所在主机的防火墙中放行对应端口。部署令牌用于连接服务，远程会话仍使用被控端配置的验证码或本机确认。「设置 → 网络」选择「系统代理」时，HTTP 代理需要允许向服务器端口建立 CONNECT 隧道。

## 从源码构建

```sh
git clone https://github.com/yarnway/rmtdesk.git
cd rmtdesk
```

### Windows

需要 Rust 稳定版、MSVC C++ Build Tools 和 Windows SDK。在仓库根目录用 PowerShell 执行以下命令，构建产物位于 `dist/`。

```powershell
cargo test --locked --workspace
.\scripts\build-native.ps1
```

Windows 7 SP1 兼容包使用单独的 Rust 目标 `x86_64-win7-windows-msvc`，需要 nightly 工具链及 `rust-src`。

```powershell
rustup toolchain install nightly --profile minimal --component rust-src
.\scripts\build-native.ps1 -Windows7
```

### macOS

源码包含 macOS 客户端及原生硬件抽象层。安装 Rust 稳定版和 Xcode Command Line Tools 后，可以用以下命令构建客户端。

```sh
cargo build --locked --release -p rmtdesk-client
```

### 测试

v1.0.0 通过 52 项工作区自动测试，并在 Windows 11 验证了覆盖升级、设备 ID 保留、防降级和中继断线恢复。可运行客户端自带的本机基准测试，检查硬件编解码、音频、文件传输和重连。

```powershell
.\dist\rmtdesk-client.exe --self-test-benchmark | Out-String
```

安装包生命周期验证见 [安装包测试脚本](scripts/test-installer.ps1)，版本验收记录见 [v1.0.0 发布说明](https://github.com/yarnway/rmtdesk/releases/tag/v1.0.0)。

## 源码结构

| 模块 | 职责 |
| --- | --- |
| [`rmtdesk-client`](crates/rmtdesk-client) | 桌面界面、客户端配置、会话交互和更新 |
| [`rmtdesk-net`](crates/rmtdesk-net) | 连接协商、传输、远程会话和文件传输 |
| [`rmtdesk-proto`](crates/rmtdesk-proto) | 通信协议、设备身份、验证码和会话加密 |
| [`rmtdesk-server`](crates/rmtdesk-server) | 信令、UDP 端点探测和 TCP/UDP 中继 |
| [`rmtdesk-ffi`](crates/rmtdesk-ffi) 与 [`hal`](hal) | Rust 接口及 Windows C11、macOS Objective-C 原生实现 |

版本记录见 [GitHub Releases](https://github.com/yarnway/rmtdesk/releases) 和 [历史标签](https://github.com/yarnway/rmtdesk/tags)。1.0 之前的更新摘要可查阅 [旧版更新记录](https://github.com/yarnway/rmtdesk/blob/v1.0.0/README.md)。

## 开源许可

RMTDesk 使用 [MIT License](LICENSE)。
