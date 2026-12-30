#!/usr/bin/env bash
# Checks the deployment files: compose.yaml parses with podman-compose and publishes 80/tcp,
# 443/tcp and 7842/udp, every service is hardened (read_only, cap_drop ALL,
# no-new-privileges), restarts at boot and logs to the journal, which journald.conf bounds, Caddy
# keeps no request in a log (logs-test.sh runs it to see), net alone owns the network (pasta) and publishes
# ports, the Containerfiles copy every workspace manifest, the server mailbox is off, iroh-relay carries nothing,
# nftables.conf parses with nft (when installed), the scripts parse with bash, ddns.sh does what
# ddns-test.sh asks, preflight.sh what preflight-test.sh asks, and
# host-setup.sh and iroh-cert.sh pass shellcheck (when installed).
set -euo pipefail
cd "$(dirname "$0")"

# podman-compose 1.0.3 has no `config` subcommand: `--dry-run up` parses the file. These values
# only satisfy the ${...:?} substitutions, and
# HF_TLS_DIR points at /tmp so the dry run does not create ./tls in the repository.
export HF_DOMAIN="${HF_DOMAIN:-relay.example}"
export HF_ORIGIN="${HF_ORIGIN:-https://${HF_DOMAIN}}"
export HF_IROH_ORIGIN="${HF_IROH_ORIGIN:-https://iroh.${HF_DOMAIN}}"
export HF_PIPE_BYTES_PER_SECOND="${HF_PIPE_BYTES_PER_SECOND:-6250000}"
export HF_PUSH_KEYS_HEX="${HF_PUSH_KEYS_HEX:-00}"
export HF_TLS_DIR="${HF_TLS_DIR:-/tmp}"
export HF_ACME_CA="${HF_ACME_CA:-https://ca.example/directory}"
# podman-compose 1.3.0 creates the volume even in a dry run; iroh-cert.sh must find only one.
created=0
podman volume exists hf-check_caddy_data 2>/dev/null || created=1
status=0
out=$(podman-compose -p hf-check -f compose.yaml --dry-run up 2>&1) || status=$?
if [ "$created" = 1 ]; then podman volume rm hf-check_caddy_data >/dev/null 2>&1 || true; fi
if [ "$status" != 0 ]; then
    printf '%s\n' "$out" >&2
    echo "check: compose.yaml does not parse" >&2
    exit 1
fi

python3 - <<'EOF'
import pathlib
import re
import sys

import tomllib
import yaml

with open("compose.yaml") as f:
    services = yaml.safe_load(f).get("services", {})

problems = []
for name, svc in services.items():
    if svc.get("read_only") is not True:
        problems.append(f"{name}: read_only is not true")
    if "ALL" not in [str(c).upper() for c in svc.get("cap_drop", [])]:
        problems.append(f"{name}: cap_drop does not drop ALL")
    opts = [str(o).replace("=", ":") for o in svc.get("security_opt", [])]
    if not any(o.startswith("no-new-privileges") for o in opts):
        problems.append(f"{name}: no-new-privileges is missing")
    if svc.get("restart") != "always":
        problems.append(f"{name}: restart is not always (it would stay down after a reboot)")
    if (svc.get("logging") or {}).get("driver") != "journald":
        problems.append(f"{name}: its logs have no limit of size and age (logging: journald)")
    if name == "net":
        if svc.get("network_mode") != "pasta":
            problems.append("net: network_mode is not pasta (clients' addresses would be lost)")
        for port in ("80:80/tcp", "443:443/tcp", "7842:7842/udp"):
            if port not in svc.get("ports", []):
                problems.append(f"net: does not publish {port}")
        if "net.ipv4.tcp_notsent_lowat" not in svc.get("sysctls", {}):
            problems.append("net: tcp_notsent_lowat is not set (slow receivers would be cut)")
        continue
    if svc.get("network_mode") != "service:net":
        problems.append(f"{name}: does not share the network of net")
    if svc.get("ports"):
        problems.append(f"{name}: publishes ports")
