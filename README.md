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

## 公网连接

两台电脑分别位于不同网络时，可从 1.1.0 起在 Linux 公网服务器部署 RMTDesk 共用服务。信令和中继统一使用 TLS TCP `443`。服务器按设备公钥、连接权限和分组授权，用户无需注册或登录账号。1.1.2 服务端支持在线更新设备权限。软件发布版本及下载链接见上表。

1. 按 [阿里云 ECS 部署指南](docs/DEPLOY_ALIYUN.md) 部署服务，并登记两台电脑的设备公钥。
2. 在两台电脑上打开「远程连接 → 公网连接」，填入同一个 `tls://` 服务地址，点击「测试并接入」。确认两端均显示「在线」。
3. 协助端填入被控端提供的设备 ID 和验证码，选择「观看」或「控制」并发起连接。

在两端共同接入的私有 VPN 内，也可使用下文的 TCP/UDP 服务。v1.0.0 客户端可通过 `--server` 和 `--token` 接入该服务。

## 局域网连接

以下步骤适用于两台处于同一局域网的 Windows 电脑。远程会话的两端必须连接到同一台信令服务。

1. **打开被控端。** 使用默认配置启动 RMTDesk，客户端会启动内置服务。记下这台电脑的局域网 IP 地址，并确认协助端可以访问该地址的 TCP 和 UDP `21116` 端口。
2. **配置协助端。** 如果 RMTDesk 已运行，先从系统托盘退出，再用 PowerShell 启动。把示例 IP 换成被控电脑的地址。使用自定义安装目录时，请替换可执行文件路径。

   ```powershell
   & "$env:LOCALAPPDATA\RMTDesk\rmtdesk-client.exe" --server 192.168.1.100:21116
   ```

3. **发起会话。** 两端显示「在线」后，被控端在「接受远程协助」中提供 9 位设备 ID 和临时验证码，或点击「复制邀请」。协助端填入设备 ID 和验证码，也可以把邀请直接粘贴到设备 ID 输入框。选择「观看」或「控制」后发起连接。被控端设为仅手动确认时，协助端可以留空验证码，由被控端批准连接。

## 会话功能

- **访问权限** — 支持临时验证码和自定义验证码，可要求被控端手动确认。观看模式适用于只需查看画面的场景。
- **画面与连接** — 会话顶部提供显示器标签、观看与控制切换、声音和全屏。画质随网络状况自动调整。云端模式采用 TLS TCP 中继，局域网或 VPN 模式依次尝试 UDP 直连、UDP 中继和 TCP 中继。
- **键鼠、声音与文件** — 支持键鼠操作、剪贴板同步和文件传输。文件接收目录可在设置中更改。远端声音默认关闭，可通过会话工具栏开启。
- **连接与授权** — 在连接按钮的位置显示进度，并可随时取消。收到首帧后进入远程桌面。手动确认时，被控端可以选择观看或控制权限、共享屏幕和系统声音。
- **恢复与断开** — 链路中断时保留最后一帧，暂停远程键鼠并自动尝试重连。可从工具栏断开并直接返回连接页，连接失败时在表单内查看原因。
- **共享权限** — 被控端选定单屏后，远端只能查看该屏，重连沿用同一授权。暂停控制或关闭文件接收会中止未完成的文件传输。关闭远程协助会结束关联的共享会话。
- **客户端设置** — 支持简体中文和英文、深浅主题、最近连接设备及系统代理。

## 局域网与 VPN 服务

独立服务负责设备注册、连接协商和中继转发。远程会话采用端到端加密，中继转发加密流量。

在安装目录或构建产物目录运行 `rmtdesk-server.exe`。以下示例使用私有地址的 TCP 和 UDP `21116` 端口，并用共享令牌限制设备注册。将示例值替换为部署使用的地址和令牌。

```powershell
# 在服务端运行
.\rmtdesk-server.exe --tcp-bind 0.0.0.0:21116 --udp-bind 0.0.0.0:21116 --token "<部署令牌>"

# 在两台客户端分别运行
& "$env:LOCALAPPDATA\RMTDesk\rmtdesk-client.exe" --server 192.168.1.100:21116 --token "<部署令牌>"
```

在服务所在主机的防火墙或云安全组中放行对应端口。部署令牌用于注册设备，远程会话仍需按被控端的验证码或确认方式授权。注册请求使用 TCP，使用私有 VPN 可以保护注册链路。「设置 → 网络」选择「系统代理」时，HTTP 代理需要允许向服务器端口建立 CONNECT 隧道。

Linux 服务端可在仓库根目录执行 `cargo build --locked --release -p rmtdesk-server`，构建产物为 `target/release/rmtdesk-server`。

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

自动画质使用可重复的网络反馈回放验收。固定相同的采样时间和输入，比较最低码率、首次降档时间及最终档位。修改策略时，把新发现的拥塞、抖动或解码积压场景加入回放，再执行全链路测试。

```powershell
cargo test --locked -p rmtdesk-net abr::tests::replay -- --nocapture
```

安装包生命周期验证见 [安装包测试脚本](scripts/test-installer.ps1)，版本验收记录见 [v1.0.0 发布说明](https://github.com/yarnway/rmtdesk/releases/tag/v1.0.0)。

## 源码结构

| 模块 | 职责 |
| --- | --- |
| [`rmtdesk-client`](crates/rmtdesk-client) | 桌面界面、客户端配置、会话交互和更新 |
| [`rmtdesk-net`](crates/rmtdesk-net) | 连接协商、传输、远程会话和文件传输 |
| [`rmtdesk-proto`](crates/rmtdesk-proto) | 通信协议、设备身份、验证码和会话加密 |
| [`rmtdesk-server`](crates/rmtdesk-server) | 云端设备认证与授权、信令、UDP 端点探测和 TCP/UDP 中继 |
| [`rmtdesk-ffi`](crates/rmtdesk-ffi) 与 [`hal`](hal) | Rust 接口及 Windows C11、macOS Objective-C 原生实现 |

版本记录见 [GitHub Releases](https://github.com/yarnway/rmtdesk/releases) 和 [历史标签](https://github.com/yarnway/rmtdesk/tags)。1.0 之前的更新摘要可查阅 [旧版更新记录](https://github.com/yarnway/rmtdesk/blob/v1.0.0/README.md)。

## 开源许可

RMTDesk 使用 [MIT License](LICENSE)。
