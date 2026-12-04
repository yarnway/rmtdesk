use std::borrow::Cow;

use super::Language;

// Older peers send plain text. Translate known protocol notices at display time, while
// preserving names, paths, and any unrecognized diagnostic details exactly as received.
pub(crate) fn peer_notice(language: Language, message: &str) -> Cow<'_, str> {
    if language == Language::Chinese {
        return Cow::Borrowed(message);
    }

    let mut detail = message;
    let mut translated = String::new();
    while let Some((tail, prefix)) = PREFIXES
        .iter()
        .find_map(|(zh, en)| detail.strip_prefix(zh).map(|tail| (tail, en)))
    {
        translated.push_str(prefix);
        detail = tail;
    }

    if let Some((filename, result)) = detail
        .strip_prefix("已接收 ")
        .and_then(|received| received.rsplit_once("（SHA-256 校验通过，"))
        .and_then(|(filename, result)| result.split_once('）').map(|result| (filename, result)))
    {
        let (speed, suffix) = result;
        translated.push_str(&format!(
            "Received {filename} (SHA-256 verified, {speed}){suffix}"
        ));
        return Cow::Owned(translated);
    }

    let tail = exact_notice(detail).unwrap_or(detail);
    if translated.is_empty() {
        Cow::Borrowed(tail)
    } else {
        translated.push_str(tail);
        Cow::Owned(translated)
    }
}

const PREFIXES: &[(&str, &str)] = &[
    ("signaling error: ", "Connection server: "),
    ("session closed: ", "Session closed: "),
    ("已拒绝连接：", "Connection declined: "),
    ("发送视频流中断：", "Video stream interrupted: "),
    ("远端连接波动断开：", "Peer connection lost: "),
    ("网络中断且多次自动重连失败：", "Could not reconnect: "),
    ("无法启动远端画面解码：", "Could not start video decoding: "),
    ("心跳发送失败：", "Could not reach the remote device: "),
    ("远端画面解码中断：", "Video decoding stopped: "),
    ("远程连接中断：", "Remote connection interrupted: "),
    (
        "无法解析服务器地址: ",
        "Could not resolve the server address: ",
    ),
    ("域名解析失败: ", "DNS lookup failed: "),
    (
        "连接信令服务器失败: ",
        "Could not connect to the connection server: ",
    ),
    (
        "无法访问接收目录: ",
        "Cannot access the received files folder: ",
    ),
    (
        "无法在接收目录创建文件: ",
        "Cannot create a file in the received files folder: ",
    ),
    ("文件分块偏移异常 ", "Unexpected file chunk offset "),
    ("写入文件失败: ", "Could not write the file: "),
    ("刷新文件缓冲失败: ", "Could not flush the file buffer: "),
    ("完成文件写入失败: ", "Could not finish writing the file: "),
    ("保存文件失败: ", "Could not save the file: "),
    ("保存接收文件失败: ", "Could not save the received file: "),
];

