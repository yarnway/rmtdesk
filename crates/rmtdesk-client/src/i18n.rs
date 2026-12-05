use rmtdesk_net::proxy::ProxyMode;
use rmtdesk_proto::invite::{CodeVerificationKind, ConnectAuthMode};
use rmtdesk_proto::signaling::ActiveTransportKind;
use serde::{Deserialize, Serialize};

use crate::config::MacKeyMapping;

mod peer_notice;
pub(crate) use peer_notice::peer_notice;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

impl Language {
    pub(crate) fn choose<T>(self, chinese: T, english: T) -> T {
        match self {
            Self::Chinese => chinese,
            Self::English => english,
        }
    }

    pub(crate) fn auth_mode(self, mode: ConnectAuthMode) -> &'static str {
        self.choose(
            mode.label_zh(),
            match mode {
                ConnectAuthMode::CodeOnly => "Code required",
                ConnectAuthMode::ManualConfirmOnly => "Manual approval",
                ConnectAuthMode::CodeAndManualConfirm => "Code and approval",
            },
        )
    }

    pub(crate) fn auth_description(self, mode: ConnectAuthMode) -> &'static str {
        self.choose(
            mode.desc_zh(),
            match mode {
                ConnectAuthMode::CodeOnly => "A valid code grants access",
                ConnectAuthMode::ManualConfirmOnly => "Approve each request on this device",
                ConnectAuthMode::CodeAndManualConfirm => "Check the code, then approve the request",
            },
        )
    }

    pub(crate) fn code_kind(self, kind: CodeVerificationKind) -> &'static str {
        self.choose(
            kind.label_zh(),
            match kind {
                CodeVerificationKind::TemporaryOnly => "Temporary code only",
                CodeVerificationKind::CustomOnly => "Custom code only",
                CodeVerificationKind::Both => "Temporary and custom codes",
            },
        )
    }

    pub(crate) fn proxy_mode(self, mode: ProxyMode) -> &'static str {
        match mode {
            ProxyMode::Direct => self.choose("不使用代理", "No proxy"),
            ProxyMode::System => self.choose("系统代理", "System proxy"),
        }
    }

    pub(crate) fn transport(self, transport: ActiveTransportKind) -> &'static str {
        self.choose(
            transport.label_zh(),
            match transport {
                ActiveTransportKind::DirectUdpP2p => "Direct (UDP)",
                ActiveTransportKind::UdpRelay => "UDP relay",
                ActiveTransportKind::TcpRelay => "TCP relay",
            },
        )
    }

    pub(crate) fn mac_keys(self, mapping: MacKeyMapping) -> &'static str {
        match mapping {
            MacKeyMapping::SwapCtrlCmd => self.choose(
                "Ctrl ↔ Command 互换（推荐）",
                "Swap Ctrl and Command (recommended)",
            ),
            MacKeyMapping::WinAsCmd => self.choose(
                "Win 映射为 Command（Ctrl 保持 Control）",
                "Map Windows key to Command",
            ),
            MacKeyMapping::None => self.choose("原样透传（不映射）", "Keep original keys"),
        }
    }

    pub(crate) fn mac_keys_description(self, mapping: MacKeyMapping) -> &'static str {
        match mapping {
            MacKeyMapping::SwapCtrlCmd => self.choose(
                "用 Ctrl+C/V 触发 macOS 的 ⌘C/⌘V",
                "Use Ctrl+C/V for ⌘C/⌘V on macOS",
            ),
            MacKeyMapping::WinAsCmd => self.choose(
                "Win 对应 ⌘ Command，Ctrl 对应 ⌃ Control",
                "Map the Windows key to Command and keep Ctrl as Control",
            ),
            MacKeyMapping::None => self.choose(
                "直接发送原始按键",
                "Send the original keys without remapping",
            ),
        }
    }
}

macro_rules! declare_text {
    ($($key:ident => ($zh:literal, $en:literal)),* $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) enum Text {
            $($key,)*
        }

        impl Language {
            pub(crate) fn text(self, key: Text) -> &'static str {
                match key {
                    $(Text::$key => self.choose($zh, $en),)*
                }
            }
        }
    };
}

