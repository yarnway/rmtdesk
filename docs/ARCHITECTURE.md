# RMTDesk 跨平台高性能远程桌面架构设计方案

> 目标：打造支持 **Windows / macOS**（可扩展至 Linux）的高性能、高稳定性、高易用性原生远程桌面工具，兼顾**「设备 ID + 动态验证码」零门槛远程协助**与**「常用设备 / 无人值守」高频个人远控**体验。

---

## 一、核心设计目标

RMTDesk 的设计关注画面质量、弱网表现、连接稳定性和操作体验。

| 维度 | 核心体验指标 | 架构级落地手段 |
| --- | --- | --- |
| **极低延迟与高画质** | 局域网端到端 < 20ms，广域网流畅 1080p60 / 1440p60 / 4K60，文字锐利 | Windows `DXGI Desktop Duplication` + `Media Foundation` / macOS `ScreenCaptureKit` + `VideoToolbox` 全硬件管线；单趟缩放与低延迟 `Zero-Reorder` 解码 |
| **高网络性能与弱网抗性** | 1%~5% 丢包不卡顿、无 TCP 队头阻塞、码率随带宽自动平滑伸缩 | **控制面与媒体面彻底分离**：键鼠走高优先级可靠通道，视频走无队头阻塞 UDP 分片 + **XOR FEC 前向纠错** + **PLI 秒级关键帧自愈** + **GCC 风格自适应码率（ABR）** |
| **极致连接稳定性** | 高穿透成功率、切换网络/NAT 过期不掉线、防卡键防黑屏 | **三层链路自动探测与降级**：`Tier-1 直连 UDP P2P` → `Tier-2 UDP 中继（无 HoL）` → `Tier-3 TCP 中继（穿透严苛防火墙）`；会话内心跳保活、断流自动重连、被控端失联自动释放全部按键 |
| **高易用性与便捷远控** | 3 秒发起连接、无感跨系统操作、不遮挡画面的沉浸远控 | 双模式统一（设备 ID + 8 位动态验证码 / 常用设备与可选无人值守密码）；**顶部可折叠悬浮控制胶囊**（实时性能 HUD、一键切换多显示器/画质、办公绝对/相对鼠标、跨系统 `Cmd↔Ctrl` 键位映射、快捷组合键、双向剪贴板） |

---

## 二、最优多语言技术选型（Polyglot 架构）

远程桌面是典型的 **“底层重系统/GPU 生态，上层重网络/安全/跨平台复用”** 场景，单一语言无法在全部层次达到最优。本方案采用 **Rust 核心 + 平台原生 C/Obj-C HAL** 的黄金组合：

| 架构层次 | 最优语言 | 核心原因与职责 | 跨平台复用度 |
| --- | --- | --- | --- |
| **网络传输、信令、加密、会话状态机、ABR 拥塞控制** | **Rust** | 零 GC 抖动（避免远控周期性卡顿）、内存安全（抵御畸形网络/码流包攻击）、`tokio` 异步高并发性能极佳，一套代码同时编译 Windows / macOS / Linux | **100% 复用** |
| **信令、NAT 反射和中继服务端** | **Rust** | 局域网模式支持 UDP/TCP，公网模式统一使用 TLS TCP。服务端对连接、待配对和活跃中继分别限定容量 | **100% 复用** |
| **Windows 硬件抽象层（`hal/windows`）** | **C11**（可扩展 C++/WinRT） | 零开销直调 Win32/COM API：`DXGI Desktop Duplication`、`Media Foundation` H.264/HEVC、`SendInput` 多屏虚拟桌面与相对鼠标、DPAPI 密钥保护、剪贴板、PerMonitorV2 DPI | Windows 专属 |
| **macOS 硬件抽象层（`hal/macos`）** | **Objective-C**（导出同一套 C ABI） | 原生调用 Apple 框架：`ScreenCaptureKit` 屏幕采集、`VideoToolbox` 硬件编解码、`CGEventPost` 键鼠注入（含 Win↔Mac 键位映射）、Keychain 密钥存储、`NSPasteboard` | macOS 专属 |
| **原生桌面客户端 UI 与硬件渲染** | **Rust (`eframe`/`egui` + GPU 加速)** | 彻底告别 `.NET` / `WebView2` / `Electron`（体积小、启动 < 300ms、内存低），一套代码原生跑在 Windows 与 macOS，直接渲染实时解码帧与悬浮控制栏 | **100% 复用** |