fn exact_notice(message: &str) -> Option<&'static str> {
    Some(match message {
        "无效的握手消息" => "Invalid handshake message",
        "设备 ID 不匹配" => "Device ID mismatch",
        "鉴权协议错误" => "Authentication protocol error",
        "重连会话已过期，请重新输入验证码连接" => {
            "The reconnect session expired. Enter the connection code again."
        }
        "本机已取消共享" => "Screen sharing cancelled",
        "本机授权已变更，请重新发起连接" => "Access permissions changed. Start a new connection.",
        "获准共享的屏幕已不可用" => "The approved display is no longer available.",
        "被控端已关闭远程协助" => "The remote device turned off remote assistance",
        "远端已保存文件" => "The remote device saved the file",
        "被控端无法接收文件" => "The remote device could not receive the file",
        "被控端无法保存或校验文件" => "The remote device could not save or verify the file",
        "应用已退出" => "The app has closed",
        "已停止本机共享" => "Screen sharing stopped",
        "长时间未收到远端响应" => "The remote device stopped responding",
        "对方已取消连接" | "控制端已取消连接" => {
            "The other device cancelled the connection"
        }
        "被控方已拒绝共享请求" | "已拒绝远程共享请求" => {
            "Screen sharing request declined"
        }
        "会话已结束" | "已结束远程会话" => "The remote session ended",
        "被控端已关闭文件互传权限" => "The remote device has disabled file transfers",
        "当前为仅观看模式，不允许文件传输" => {
            "File transfers are unavailable in viewing mode"
        }
        "控制端已断开连接" | "控制端已结束会话" => {
            "The controlling device disconnected"
        }
        "正在查找远端设备…" => "Looking for the remote device…",
        "远程主机" => "Remote device",
        "已取消重连" => "Reconnection cancelled",
        "信令尚未恢复" => "The connection server is still unavailable",
        "尚未连接信令服务器，请检查网络与服务器配置" => {
            "You are offline. Check your network and connection server settings."
        }
        "已取消连接" => "Connection cancelled",
        "正在与信令服务协商连接路径…" => "Finding the best route…",
        "正在建立加密连接…" => "Opening an encrypted connection…",
        "远端设备暂时无法连接" => "The remote device is temporarily unavailable",
        "对端握手响应无效" => "Invalid handshake response from the remote device",
        "设备身份签名格式错误" => "Invalid device identity signature format",
        "对方设备身份校验失败，可能存在中间人风险" => {
            "Could not verify the remote device identity. The connection may have been intercepted."
        }
        "等待对方响应超时" => "The remote device did not respond in time",
        "本机未获云端发起连接权限" => "This device is not authorized to start a remote session",
        "配对响应与目标设备不一致" => "The server returned a different device than the one requested",
        "模拟链路断开" => "Simulated network interruption",
        "被控方已结束共享" => "The remote device stopped sharing",
        "无法读取本地文件" => "Could not read the local file",
        "连接中断，文件未传完" => "Connection interrupted before the file finished sending",
        "等待远端保存确认超时" => "The remote device did not confirm that the file was saved",
        "H.264 解码线程已结束" => "The H.264 decoder stopped",
        "信令服务未运行" => "The connection server is offline",
        "信令连接中断" => "Connection to the server was lost",
        "连接信令服务器超时" => "The connection server did not respond in time",
        "信令发送失败" => "Could not send the request to the connection server",
        "当前未连接信令服务器" => "Not connected to the connection server",
        "UDP 传输通道已关闭或超时" => "The UDP connection closed or timed out",
        "服务器访问令牌校验失败" => "The server access token was rejected",
        "不能连接本机自身的设备 ID" => "You cannot connect to your own device ID",
        "目标设备已离线，请确认对方在线状态" => "The remote device is offline",
        "未找到在线设备，请核对设备 ID 并确认对方已连接服务器" => {
            "Device not found. Check its ID and make sure it is online."
        }
        "对方已关闭「允许他人远程协助」" => {
            "The remote device has disabled incoming support"
        }
        "当前未开启远程协助或验证码已失效" => {
            "Remote support is unavailable or the code is no longer valid"
        }
        "验证码已过期，请被控方重新生成" => {
            "The code has expired. Ask for a new one."
        }
        "尝试过于频繁，请稍后再试" => "Too many attempts. Try again later.",
        "验证码或访问密码错误" => "Incorrect connection code or password",
        "文件超过单文件 2 GiB 传输上限" => "The file exceeds the 2 GiB per-file limit",
        "传输已存在" => "This transfer already exists",
        "未知的文件传输 ID" => "Unknown file transfer ID",
        "文件分块超出声明大小上限" => "A file chunk exceeded the declared size",
        "SHA-256 完整性校验失败，文件已丢弃" => {
            "SHA-256 verification failed. The file was discarded."
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_known_notices_without_modifying_peer_data() {
        assert_eq!(
            peer_notice(Language::English, "已拒绝连接：验证码或访问密码错误"),
            "Connection declined: Incorrect connection code or password"
        );
        assert_eq!(
            peer_notice(
                Language::English,
                "远程连接中断：session closed: UDP 传输通道已关闭或超时"
            ),
            "Remote connection interrupted: Session closed: The UDP connection closed or timed out"
        );
        assert_eq!(
            peer_notice(
                Language::English,
                r"已接收 项目.docx（SHA-256 校验通过，7.0 MB/s） -> C:\文件"
            ),
            r"Received 项目.docx (SHA-256 verified, 7.0 MB/s) -> C:\文件"
        );
        assert_eq!(
            peer_notice(Language::English, "未知设备的自定义原因"),
            "未知设备的自定义原因"
        );
        assert_eq!(
            peer_notice(Language::Chinese, "验证码或访问密码错误"),
            "验证码或访问密码错误"
        );
    }
}