declare_text! {
    FollowSystem => ("跟随系统", "System"),
    ToggleSidebar => ("折叠或展开侧栏", "Toggle sidebar"),
    Favorites => ("已收藏", "Favorites"),
    AllDevices => ("全部", "All"),
    DeviceByRecent => ("最近使用", "Last used"),
    DeviceByAlias => ("按备注", "By name"),
    DeviceById => ("按 ID", "By ID"),
    DeviceOrder => ("设备排序", "Device order"),
    StatusUnknownShort => ("未探测", "Unprobed"),
    ConnectDeviceHint => ("填写设备 ID 并输入验证码", "Fill device ID and enter the connection code"),
    NoFavorites => ("暂无收藏设备", "No favorites"),
    RenameDevice => ("修改设备备注", "Rename device"),
    MoreActions => ("更多操作", "More actions"),
    HostUnknown => ("未探测状态", "Status unknown"),
    WaitingForAuth => ("正在验证连接", "Verifying connection"),
    SecuringSession => ("正在建立加密连接", "Securing connection"),
    LiveSession => ("会话已连接", "Session connected"),
    RevealSessionToolbar => ("将指针移到顶部以显示工具栏", "Move the pointer to the top to show the toolbar"),
    AutoHideToolbar => ("全屏时自动隐藏工具栏", "Auto-hide the toolbar in fullscreen"),

    AppExited => ("应用已退出", "The app has closed"),
    WatchingRemotely => ("远程观看中", "Viewing remotely"),
    ControllingRemotely => ("远程控制中", "Controlling remotely"),
    SharingScreen => ("屏幕共享中", "Sharing the screen"),
    Online => ("在线", "Online"),
    Connecting => ("连接中", "Connecting"),
    SessionWaitApproval => ("正在等待远端响应", "Waiting for the remote device"),
    SessionEndQuestion => ("结束远程会话？", "End remote session?"),
    SessionContinue => ("继续会话", "Resume session"),
    SessionConsentTitle => ("远程协助请求", "Remote assistance request"),
    SessionPermissions => ("会话权限", "Session permissions"),
    SessionShareDisplay => ("共享屏幕", "Shared display"),
    SessionAllowWatch => ("允许观看", "Allow viewing"),
    SessionAllowControl => ("允许控制", "Allow control"),
    SessionStopSharing => ("停止共享", "Stop sharing"),
    SessionDisplayTools => ("画面与输入", "Display and input"),
    TransferNeedsAttention => ("文件发送失败", "File transfer failed"),
    SessionRemoteActions => ("发送到远端", "Send to remote device"),
    SessionClosed => ("远程会话已关闭", "The remote session closed"),
    InvalidDeviceId => ("请输入完整的 9 位设备 ID", "Enter a valid 9-digit device ID"),
    SelfConnection => ("不能连接本机自身的设备 ID", "You cannot connect to your own device ID"),
    StopSharingBeforeConnecting => ("请先结束本机共享，再连接其他设备", "End the incoming session before connecting to another device"),
    InvalidCodeLength => ("验证码长度需为 6~32 位（对方仅手动确认模式可留空）", "Enter a 6–32 character code, or leave it blank for manual approval"),
    OfflineHelp => ("当前未连接到连接服务器，请检查网络，或在「设置 → 网络」调整代理", "Not connected to the connection server. Check your network or the proxy in Settings → Network."),
    CustomCodeLength => ("自定义验证码长度需为 6~32 位", "Use 6–32 characters for the custom code"),
    CustomCodeSaveFailed => ("自定义验证码加密保存失败", "Could not encrypt and save the custom code"),
    CustomCodeHint => ("输入 6~32 位自定义验证码", "Enter a 6–32 character code"),
    Hide => ("隐藏", "Hide"),
    Show => ("查看", "Show"),
    Save => ("保存", "Save"),
    Cancel => ("取消", "Cancel"),
    Remove => ("清除", "Remove"),
    Edit => ("修改", "Edit"),
    Invite => ("邀请", "Invite"),
    NoCustomCode => ("尚未设置自定义验证码", "No custom code set"),
    SetCode => ("设置验证码", "Set code"),
    Reconnecting => ("重连中", "Retrying"),
    Offline => ("离线", "Offline"),
    RemoteAccess => ("远程连接", "Remote access"),
    PublicNetworkAccess => ("公网连接", "Public network access"),
    CloudAddressHelp => ("云端 TLS 服务地址形如 tls://rmt.example.com:443，设备公钥由管理员登记。", "For a TLS cloud address such as tls://rmt.example.com:443, ask the administrator to enroll your device public key."),
    CopyDevicePublicKey => ("复制设备公钥", "Copy device public key"),
    CloudEnrollmentRequired => ("云服务未授权此设备，请让管理员登记本机的设备公钥。", "This device is not authorized. Ask the administrator to enroll its public key."),
    CloudTlsFailed => ("无法验证云服务的 TLS 连接。请核对域名、端口、证书链和本机系统日期时间。", "Could not verify the cloud TLS connection. Check the hostname, port, certificate chain, and this device's system date and time."),
    SharedServiceHint => ("两台设备需接入同一个可达的服务地址。可使用自建服务器或 VPN 内的服务。", "Connect both devices to the same reachable service. Use a server you host or a service on your VPN."),
    SharedServiceAddress => ("共用服务地址", "Shared service address"),
    SharedServiceToken => ("服务令牌（可选）", "Service token (optional)"),
    SharedServiceTokenHint => ("服务启用令牌时填写", "Enter the token if the service requires one"),
    CheckAndConnectService => ("测试并接入", "Test and connect"),
    UseLocalService => ("使用本机服务", "Use local service"),
    CheckingSharedService => ("正在验证服务地址和令牌…", "Checking the service address and token…"),
    InvalidSharedServiceAddress => ("请输入两台设备均可访问的域名或 IP 地址，可附加端口。", "Enter a hostname or IP address that both devices can reach. The port is optional."),
    SharedServiceTokenTooLong => ("服务令牌过长，请核对后重试。", "The service token is too long. Check it and try again."),
    SharedServiceDenied => ("服务拒绝注册，请核对服务令牌。", "The service rejected registration. Check the service token."),
    SharedServiceBadResponse => ("此地址未返回有效的 RMTDesk 服务响应。", "This address did not return a valid RMTDesk response."),
    SharedServiceUnreachable => ("无法连接共用服务，请核对地址、TCP 端口和代理设置。", "Could not reach the shared service. Check its address, TCP port, and proxy settings."),
    ServiceChangeBusy => ("请结束当前远程会话后再切换服务。", "End the current remote session before switching services."),
    TargetMissingOnLocalService => ("本机服务未找到对方设备。公网连接时，请在两台设备的「设置 → 网络 → 公网连接」中接入同一个共用服务。", "The local service could not find this device. On both devices, use Settings → Network → Public network access to connect to the same shared service."),
    TargetMissingOnSharedService => ("当前服务未找到对方设备。请核对设备 ID，并确认对方已接入同一个服务。", "The current service could not find this device. Check the device ID and confirm that both devices use the same service."),
    MyDevices => ("我的设备", "My devices"),
    Settings => ("设置", "Settings"),
    SettingsUpdate => ("设置 · 新版", "Settings · Update"),
    ShareAudio => ("共享系统声音", "Share system audio"),
    AllDisplaysWide => ("全部屏幕（全景联合）", "All displays (panoramic)"),
    Decline => ("拒绝", "Decline"),
    Disconnect => ("断开", "Disconnect"),
    SharingStopped => ("已停止本机共享", "Screen sharing stopped"),
    Mute => ("静音", "Mute"),
    EnableAudio => ("开声", "Enable audio"),
    PauseControl => ("暂停控制", "Pause control"),
    ResumeControl => ("恢复控制", "Resume control"),
    AllDisplays => ("全部屏幕", "All displays"),
    RecentConnections => ("最近连接", "Recent connections"),
    ViewAll => ("查看全部", "View all"),
    SaveFailed => ("无法保存修改，请重试", "Could not save changes. Try again."),
    ReceiveSupport => ("接受远程协助", "Get remote support"),
    RemoteAccessPaused => ("已暂停被控", "Access paused"),
    LocalDeviceId => ("本机设备 ID", "This device ID"),
    CopyId => ("复制 ID", "Copy ID"),
    TemporaryCode => ("临时验证码", "Temporary code"),
    RegenerateTemporaryCode => ("换一组临时验证码", "Generate a new temporary code"),
    CopyInvite => ("复制邀请", "Copy invite"),
    CustomCode => ("自定义验证码", "Custom code"),
    ConnectToDevice => ("连接其他设备", "Connect"),
    Control => ("控制", "Control"),
    Watch => ("观看", "View"),
    PartnerDeviceId => ("对方设备 ID", "Remote device ID"),
    DeviceIdHint => ("输入 9 位设备 ID，如 482 917 305", "9-digit ID, e.g. 482 917 305"),
    ConnectionCode => ("连接验证码", "Connection code"),
    ConnectionCodeHint => ("输入验证码（对方仅手动确认可留空）", "Blank for manual approval"),
    StartWatching => ("发起远程观看", "Start viewing"),
    StartControl => ("发起远程控制", "Start controlling"),
    EmptyDevices => ("暂无已连接过的设备", "No recent devices"),
    EmptyDevicesHelp => ("成功连接过任意远程设备后，将自动记录于此方便下次一键重连", "Devices appear here after you connect to them"),
    Unpin => ("取消置顶", "Unpin"),
    Pin => ("置顶", "Pin"),
    DeviceAlias => ("设备备注", "Device name"),
    Delete => ("删除", "Delete"),
    Connect => ("连接", "Connect"),
    DisconnectAndHide => ("断开并隐藏到托盘", "Disconnect and minimize"),
    DisconnectAndReturn => ("断开并返回", "Disconnect and return"),
    PrimarySuffix => (" [主]", " [Primary]"),
    General => ("常规", "General"),
    Security => ("安全", "Security"),
    Keyboard => ("键盘", "Keyboard"),
    Network => ("网络", "Network"),
    About => ("关于", "About"),
    StartupAndSystem => ("启动与系统行为", "Startup and system"),
    StartAtLogin => ("开机自启动", "Start at login"),
    StartAtLoginInfo => ("系统登录时自动在托盘运行并保持在线", "Run in the tray and stay online after sign-in"),
    AutostartFailed => ("修改开机自启动失败，请检查系统权限", "Could not change start at login. Check system permissions."),
    PreventSleep => ("防止电脑休眠", "Prevent sleep"),
    PreventSleepInfo => ("程序运行期间保持系统与显示器唤醒，避免远程连接中断", "Keep the computer and display awake while the app runs"),
    CloseToTray => ("关闭窗口时默认隐藏至菜单栏", "Close to tray"),
    CloseToTrayInfo => ("关闭主界面后保留在托盘并保持在线，右键托盘图标可退出", "Stay online after closing the window. Quit from the tray menu."),
    Appearance => ("界面外观", "Appearance"),
    RemotePreferences => ("远控偏好", "Remote access preferences"),
    Theme => ("主题外观", "Theme"),
    Dark => ("深色", "Dark"),
    Light => ("浅色", "Light"),
    ClipboardSync => ("自动双向同步剪贴板", "Sync clipboard automatically"),
    ClipboardSyncInfo => ("远控控制模式下自动同步主被控端文本剪贴板", "Sync clipboard text in both directions during remote control"),
    ShareAudioByDefault => ("默认共享本机系统声音", "Share system audio by default"),
    ReceivedFilesFolder => ("文件接收目录", "Received files folder"),
    ReceivedFilesFolderInfo => ("被远程协助时接收到的文件将保存于此，更改后立即对新传输生效", "New incoming files are saved here"),
    ChooseFolder => ("选择目录", "Choose folder"),
    FolderPickerFailed => ("打开目录选择器失败", "Could not open the folder picker"),
    OpenFolder => ("打开目录", "Open folder"),
    OpenReceiveFolderFailed => ("无法打开接收目录", "Could not open the received files folder"),
    RestoreDefault => ("恢复默认", "Restore default"),
    RemoteAccessSecurity => ("远程协助安全", "Remote access security"),
    RemoteAccessSecurityInfo => ("控制访问授权方式与文件互传权限", "Manage incoming connections and file transfers"),
    AllowRemoteSupport => ("允许他人远程协助", "Allow incoming remote support"),
    AllowRemoteSupportInfo => ("开启后，其他设备可通过本机设备 ID 与安全验证发起远程连接", "Allow verified connections to this device ID"),
    RemoteSupportDisabled => ("被控端已关闭远程协助", "The remote device turned off remote assistance"),
    ConnectionApproval => ("连接确认方式", "Connection approval"),
    AcceptedCodes => ("可用验证码", "Accepted codes"),
    AcceptedCodesInfo => ("用于验证进入本机的连接", "Codes allowed for incoming connections"),
    CustomCodeManagement => ("自定义验证码（支持设置、修改与点击查看）", "Manage your custom code"),
    AllowFileTransfers => ("被远程协助时允许文件互传", "Allow file transfers"),
    AllowFileTransfersInfo => ("开启后，可通过复制粘贴、拖拽与主控端双向传输文件", "Allow sending and receiving files with the controlling device"),
    RemoteShortcuts => ("功能快捷键", "Remote shortcuts"),
    RemoteShortcutsInfo => ("配置远控窗口内的快捷控制热键", "Configure shortcuts in the remote window"),
    EnableRemoteShortcuts => ("启用远控窗口快捷热键", "Enable remote shortcuts"),
    EnableRemoteShortcutsInfo => ("在远程桌面窗口内通过快捷键快速切屏、全屏、切换观看模式或断开", "Use shortcuts to switch displays, go full screen, switch modes, or disconnect"),
    ForwardSystemShortcuts => ("透传系统组合键至远端", "Send system shortcuts to the remote device"),
    ForwardSystemShortcutsInfo => ("将 Win 键、Alt+Tab、Alt+F4 等组合键发送到远端", "Send the Windows key, Alt+Tab, Alt+F4, and similar shortcuts to the remote device"),
    ToggleFullscreen => ("进入 / 退出全屏", "Enter or exit full screen"),
    ToggleWatchMode => ("切换「观看模式」与「控制模式」", "Switch between viewing and control"),
    NextRemoteDisplay => ("切换下一个远端显示器", "Switch to the next display"),
    DisconnectCurrent => ("断开当前远程连接", "Disconnect the current session"),
    ReleaseInputFocus => ("释放远端键鼠焦点 / 关闭浮层", "Release input focus or close an overlay"),
    MacKeyMapping => ("远控 macOS 按键映射", "macOS key mapping"),
    ProxySettings => ("代理设置", "Proxy settings"),
    ProxyMode => ("代理模式", "Proxy mode"),
    ProductDescription => ("跨平台高性能原生远程桌面", "High-performance native remote desktop across platforms"),
    CurrentVersionPrefix => ("当前版本：v", "Current version: v"),
    CheckUpdates => ("检查更新", "Check for updates"),
    CheckingUpdates => ("正在连接 GitHub Releases 检查最新版本…", "Checking GitHub Releases for updates…"),
    DownloadUpdate => ("下载并在线升级", "Download update"),
    OpenInBrowser => ("在浏览器打开", "Open in browser"),
    InstallAndRestart => ("立即安装并重启升级", "Install and restart"),
    GitHubRepository => ("GitHub 源码仓库", "Source on GitHub"),
    ReleaseHistory => ("历史发布版本", "Release history"),
    InstallerLaunchFailed => ("启动安装程序失败，请手动运行下载的 MSI", "Could not start the installer. Run the downloaded MSI manually."),
    DropToSend => ("松开鼠标即可加密发送文件至远端", "Drop to send encrypted files"),
    RefreshDisplays => ("刷新屏幕", "Refresh displays"),
    RefreshDisplaysHint => ("重新检测远端热插拔显示器", "Detect changes to remote displays"),
    WaitingForVideo => ("等待画面", "Waiting for video"),
    ViewingMode => ("观看模式", "Viewing"),
    ControllingMode => ("控制中", "Controlling"),
    ViewingModeHint => ("当前仅观看 · 点击或按 Ctrl+Alt+V 切回控制", "Click or press Ctrl+Alt+V to switch to control"),
    RemoteControlUnavailable => ("被控端仅允许观看", "The remote device allows viewing only"),
    SessionOptions => ("选项", "Options"),
    ControllingModeHint => ("当前可操控 · 点击或按 Ctrl+Alt+V 切换为观看模式", "Click or press Ctrl+Alt+V to switch to viewing"),
    DisplayLayout => ("屏幕布局", "Display layout"),
    EnableRemoteAudio => ("开启远端声音", "Enable remote audio"),
    DisableRemoteAudio => ("关闭远端声音", "Mute remote audio"),
    RemoteAudioUnavailable => ("远端未允许共享声音", "The remote device has disabled audio sharing"),
    HideSessionOptions => ("收起会话选项", "Hide session options"),
    ShowSessionOptions => ("更多会话选项", "Show session options"),
    ExitFullscreen => ("退出全屏 (F11)", "Exit full screen (F11)"),
    Fullscreen => ("全屏 (F11)", "Full screen (F11)"),
    HardwareEncoder => ("硬编", "HW encoder"),
    SoftwareEncoder => ("软编", "SW encoder"),
    AbsoluteMouse => ("绝对鼠标", "Absolute mouse"),
    RelativeMouse => ("相对鼠标", "Relative mouse"),
    FitWindow => ("适应窗口", "Fit window"),
    ActualPixels => ("1:1 像素", "1:1 pixels"),
    SendFiles => ("发送文件", "Send files"),
    RefreshVideo => ("刷新画面", "Refresh video"),
    TaskManager => ("任务管理器", "Task Manager"),
    FileExplorer => ("资源管理器", "File Explorer"),
    LockScreen => ("锁屏", "Lock screen"),
    SendClipboard => ("发剪贴板", "Send clipboard"),
    UpdateServerUnavailable => ("无法连接 GitHub 更新服务器，请检查网络或代理设置", "Could not reach GitHub Releases. Check your network or proxy."),
    NoMsiForRelease => ("该版本未提供 Windows MSI 安装包，请前往 GitHub 手动下载", "This release has no Windows MSI. Download it manually from GitHub."),
    MsiDownloadFailed => ("下载安装包失败，请检查网络后重试", "Could not download the installer. Check your network and try again."),
    MsiIntegrityFailed => ("安装包校验失败，请重新检查更新并下载", "The installer failed verification. Check for updates and download it again."),
    CrashTitle => ("RMTDesk 运行异常", "RMTDesk error"),
    StartupError => ("RMTDesk 启动失败", "RMTDesk could not start"),
    Language => ("界面语言", "Language"),
    ShowCode => ("显示验证码", "Show connection code"),
    HideCode => ("隐藏验证码", "Hide connection code"),
    TrayOpen => ("打开 RMTDesk", "Open RMTDesk"),
    TrayCopyId => ("复制本机设备 ID", "Copy this device ID"),
    TrayQuit => ("退出 RMTDesk", "Quit RMTDesk"),
    ConfigRecovered => ("配置文件已损坏，已备份并恢复默认设置", "Settings were corrupted. A backup was saved and defaults restored."),
    DeviceRemoved => ("已移除设备", "Device removed"),
    Undo => ("撤销", "Undo"),
    DisconnectAndQuit => ("断开并退出", "Disconnect and quit"),
    HostSessionActive => ("本机正在被远程协助，退出将断开对方连接", "Someone is connected to this device. Quitting will end their session."),
    Close => ("关闭", "Close"),
}