> [!TIP]
> **为何以统一 C ABI（`rmtdesk_hal.h`）隔离各系统底层？**
> C ABI 是所有操作系统原生 SDK（Win32/COM、macOS Objective-C/CoreFoundation、Linux PipeWire/VA-API）的“最大公约数”。Rust 上层通过 `rmtdesk-ffi` 绑定这一层极薄的 C 接口，使得业务层完全零平台耦合，未来扩展 Linux 或接入独立硬件编码器（NVENC/AMF/QSV）只需替换 HAL 实现即可。

---

## 三、总体系统架构图

```mermaid
flowchart TB
    subgraph Client["跨平台原生客户端 (rmtdesk-client · Rust)"]
        UI["原生桌面界面\n(设备ID+验证码 / 最近设备 / 悬浮胶囊 / HUD)"]
        Session["会话编排与状态机\n(鉴权 / 授权确认 / 多屏管理 / 剪贴板)"]
        ABR["弱网自适应引擎 (ABR)\n(RTT/丢包/抖动反馈 -> 动态调码率)"]
        Crypto["零信任端到端加密\n(Ed25519 身份证明 + X25519 + ChaCha20-Poly1305)"]
        Transport["三层双平面传输引擎 (rmtdesk-net)\n控制面: ARQ 可靠低延迟 | 媒体面: UDP 分片 + XOR FEC + PLI"]
        UI --> Session
        Session --> ABR
        Session --> Crypto
        Crypto --> Transport
    end

    subgraph HAL["统一跨平台 C ABI 硬件抽象层 (rmtdesk_hal.h)"]
        FFI["rmtdesk-ffi (Safe Rust 绑定)"]
        WinHAL["Windows HAL (C11)\nDXGI / MF H.264 / SendInput / DPAPI"]
        MacHAL["macOS HAL (Objective-C)\nScreenCaptureKit / VideoToolbox / CGEvent / Keychain"]
        FFI --> WinHAL
        FFI --> MacHAL
    end

    subgraph Server["轻量信令与零知识中继服务端 (rmtdesk-server · Rust)"]
        Sig["TCP 信令注册中心\n(DeviceID -> 在线状态 & 候选地址)"]
        Reflect["UDP NAT 地址反射 (STUN-like)"]
        URelay["UDP 媒体中继 (无队头阻塞)"]
        TRelay["TCP/443 保底中继 (穿透严苛防火墙)"]
    end

    Session --> FFI
    Transport <-->|"Tier-1: 局域网/公网 UDP 打洞直连"| Peer["远端对等客户端"]
    Transport <-->|"信令 / 探测"| Sig
    Transport <-->|"NAT 公网端口发现"| Reflect
    Transport <-->|"Tier-2: UDP 密文中继"| URelay
    Transport <-->|"Tier-3: TCP 密文中继"| TRelay
```

---

## 四、核心关键子系统设计

### 公网连接的服务端职责

- `cloud.rs` 管理 TLS 监听、设备注册挑战、信令收发和关闭流程。
- `cloud/admission.rs` 管理来源 IP 的连接额度和未认证连接额度，由连接生命周期释放。
- `cloud/registry.rs` 管理设备身份、分组、角色和一次性中继票据。待配对与活跃中继共同占用设备额度。设备重新登记后，旧登记的待配对票据立即失效。
- `cloud/relay.rs` 管理两端会合及密文转发。撤销授权或关闭服务会中止中继，端到端验证码验证和操作权限仍由被控端处理。

