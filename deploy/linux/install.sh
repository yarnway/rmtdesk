#!/usr/bin/env bash
set -euo pipefail
umask 077

usage() {
    printf '%s\n' "Usage: sudo bash install.sh --binary ./rmtdesk-server --cert FULLCHAIN --key PRIVATE_KEY --allowlist DEVICES_JSON [--port 443]"
}

fail() {
    printf '%s\n' "$1" >&2
    exit 1
}

binary=''
certificate=''
private_key=''
allowlist=''
port=443
while (($#)); do
    case "$1" in
        --help|-h) usage; exit 0 ;;
        --binary|--cert|--key|--allowlist|--port)
            (($# >= 2)) || fail "Missing value for $1"
            case "$1" in
                --binary) binary=$2 ;;
                --cert) certificate=$2 ;;
                --key) private_key=$2 ;;
                --allowlist) allowlist=$2 ;;
                --port) port=$2 ;;
            esac
            shift 2
            ;;
        *) usage; fail "Unknown option: $1" ;;
    esac
done

[[ $EUID -eq 0 ]] || fail "Run this installer as root on the target Linux server."
[[ $port =~ ^[0-9]{1,5}$ ]] && ((10#$port >= 1 && 10#$port <= 65535)) || fail "Invalid TCP port."
port=$((10#$port))
bind="0.0.0.0:$port"
for input in "$binary" "$certificate" "$private_key" "$allowlist"; do
    [[ -n $input && -r $input && -f $input ]] || fail "Specify a readable binary, certificate, private key and allowlist."
done
[[ -x $binary ]] || fail "rmtdesk-server must be executable."
[[ -d /run/systemd/system ]] || fail "This installer requires systemd."
command -v flock >/dev/null && command -v ss >/dev/null || fail "This installer requires flock and ss."
binary=$(realpath -- "$binary")
exec 9>/run/lock/rmtdesk-cloud-install.lock
flock -n 9 || fail "An RMTDesk cloud installation is already running."

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
unit_src="$script_dir/rmtdesk-cloud.service"
unit_dst="/etc/systemd/system/rmtdesk-cloud.service"
service="rmtdesk-cloud.service"
limits_src="$script_dir/rmtdesk-limits.conf"
limits_dir="$unit_dst.d"
limits_dst="$limits_dir/rmtdesk-limits.conf"
root="/opt/rmtdesk-cloud"
current="$root/current"
account="rmtdesk-cloud"

[[ -f $unit_src ]] || fail "rmtdesk-cloud.service is missing next to install.sh."
[[ -f $limits_src ]] || fail "rmtdesk-limits.conf is missing next to install.sh."
if [[ -e $unit_dst ]] && ! cmp -s -- "$unit_src" "$unit_dst"; then
    fail "An existing systemd unit differs from this installer. Review it before upgrading."
fi
new_limits=false
if [[ -e $limits_dst ]]; then
    cmp -s -- "$limits_src" "$limits_dst" || fail "An existing RMTDesk limits file differs from this installer. Review it before upgrading."
else
    new_limits=true
fi
if [[ -e $current && ! -L $current ]]; then
    fail "The deployment path exists and is not a managed symlink."
fi

# Validate all input before activating a new configuration.
"$binary" check-cloud --bind "$bind" --tls-cert "$certificate" --tls-key "$private_key" --allowlist "$allowlist"
if ! getent passwd "$account" >/dev/null; then
    useradd --system --user-group --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin "$account"
fi
install -d -o root -g "$account" -m 0750 "$root" "$root/releases"
stage=$(mktemp -d "$root/releases/$(date -u +%Y%m%dT%H%M%SZ)-XXXXXX")
chown root:"$account" "$stage"
chmod 0750 "$stage"
install -o root -g "$account" -m 0750 "$binary" "$stage/rmtdesk-server"
install -o root -g "$account" -m 0640 "$certificate" "$stage/fullchain.pem"
install -o root -g "$account" -m 0640 "$private_key" "$stage/privkey.pem"
install -o root -g "$account" -m 0640 "$allowlist" "$stage/devices.json"
printf 'RMTDESK_CLOUD_BIND=%s\n' "$bind" > "$stage/listen.env"
chown root:"$account" "$stage/listen.env"
chmod 0640 "$stage/listen.env"
"$stage/rmtdesk-server" check-cloud --bind "$bind" --tls-cert "$stage/fullchain.pem" --tls-key "$stage/privkey.pem" --allowlist "$stage/devices.json"

previous=$(readlink -- "$current" || true)
activate() {
    local pending="$root/.current.$$"
    ln -s -- "$1" "$pending"
    mv -Tf -- "$pending" "$current"
}
install -o root -g root -m 0644 "$unit_src" "$unit_dst"
if [[ $new_limits == true ]]; then
    install -d -o root -g root -m 0755 "$limits_dir"
    install -o root -g root -m 0644 "$limits_src" "$limits_dst"
fi
systemctl daemon-reload
activate "$stage"

deployed=false
if systemctl restart "$service"; then
    # Type=exec checks that exec succeeded. Wait for the RMTDesk listener as well.
    for _ in 1 2 3 4 5; do
        main_pid=$(systemctl show --property=MainPID --value "$service")
        if [[ $main_pid != 0 ]] && systemctl is-active --quiet "$service" &&
            ss -Hlnpt "sport = :$port" | grep -Fq "pid=$main_pid,"; then
            deployed=true
            break
        fi
        sleep 1
    done
fi

if [[ $deployed != true ]] || ! systemctl enable "$service"; then
    journalctl --unit "$service" --no-pager --lines=20 >&2 || true
    if [[ $new_limits == true ]]; then
        rm -f -- "$limits_dst"
        systemctl daemon-reload
    fi
    if [[ -n $previous ]]; then
        activate "$previous"
        systemctl restart "$service"
    else
        systemctl disable --now "$service" || true
        rm -f -- "$current"
    fi
    fail "Cloud deployment did not become ready."
fi

printf 'RMTDesk cloud is listening on TCP %s. Use tls://<certificate-hostname>:%s in both clients.\n' "$port" "$port"