// Keep both format literals compiler-checked, including named placeholders.
macro_rules! text {
    ($lang:expr, $key:ident) => {
        ($lang).text($crate::i18n::Text::$key)
    };
    ($lang:expr, SharingWith, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("共享中 · {}", $($args)+),
            $crate::i18n::Language::English => format!("Sharing with {}", $($args)+),
        }
    };
    ($lang:expr, FillDeviceTitle, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("填入设备 {title}", $($args)+),
            $crate::i18n::Language::English => format!("Use device {title}", $($args)+),
        }
    };
    ($lang:expr, FillDeviceId, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("填入设备 {grouped}", $($args)+),
            $crate::i18n::Language::English => format!("Use device {grouped}", $($args)+),
        }
    };
    ($lang:expr, RemoveDeviceTitle, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("移除设备 {title}", $($args)+),
            $crate::i18n::Language::English => format!("Remove device {title}", $($args)+),
        }
    };
    ($lang:expr, RemoveRecentDevice, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("从最近连接移除 {grouped}", $($args)+),
            $crate::i18n::Language::English => format!("Remove {grouped} from recent connections", $($args)+),
        }
    };
    ($lang:expr, DisplayIndexOf, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("屏 {}/{}", $($args)+),
            $crate::i18n::Language::English => format!("Display {}/{}", $($args)+),
        }
    };
    ($lang:expr, DisplayIndex, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("屏 {}", $($args)+),
            $crate::i18n::Language::English => format!("Display {}", $($args)+),
        }
    };
    ($lang:expr, DisplayDetails, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("屏 {} · {} ({}×{}){}", $($args)+),
            $crate::i18n::Language::English => format!("Display {} · {} ({}×{}){}", $($args)+),
        }
    };
    ($lang:expr, UpToDate, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("当前已是最新版本（v{} / 远端 v{}）", $($args)+),
            $crate::i18n::Language::English => format!("You’re up to date (installed v{}, latest v{})", $($args)+),
        }
    };
    ($lang:expr, NewVersion, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("发现新版本 v{}（当前 v{}）", $($args)+),
            $crate::i18n::Language::English => format!("Version v{} is available (installed v{})", $($args)+),
        }
    };
    ($lang:expr, DownloadingUpdate, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("正在下载 RMTDesk v{}（{:.2} MB / {:.2} MB）…", $($args)+),
            $crate::i18n::Language::English => format!("Downloading RMTDesk v{} ({:.2} MB / {:.2} MB)…", $($args)+),
        }
    };
    ($lang:expr, DownloadingUpdateUnknown, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("正在下载 RMTDesk v{}（已下载 {:.2} MB）…", $($args)+),
            $crate::i18n::Language::English => format!("Downloading RMTDesk v{} ({:.2} MB downloaded)…", $($args)+),
        }
    };
    ($lang:expr, UpdateReady, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("RMTDesk v{} 安装包已下载完成", $($args)+),
            $crate::i18n::Language::English => format!("RMTDesk v{} is ready to install", $($args)+),
        }
    };
    ($lang:expr, AutoReconnect, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("网络波动，第 {attempt} 次自动重连中…", $($args)+),
            $crate::i18n::Language::English => format!("Connection interrupted. Reconnecting (attempt {attempt})…", $($args)+),
        }
    };
    ($lang:expr, PrimaryDisplay, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("显示器 {} (主)", $($args)+),
            $crate::i18n::Language::English => format!("Display {} (primary)", $($args)+),
        }
    };
    ($lang:expr, CompactPrimaryDisplay, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("屏 {} · 主", $($args)+),
            $crate::i18n::Language::English => format!("{} · Main", $($args)+),
        }
    };
    ($lang:expr, DisplayTab, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("显示器 {}", $($args)+),
            $crate::i18n::Language::English => format!("Display {}", $($args)+),
        }
    };
    ($lang:expr, StreamDetails, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("{} · {} · {} · {:.1} Mbps · 解码 {:.1}ms · 丢包 {:.1}%", $($args)+),
            $crate::i18n::Language::English => format!("{} · {} · {} · {:.1} Mbps · Decode {:.1} ms · Loss {:.1}%", $($args)+),
        }
    };
    ($lang:expr, RemoteDisplays, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("远端显示器（{} 块）", $($args)+),
            $crate::i18n::Language::English => format!("Remote displays ({})", $($args)+),
        }
    };
    ($lang:expr, PrimaryScreen, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("屏 {} · 主", $($args)+),
            $crate::i18n::Language::English => format!("Display {} · Primary", $($args)+),
        }
    };
    ($lang:expr, UpdateParseFailed, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("解析版本信息失败: {e}", $($args)+),
            $crate::i18n::Language::English => format!("Could not read release information: {e}", $($args)+),
        }
    };
    ($lang:expr, UnexpectedCrash, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("RMTDesk v{} 遇到未预期错误:\n{}\n\n详细日志已写入:\n{}", $($args)+),
            $crate::i18n::Language::English => format!("RMTDesk v{} encountered an error:\n{}\n\nThe log was written to:\n{}", $($args)+),
        }
    };
    ($lang:expr, GraphicsError, $($args:tt)+) => {
        match $lang {
            $crate::i18n::Language::Chinese => format!("RMTDesk 图形界面初始化失败:\n{e}\n\n请确认系统显卡驱动支持 OpenGL 2.0+ 或联系开发者反馈日志。", $($args)+),
            $crate::i18n::Language::English => format!("RMTDesk could not start its graphical interface:\n{e}\n\nCheck that your graphics driver supports OpenGL 2.0+ or share the log with the developers.", $($args)+),
        }
    };
}

pub(crate) use text;