### 1. 零信任安全与「设备 ID + 验证码」配对流程

即使流量经过公网中继服务器，服务端也**永远无法看到验证码、桌面画面或键鼠输入**：

```mermaid
sequenceDiagram
    participant V as 控制端 (Viewer)
    participant S as 信令/中继服务 (Server)
    participant H as 被控端 (Host)

    H->>S: Register(DeviceID_H, LAN/NAT 候选地址)
    V->>S: PairRequest(target=DeviceID_H, 候选地址)
    S-->>H: IncomingPair(session_id, V候选地址)
    S-->>V: PairReady(session_id, H候选地址)

    Note over V,H: 三层建链竞速: Tier-1 UDP打洞直连 -> Tier-2 UDP中继 -> Tier-3 TCP中继

    V->>H: ClientHello(target_id, V_ephemeral_X25519, nonce_v)
    H->>V: ServerHello(H_Ed25519_pk, H_ephemeral_X25519, nonce_h, Sig)
    Note over V: 1. 校验 SHA256(H_pk)[0..10] == target_id<br/>2. 校验 Ed25519 签名防中间人<br/>3. HKDF 派生双向 ChaCha20-Poly1305 密钥

    V->>H: [AEAD密文] AuthSubmit(8位验证码 或 无人值守密码, 画质档位)
    Note over H: 恒定时间比对 + 限速(5次/分) + 一次性消耗验证码
    H->>V: [AEAD密文] AuthWaiting(显示器列表, 主机名, 系统类型)
    Note over H: 被控方确认共享屏幕与键鼠权限(无人值守模式可自动通过)
    H->>V: [AEAD密文] SessionStarted(显示器, 权限, 画质)
    H->>V: [AEAD密文] 实时 H.264 视频流 (UDP+FEC / 自适应码率)
    V->>H: [AEAD密文] 键鼠指令 / 快捷键 / 剪贴板 / 实时网络反馈
```

### 2. 连接稳定性与三层传输切换状态机

```mermaid
stateDiagram-v2
    [*] --> Probing: 收到配对候选地址
    Probing --> DirectUDP: LAN / UDP 打洞成功 (≤ 1.2s)
    Probing --> UdpRelay: 打洞超时 -> 启用 UDP 中继 (零 HoL)
    UdpRelay --> TcpRelay: UDP 被防火墙阻断 -> 降级 TCP 中继
    DirectUDP --> UdpRelay: 链路中断 / NAT 变更 -> 无缝切换中继
    DirectUDP --> Closed: 主动断开 / 会话超时
    UdpRelay --> Closed: 主动断开 / 会话超时
    TcpRelay --> Closed: 主动断开 / 会话超时
```

- **控制面与媒体面解耦（UDP 模式）**：
  - **控制包（`Kind=0x01`）**：携带可靠序号与 ACK，20ms 快速重传，优先级最高，保证每一次点击、按键、快捷键零丢失、极低抖动。
  - **视频分片包（`Kind=0x02`）与 XOR FEC 校验包（`Kind=0x03`）**：每帧按 MTU（1180 字节）切片，每 `K` 个数据分片附加 1 个 XOR 校验包（默认 `K=6`，弱网自动收紧至 `K=4`）。任意单包丢失在接收端 **0 RTT 直接异或还原**；多包丢失则直接丢弃过期残帧并立即发送 `RequestKeyframe`（PLI），避免画面累积延迟。
- **自适应码率（ABR）**：
  - 接收端每 500ms 回报 `{ rtt_ms, loss_permille, recv_fps, decode_ms }`。
  - 发送端实时调整编码目标码率（调用 C 层 `rmtdesk_h264_encoder_set_bitrate` 原地生效，不重建编码器、不黑屏），弱网快速降码保流畅，恢复后平滑提码保清晰。

### 3. 客户端交互设计