# podman-compose 1.3.0 adds a service's own environment to the substitution values, unexpanded:
# an entry that refers to its own name gets the literal text back, so neither its `:-` default nor
# its `:?` error applies. No default may do that, and the CA must fail when it is missing.
for name, svc in services.items():
    for key, value in (svc.get("environment") or {}).items():
        if re.search(r"\$\{" + key + r":?-", str(value)):
            problems.append(f"{name}: the default of {key} stays unexpanded in podman-compose 1.3.0")
        if re.search(r"\$\{HF_ACME_CA\b", str(value)) and (
            key == "HF_ACME_CA" or ":?" not in str(value)
        ):
            problems.append(f"{name}: a missing HF_ACME_CA would not stop the start")

if "443:443/udp" in services["net"].get("ports", []):
    problems.append("net: publishes 443/udp, where nothing listens (Caddy speaks HTTP/1.1 only)")

journald = pathlib.Path("journald.conf").read_text()
for key in ("SystemMaxUse", "MaxFileSec", "MaxRetentionSec"):
    if not re.search(rf"^{key}=\d", journald, re.M):
        problems.append(f"journald.conf: {key} is not set")

caddyfile = pathlib.Path("Caddyfile").read_text()
if not re.search(r"^\tlog default \{[^}]*^\t\texclude http$", caddyfile, re.M):
    problems.append("Caddyfile: the default log would hold the requests that fail")
logs = re.findall(r"^\tlog \{\n(.*?)^\t\}", caddyfile, re.M | re.S)
if any(f"{field} delete" not in log for log in logs for field in ("request", "resp_headers")):
    problems.append("Caddyfile: a site's log would hold its requests")

if "net" not in services:
    problems.append("compose.yaml: no net service to hold the network")

with open("hf-relay.toml", "rb") as f:
    relay = tomllib.load(f)
if relay.get("mailbox", {}).get("enabled", False):
    problems.append("hf-relay.toml: [mailbox] is enabled")
if any("MAILBOX" in str(key).upper() for key in services["hf-relay"].get("environment") or {}):
    problems.append("compose.yaml: hf-relay's environment changes [mailbox]")

with open("iroh-relay.toml", "rb") as f:
    if tomllib.load(f).get("access") != {"allowlist": []}:
        problems.append("iroh-relay.toml: it would carry sends without counting them (access)")
if "127.0.0.1:8443" in caddyfile:
    problems.append("Caddyfile: iroh's protocol does not go to hf-relay")

# A build sees only what its Containerfile copies: every source must exist, and every workspace
# member's manifest must be there or cargo refuses to load the workspace.
with open("../../Cargo.toml", "rb") as f:
    workspace = tomllib.load(f)["workspace"]
root = pathlib.Path("../..")
excluded = [pathlib.Path(p) for p in workspace.get("exclude", [])]
members = set()
for pattern in workspace["members"]:
    for path in root.glob(pattern):
        rel = path.relative_to(root)
        if (path / "Cargo.toml").is_file() and (str(rel) in workspace["members"] or rel not in excluded):
            members.add(rel)
for containerfile in sorted(pathlib.Path(".").glob("Containerfile.*")):
    copied = []
    for line in containerfile.read_text().splitlines():
        words = line.split()
        if words[:1] == ["COPY"] and not words[1].startswith("--"):
            copied += [pathlib.Path(w) for w in words[1:-1]]
    for source in copied:
        if not (root / source).exists():
            problems.append(f"{containerfile}: copies {source}, which does not exist")
    needed = [pathlib.Path(p) for p in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")]
    needed += [member / "Cargo.toml" for member in sorted(members)]
    for path in needed:
        if not any(path == c or c in path.parents for c in copied):
            problems.append(f"{containerfile}: does not copy {path}")

if problems:
    sys.exit("\n".join("check: " + p for p in problems))
EOF

if command -v nft >/dev/null 2>&1; then
    # In a namespace of its own it needs no root.
    if ! unshare -rn nft -c -f nftables.conf; then
        echo "check: nftables.conf does not parse" >&2
        exit 1
    fi
else
    echo "check: nft not installed, skipping nftables.conf"
fi

bash -n host-setup.sh smoke.sh iroh-cert.sh logs-test.sh site-test.sh
./ddns-test.sh
./preflight-test.sh

if command -v shellcheck >/dev/null 2>&1; then
    if ! shellcheck host-setup.sh iroh-cert.sh preflight.sh preflight-test.sh; then
        echo "check: shellcheck failed" >&2
        exit 1
    fi
else
    echo "check: shellcheck not installed, skipping host-setup.sh and iroh-cert.sh"
fi

echo "check: ok"
