# 在阿里云 ECS 部署 RMTDesk 共用服务

RMTDesk 云端服务在同一个 TLS TCP 端口提供信令与中继。用户无需注册或登录账号。服务管理员登记两端设备公钥后，协助方日常只需输入被控端设备 ID 和验证码。服务端 1.1.2 支持更新授权名单，仍兼容 1.1.0 起支持云端连接的桌面端。本文以 Ubuntu 22.04 x86_64、systemd 和 `tls://rmt.example.com:443` 为例。请把示例域名替换为自己的域名。

## 1. 准备 ECS 和域名

- 为 ECS 配置可对外访问的公网地址，将域名的 A 记录指向该地址。
- ECS 安全组和系统防火墙均需入站放行 TCP `443`。两端桌面客户端需能出站访问该端口。若双方网络的公网出口地址固定，可将安全组来源限制到这两个出口。SSH 入站仅向管理来源开放。云端模式仅使用 TCP。 [阿里云 ECS 安全组规则](https://help.aliyun.com/zh/ecs/user-guide/security-group-rules/)
- 为该域名准备受两端客户端信任的 TLS 证书链 `fullchain.pem` 和相应私钥 `privkey.pem`。由系统代理转发时，代理需允许对域名和端口发起 HTTP CONNECT。

## 2. 登记两台电脑

在客户端打开「设置 → 网络 → 公网连接」，使用「复制设备公钥」。也可在 PowerShell 中执行以下命令，路径按实际安装位置修改。

```powershell
$keyFile = Join-Path $env:TEMP 'rmtdesk-public-key.txt'
Start-Process "$env:LOCALAPPDATA\RMTDesk\rmtdesk-client.exe" `
  -ArgumentList '--print-device-public-key' -Wait -RedirectStandardOutput $keyFile
Get-Content $keyFile
```

将两台电脑的 64 位十六进制公钥填入 ECS 上的 `devices.json`。服务端从公钥计算设备 ID。以下示例将两个设备放入同一个授权分组。第一台只可发起连接，第二台只可接受连接。若两端都需要发起和接受连接，两项权限均设为 `true`。

```json
[
  {
    "public_key": "<协助端设备公钥>",
    "group": "team-a",
    "can_connect": true,
    "can_share": false
  },
  {
    "public_key": "<被控端设备公钥>",
    "group": "team-a",
    "can_connect": false,
    "can_share": true
  }
]
```

设备注册时用本机私钥签署服务器的一次性挑战。配对要求双方已登记、处于同一分组且具备相应权限。中继使用短期、一次性的角色票据，仅允许指定的会话双方加入。客户端之间仍使用端到端加密，并由被控端验证验证码或手动确认。`devices.json` 只需登记公钥和权限，验证码直接在两端使用。

## 3. 安装服务

将 Linux 部署包上传到 ECS 并解压。也可在 Linux 上从源码构建，仓库内的 `deploy/linux/` 包含安装脚本和 systemd 单元文件。

```bash
cargo build --locked --release -p rmtdesk-server
```

在部署包解压目录执行以下命令。若从源码构建，脚本使用 `deploy/linux/install.sh`，`--binary` 使用 `target/release/rmtdesk-server`。将证书路径替换为 ECS 上的实际路径。

```bash
chmod +x ./rmtdesk-server
sudo bash ./install.sh \
  --binary ./rmtdesk-server \
  --cert /etc/letsencrypt/live/rmt.example.com/fullchain.pem \
  --key /etc/letsencrypt/live/rmt.example.com/privkey.pem \
  --allowlist ./devices.json
```

安装器验证配置后安装到 `/opt/rmtdesk-cloud/`，使用独立服务账号运行，并设置开机自启。若使用 `--port` 修改监听端口，需同步更新安全组、防火墙和客户端地址。更新证书或软件时，用新文件重新运行同一命令。启动检查失败时自动恢复上一份已安装配置。重启时服务先停止接受新连接，再关闭现有 TLS 信令和中继，客户端随后重新登记。

```bash
systemctl status rmtdesk-cloud
sudo journalctl -u rmtdesk-cloud --no-pager -n 30
```

服务端最多同时处理 128 个尚未完成验证的连接，每个来源公网 IP 最多同时处理 16 个。TLS 握手与认证共用 10 秒时限。包含握手在内，全局最多 1024 个连接，同一公网 IP 最多 64 个。信令连接和中继两端分别计数。同一个出口 IP 下的设备共享限额。从 1.1.7 起，每台设备最多同时参与 8 个待建立或已建立的中继会话，结束会话后释放额度。安装器将服务的文件描述符上限设为 4096。

### 在线变更设备权限

服务端升级至 1.1.2 后，可以在运行期间加载新的 `devices.json`。当设备被移除、两端被划入不同分组，或相应角色权限被取消时，已有中继会话和未兑换票据随之失效。其他仍获授权的会话继续传输。格式无效时，服务继续执行上次成功加载的名单。若要撤销全部设备，使用空数组 `[]`。

在包含新版 `devices.json` 的目录执行以下命令。同一把安装锁防止更新名单时另一进程切换部署版本。

```bash
sudo flock /run/lock/rmtdesk-cloud-install.lock bash -s -- ./devices.json <<'SH'
set -euo pipefail
source_list=$(realpath -e -- "$1")
cd /opt/rmtdesk-cloud/current
candidate=$(mktemp .devices.XXXXXX)
trap 'rm -f -- "$candidate"' EXIT
install -o root -g rmtdesk-cloud -m 0640 "$source_list" "$candidate"
./rmtdesk-server check-cloud --tls-cert fullchain.pem --tls-key privkey.pem --allowlist "$candidate"
mv -T -- "$candidate" devices.json
systemctl kill --kill-who=main --signal=HUP rmtdesk-cloud.service
SH
sudo journalctl -u rmtdesk-cloud --no-pager -n 15
```

日志出现 `cloud allowlist reloaded` 表示新名单已生效。1.1.2 桌面端按云端验证过的设备分别限制输错验证码，并保留被控端的总失败上限。自动重连仅接受发给原协助设备的票据，修改自定义验证码或连接验证方式会让旧重连票据失效。

## 4. 接入和验收

1. 在两端打开「设置 → 网络 → 公网连接」，填入同一个 `tls://rmt.example.com:443`，点击「测试并接入」。省略端口时使用 TCP `443`。
2. 确认两端均显示「在线」。若提示设备未授权，核对当前客户端的公钥与名单，确认最新名单已应用。若提示 TLS 错误，核对客户端的系统日期时间、服务地址、证书域名、完整证书链和有效期。两端可使用不同的时区，应用日志使用带 `Z` 后缀的 UTC 时间。
3. 在协助端输入被控端的 9 位设备 ID 和验证码，选择「观看」或「控制」并发起。按现场需要验证画面、键鼠及断线重连。

在外网可先检查 DNS、证书和协议协商。设备注册与会话以客户端验收结果为准。

```bash
openssl s_client -connect rmt.example.com:443 -servername rmt.example.com \
  -verify_hostname rmt.example.com -verify_return_error -alpn rmtdesk-cloud/1 </dev/null
```

如需统一部署客户端，可在构建前设置 `RMTDESK_DEFAULT_CLOUD_SERVER=tls://rmt.example.com:443`。新安装首次启动会使用该地址，已有客户端沿用已保存的设置。使用私有 CA 时，在两台客户端启动前将 `RMTDESK_CLOUD_CA_FILE` 指向受信的 CA PEM 文件，客户端仍验证域名和证书链。