- **三标签侧边导航**：
  1. **远程控制**：左侧输入对方「设备 ID + 8 位验证码」（支持粘贴完整邀请 `RMTDesk <ID> <Code>` 自动拆分填入）并选择画质与传输偏好；右侧展示本机「设备 ID + 一次性 8 位验证码（5 分钟倒计时条）+ 复制邀请 / 刷新 / 撤销」，并支持可选「无人值守固定密码」开关。
  2. **最近设备 / 我的设备**：自动保存连接过的设备，支持设置备注名、查看系统标识（Windows / macOS）、一键填入发起连接或删除。
  3. **网络与服务**：配置信令/中继服务器地址与访问令牌；内置 **“一键启动本机信令与中继服务”** 开关，局域网或单机验证零外部依赖。
- **沉浸式远控视图与顶部悬浮控制胶囊**：
  - 画面铺满主窗口，顶部居中悬浮半透明控制胶囊（可折叠/展开）：
    - 实时链路与性能胶囊：`直连 P2P / UDP 中继 / TCP 中继` · `分辨率` · `FPS` · `Mbps` · `RTT` · `丢包率`
    - 一键切换**远端多显示器**、实时切换**画质档位（720p/1080p/1440p/4K）**、切换**绝对/相对鼠标模式**、开关**跨系统快捷键映射（`Cmd↔Ctrl`）**
    - 快捷工具箱：`Esc`、`Alt+Tab`、`Win+D`、`任务管理器`、`同步剪贴板（发/收）`、`全屏`、`断开会话`

---

## 五、工程目录结构（`rmtdesk/`）

```text
rmtdesk/
├── Cargo.toml                      # Rust Workspace (v0.5.0, MIT License)
├── LICENSE                         # MIT 开源许可证
├── README.md                       # 项目说明与快速上手指南
├── docs/ARCHITECTURE.md            # 跨平台架构设计文档
├── hal/                            # 跨平台统一 C ABI 硬件抽象层
│   ├── include/rmtdesk_hal.h       # 平台无关统一 C ABI 头文件
│   ├── windows/                    # Windows C11 实现 (DXGI / Async NVENC·QSV·AMF H.264 / SSE2 / WASAPI / SendInput / DPAPI)
│   └── macos/                      # macOS Objective-C 实现 (CoreGraphics / VideoToolbox / Audio / CGEvent / Keychain)
├── crates/
│   ├── rmtdesk-proto/              # 共享协议、Ed25519+X25519+ChaCha20-Poly1305、邀请码/无感重连令牌、ADPCM、ABR 反馈、OS 键位映射
│   ├── rmtdesk-ffi/                # 条件编译 hal/windows 或 hal/macos，提供零不安全泄露的 Safe Rust 接口
│   ├── rmtdesk-server/             # Rust 轻量信令 + UDP NAT 反射 + UDP 零知识中继 + TCP 保底中继服务
│   ├── rmtdesk-net/                # 三层建链(P2P->UDP中继->TCP中继)、ARQ控制面、XOR FEC视频面、GCC ABR、音频/文件/剪贴板、无感重连
│   └── rmtdesk-client/             # 原生桌面客户端 (egui + GPU 硬件渲染 + 悬浮胶囊 + 多屏/音频/拖拽传文件/快捷键)
├── installer/
│   └── RMTDesk.wxs                 # Windows x64 Per-User 零外部依赖 WiX 3.14 MSI 安装包定义
└── scripts/
    ├── build-native.ps1            # Windows Release 编译与零依赖 WiX MSI 打包脚本
    ├── package-msi.ps1             # WiX 3.14 独立 MSI 打包脚本
    ├── test-e2e.ps1                # 单元 + 编解码 + WASAPI + 文件传输 + 无感重连 + 三层链路全自动测试
    └── test-installer.ps1          # MSI 安装 / 升级（保留 DPAPI 设备 ID）/ 防降级 / 零残留卸载 QA 脚本
```
