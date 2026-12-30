#!/usr/bin/env bash
# First setup of the relay's machine: Debian 13, run as root once, idempotent.
# Installs podman (with uidmap and passt), podman-compose, nftables and unattended-upgrades, creates the user
# `homeflight` with lingering and podman-restart.service, installs nftables.conf as
# /etc/nftables.conf, turns off password and root SSH logins and allows SSH only for `hf`,
# sets ip_unprivileged_port_start if it is above 80, bounds the journal (journald.conf), turns LLMNR off, and
# enables automatic security updates, with a reboot at 04:30 when one needs it.
# It never touches a router or DNS.
#
# Run from this directory with ADMIN_NETS (space-separated IPv4 addresses or networks allowed
# to SSH), PROXY_IP (who may ask on port 80 for ACME HTTP-01) and GATEWAY_IP
# (the default gateway):
#   sudo ADMIN_NETS="192.0.2.10 198.51.100.0/24" \
#       PROXY_IP=0.0.0.0/0 GATEWAY_IP=192.0.2.1 ./host-setup.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
export DEBIAN_FRONTEND=noninteractive
changed=0

say() {
    echo "host-setup: $1"
    changed=1
}

valid_addr() {
    local octet octets
    [[ $1 =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || return 1
    IFS=. read -r -a octets <<<"$1"
    for octet in "${octets[@]}"; do
        [ "$octet" -le 255 ] || return 1
    done
}

valid_net() {
    local addr=$1 prefix
    if [[ $addr == */* ]]; then
        prefix=${addr#*/}
        addr=${addr%%/*}
        [[ $prefix =~ ^[0-9]{1,2}$ ]] && [ "$((10#$prefix))" -le 32 ] || return 1
    fi
    valid_addr "$addr"
}

if [ "$(id -u)" -ne 0 ]; then
    echo "host-setup: run as root" >&2
    exit 1
fi
if ! id -u hf >/dev/null 2>&1; then
    echo "host-setup: create the administrator user hf first (the Debian installer's user)" >&2
    exit 1
fi
: "${ADMIN_NETS:?set ADMIN_NETS to the space-separated IPv4 addresses or networks allowed to SSH}"
: "${PROXY_IP:?set PROXY_IP to the IPv4 address or network that may ask on port 80: 0.0.0.0/0 for everybody}"
: "${GATEWAY_IP:?set GATEWAY_IP to the IPv4 address of the default gateway}"
if ! valid_net "$PROXY_IP"; then
    echo "host-setup: PROXY_IP must be an IPv4 address or network" >&2
    exit 1
fi
if ! valid_addr "$GATEWAY_IP"; then
    echo "host-setup: GATEWAY_IP must be an IPv4 address" >&2
    exit 1
fi
IFS=' ,' read -r -a admin_nets <<<"$ADMIN_NETS"
if [ ${#admin_nets[@]} -eq 0 ]; then
    echo "host-setup: ADMIN_NETS must list at least one IPv4 address or network" >&2
    exit 1
fi
admin_set=
for net in "${admin_nets[@]}"; do
    if ! valid_net "$net"; then
        echo "host-setup: ADMIN_NETS items must be IPv4 addresses or networks: $net" >&2
        exit 1
    fi
    admin_set="${admin_set:+$admin_set, }$net"
done

# Packages.
missing=()
for package in podman uidmap passt podman-compose nftables unattended-upgrades; do
    if ! dpkg-query -W -f='${Status}' "$package" 2>/dev/null | grep -qx 'install ok installed'; then
        missing+=("$package")
    fi
done
if [ ${#missing[@]} -gt 0 ]; then
    apt-get update
    apt-get install -y --no-install-recommends "${missing[@]}"
    say "installed ${missing[*]}"
fi

# User, subuids for rootless Podman, and lingering.
if ! id -u homeflight >/dev/null 2>&1; then
    useradd --create-home --shell /bin/bash homeflight
    say "created user homeflight"
fi
if ! grep -q '^homeflight:' /etc/subuid 2>/dev/null; then
    usermod --add-subuids 100000-165535 homeflight
    say "gave homeflight subuids for rootless podman"
fi
if ! grep -q '^homeflight:' /etc/subgid 2>/dev/null; then
    usermod --add-subgids 100000-165535 homeflight
    say "gave homeflight subgids for rootless podman"
fi
if [ ! -e /var/lib/systemd/linger/homeflight ]; then
    loginctl enable-linger homeflight
    say "enabled lingering for homeflight"
fi

# Low ports for rootless Podman (Caddy publishes 80 and 443).
current_port_start=$(sysctl -n net.ipv4.ip_unprivileged_port_start 2>/dev/null || echo 1024)
if [ "${current_port_start:-1024}" -gt 80 ]; then
    sysctl_file=/etc/sysctl.d/99-homeflight-ports.conf
    sysctl_desired='net.ipv4.ip_unprivileged_port_start = 80'
    if [ ! -f "$sysctl_file" ] || [ "$(cat "$sysctl_file")" != "$sysctl_desired" ]; then
        printf '%s\n' "$sysctl_desired" >"$sysctl_file"
        chmod 0644 "$sysctl_file"
        say "wrote $sysctl_file"
    fi
    sysctl -p "$sysctl_file" >/dev/null
fi

# Firewall: fill in the lists and addresses, check it, install and load it.
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
sed -e "s|^define ADMIN_NETS = .*|define ADMIN_NETS = { ${admin_set} }|" \
    -e "s|^define PROXY_IP = .*|define PROXY_IP = ${PROXY_IP}|" \
    -e "s|^define GATEWAY_IP = .*|define GATEWAY_IP = ${GATEWAY_IP}|" \
    "$here/nftables.conf" >"$tmp"
nft -c -f "$tmp"
firewall_changed=0
if [ ! -f /etc/nftables.conf ] || ! cmp -s "$tmp" /etc/nftables.conf; then
    install -m 0644 "$tmp" /etc/nftables.conf
    say "wrote /etc/nftables.conf"
    firewall_changed=1
fi
if ! systemctl is-enabled --quiet nftables 2>/dev/null; then
    systemctl enable nftables >/dev/null
    say "enabled nftables.service at boot"
    firewall_changed=1
fi
if [ "$firewall_changed" = 1 ] || ! systemctl is-active --quiet nftables; then
    systemctl restart nftables
    say "loaded the firewall"
fi

# Logs, those of the containers included: at most 200 MB and seven days.
journald_dropin=/etc/systemd/journald.conf.d/homeflight.conf
if [ ! -f "$journald_dropin" ] || ! cmp -s "$here/journald.conf" "$journald_dropin"; then
    install -d -m 0755 "${journald_dropin%/*}"
    install -m 0644 "$here/journald.conf" "$journald_dropin"
    systemctl restart systemd-journald
    say "wrote $journald_dropin"
fi

# Names come from DNS alone: nobody on the provider's network is asked for them, nor answered (5355).
resolved_dropin=/etc/systemd/resolved.conf.d/homeflight.conf
resolved_desired=$'[Resolve]\nLLMNR=no\n'
if systemctl is-active --quiet systemd-resolved 2>/dev/null &&
    ! cmp -s "$resolved_dropin" <(printf '%s' "$resolved_desired"); then
    install -d -m 0755 "${resolved_dropin%/*}"
    printf '%s' "$resolved_desired" >"$resolved_dropin"
    chmod 0644 "$resolved_dropin"
    systemctl restart systemd-resolved
    say "wrote $resolved_dropin"
fi

# SSH: key-only logins, never root, only the administrator user, and no way through to other ports.
sshd_dropin=/etc/ssh/sshd_config.d/00-homeflight.conf
ssh_desired=$'PasswordAuthentication no\nPermitRootLogin no\nAllowUsers hf\nDisableForwarding yes\n'
install -d -m 0755 /etc/ssh/sshd_config.d
if [ ! -f "$sshd_dropin" ] || ! cmp -s "$sshd_dropin" <(printf '%s' "$ssh_desired"); then
    printf '%s' "$ssh_desired" >"$sshd_dropin"
    chmod 0644 "$sshd_dropin"
    say "wrote $sshd_dropin"
    if command -v sshd >/dev/null 2>&1; then
        sshd -t
    fi
    if systemctl is-active --quiet ssh 2>/dev/null; then
        systemctl reload ssh
        say "reloaded ssh"
    fi
fi

# `sudo -iu homeflight` opens no login session: without XDG_RUNTIME_DIR `systemctl --user` fails.
# shellcheck disable=SC2016 # written literally, expanded when homeflight logs in
runtime_line='export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"'
if ! grep -qxF "$runtime_line" /home/homeflight/.profile 2>/dev/null; then
    printf '%s\n' "$runtime_line" >>/home/homeflight/.profile
    say "set XDG_RUNTIME_DIR in homeflight's .profile"
fi

# Containers with `restart: always` (compose.yaml) start again after a reboot.
if [ ! -e /home/homeflight/.config/systemd/user/default.target.wants/podman-restart.service ]; then
    runuser -u homeflight -- env HOME=/home/homeflight \
        XDG_RUNTIME_DIR="/run/user/$(id -u homeflight)" systemctl --user enable podman-restart.service
    say "enabled podman-restart.service for homeflight"
fi

# Automatic security updates. A new kernel runs only after a reboot: at 04:30, the machine's time, the day an update
# asks for one (/run/reboot-required), also with somebody logged in. The containers come back by themselves.
auto_upgrades=/etc/apt/apt.conf.d/20auto-upgrades
upd_desired=$'APT::Periodic::Update-Package-Lists "1";\nAPT::Periodic::Unattended-Upgrade "1";\n'
upd_desired+=$'Unattended-Upgrade::Automatic-Reboot "true";\nUnattended-Upgrade::Automatic-Reboot-WithUsers "true";\n'
upd_desired+=$'Unattended-Upgrade::Automatic-Reboot-Time "04:30";\n'
if [ ! -f "$auto_upgrades" ] || ! cmp -s "$auto_upgrades" <(printf '%s' "$upd_desired"); then
    printf '%s' "$upd_desired" >"$auto_upgrades"
    chmod 0644 "$auto_upgrades"
    say "wrote $auto_upgrades"
fi
if ! systemctl is-enabled --quiet unattended-upgrades 2>/dev/null; then
    systemctl enable --now unattended-upgrades >/dev/null
    say "enabled unattended-upgrades.service"
fi

if [ "$changed" = 0 ]; then
    echo "host-setup: nothing changed"
fi
