# A relay of your own

Bringing up a server for Homeflight, from the machine to the firewall. Commands run on the relay
machine unless a step says otherwise; replace `<domain>` with your domain. The apps then take
`https://relay.<domain>` in Settings, under Advanced.

The guide is for a machine with a public IPv4 address of its own. If yours is behind NAT, or something
else already has 443/tcp there, read "Behind NAT" in step 2 first. On a phone, nothing arrives through your relay
while the app is closed: only the project's relay can wake the published apps, since the keys for that belong
to them. Leave `hf-push` out of step 6, unless you publish apps of your own. The signed key list of step 5
(`HF_PUSH_KEYS_HEX`) is needed all the same: without it nothing starts.

## Address layout

| Public port | What |
|---|---|
| 443/tcp | Caddy: TLS for `relay.<domain>` and `iroh.relay.<domain>` |
| 7842/udp | `iroh-relay` QUIC address discovery |
| 80/tcp | ACME HTTP-01 challenge; every other path redirects |

The origins are `https://relay.<domain>` and `https://iroh.relay.<domain>`. The deployment is IPv4 only (no AAAA
records). The pipe gets half of the measured upload, in bytes per second (step 8). Choose
the origins before there are devices: they are kept on each one (MIGRATION.md, "The origin").

## 1. The machine

A dedicated machine (or a VM with nothing else), Debian 13 minimal, with the installer's user
named `hf` (it has sudo; SSH will only allow `hf`). Disk encryption is recommended. Without it, whoever takes the disk gets the
TLS keys (revoked by deleting Caddy's `caddy_data` volume and letting Caddy obtain a new
certificate: RECOVERY step 5) and, if you use push, its credentials (revoked by revoking the APNs
key and FCM service account and rotating the push keys: RECOVERY steps 2 and 3); never the users'
files, which are end-to-end encrypted. To encrypt the disk, choose "Guided - use entire disk and
set up encrypted LVM" in the Debian installer and only the "standard system utilities" and "SSH
server" tasks; without encryption just install the "standard system utilities" and "SSH server"
tasks.

Check:

```sh
cat /etc/debian_version          # 13.x
id hf                            # the administrator user, with sudo
lsblk -o NAME,TYPE,FSTYPE        # optional; shows crypto_LUKS when the disk is encrypted
```

## 2. The ports

Leave 443/tcp, 7842/udp and 80/tcp open to everybody in the provider's firewall, if it has one, and 22/tcp to
the administrators' addresses alone. The machine should have no way into any other network of yours: whoever breaks into
it should find nothing more.

### Behind NAT

Forward those three ports to the machine, and turn UPnP off in the router. If public 443/tcp has another owner:

- forward another public port to the machine's 443/tcp, and write it in both origins, everywhere this guide uses one
  (`https://relay.<domain>:<port>`);
- certificates come by HTTP-01, which always asks on public port 80. If another web server has it, have that one pass
  `/.well-known/acme-challenge/` of both names to the machine's port 80, with the Host intact, and give its address as
  `PROXY_IP` in step 4.

Choose the port well: the relay's origin is kept on every device, so changing it means setting the relay again on each.

Check, from another network:

```sh
nc -zvw5 relay.<domain> 443        # open
nc -zuvw5 relay.<domain> 7842      # open
nc -zvw5 relay.<domain> 22         # must fail
```

## 3. DNS

Create two A records with the machine's public address, both with TTL 300, and no AAAA:

- `relay.<domain>`
- `iroh.relay.<domain>`

Check:

```sh
dig +short relay.<domain>          # an IPv4 address
dig +short iroh.relay.<domain>     # an IPv4 address
```

### Dynamic DNS (optional)

Only for a machine whose public address changes. `ddns.sh` keeps both names (`$HF_DOMAIN` and `iroh.$HF_DOMAIN`) on the IPv4 an
address-echo URL returns and, when `DDNS_UPDATE_URL_V6` is set, on the first global IPv6 from
`ip -6 addr`; it publishes no AAAA record while `/etc/nftables.conf` drops IPv6, as this one
does, and says so when one is left from before. It compares them with what the
names resolve to, and calls the provider's API only for a record that differs. The two update URLs are templates (`{name}` becomes the record name,
`{ip}` the address) and updates are HTTP `GET` with `Authorization: Bearer <DDNS_TOKEN>`. Put
`DDNS_ECHO_URL_V4`, `DDNS_UPDATE_URL_V4` and `DDNS_TOKEN` in `.env` if this script is used. As `homeflight`, once the machine is set up (steps 4 and 5):

```sh
install -d -m 0755 ~/.config/systemd/user
install -m 0644 ddns.service ddns.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now ddns.timer
```

`ddns.timer` runs it every 5 minutes and 1 minute after boot. Check its journal with
`journalctl --user -u ddns.service`.

## 4. `host-setup.sh`

Copy a checkout of this repository to `~/homeflight` of `hf` on the machine. Log in as `hf`; use `sudo -iu homeflight` for
the podman steps. Then as root, in `server/deploy`, with the administrators' addresses (or
networks), who may ask on port 80 (`0.0.0.0/0`, everybody, unless another web server passes it on: "Behind NAT") and
the machine's default gateway:

```sh
sudo ADMIN_NETS="192.0.2.10 198.51.100.0/24" \
    PROXY_IP=0.0.0.0/0 GATEWAY_IP=192.0.2.1 ./host-setup.sh
```

It installs `podman` (with `uidmap` and `passt`), `podman-compose`, `nftables` and `unattended-upgrades`, creates
`homeflight` with lingering and subuids, sets `XDG_RUNTIME_DIR` in its `.profile` (so that
`systemctl --user` works after `sudo -iu homeflight`), enables its `podman-restart.service`
(which starts the containers again after a reboot), writes `nftables.conf` with those values to
`/etc/nftables.conf`, sets `PasswordAuthentication no`, `PermitRootLogin no`, `AllowUsers hf` and `DisableForwarding yes`
(no `ssh -L`, `-D` or `-A` through this machine), turns LLMNR off in `systemd-resolved` when it runs,
keeps the machine's logs, those of the containers included, for seven days and 200 MB at most
(`journald.conf`), leaves `ip_unprivileged_port_start` alone when it is already 80 or lower (and sets it in
`/etc/sysctl.d/99-homeflight-ports.conf` otherwise), and enables automatic security updates. It
never touches a router or DNS. A second run prints
`host-setup: nothing changed`.

When an update needs a reboot, as a new kernel does, the machine reboots by itself at the next 04:30 of its own clock
(`timedatectl` says its time zone), and never otherwise. Everything is cut for a minute or two: the containers come back
by themselves, the apps connect again, and a transfer that was cut goes on. For another hour, change it in
`host-setup.sh`, which writes `/etc/apt/apt.conf.d/20auto-upgrades`. `ls /run/reboot-required` says whether one is due.

The firewall accepts 443/tcp and 7842/udp from anywhere (443/tcp at most 600
connections at a time from each address; `ADMIN_NETS` and the gateway have no cap, and
`nftables-test.sh` checks it), 80/tcp only from `PROXY_IP`, SSH only from `ADMIN_NETS`, ICMPv4
`destination-unreachable` and `time-exceeded`, and `echo-request` rate-limited to 5 per second.
Outbound is IPv4 only: established, loopback, DNS, NTP, 80/tcp and 443/tcp, the gateway, and the
same ICMP; private destinations are dropped, and IPv6 is dropped. Nothing
assumes that your own network is reachable: in `/etc/resolv.conf` the DNS server must be the gateway or a public one.

Then give the checkout to `homeflight`, who cannot enter the home of `hf`, and go on in the new place:

```sh
sudo mv ~/homeflight /home/homeflight/homeflight
sudo chown -R homeflight:homeflight /home/homeflight/homeflight
```

The `passt` of a new Debian 13 stalls transfers: before step 6 do "pasta" (below), and run `./preflight.sh` once `.env`
is filled in.

Check:

```sh
id homeflight
loginctl show-user homeflight -p Linger            # Linger=yes
sudo nft list chain inet homeflight input
sudo sshd -T | grep -E '^(allowusers|disableforwarding|passwordauthentication|permitrootlogin) '  # hf, yes, no, no
sysctl net.ipv4.ip_unprivileged_port_start         # 80 or lower
systemctl is-enabled nftables unattended-upgrades
apt-config dump | grep Automatic-Reboot            # true, 04:30
resolvectl llmnr                                   # no, everywhere
systemd-analyze cat-config systemd/journald.conf | grep -E '^(SystemMaxUse|MaxFileSec|MaxRetentionSec)='
sudo -iu homeflight systemctl --user is-enabled podman-restart.service   # enabled
```

## 5. Secrets and `env` (KEYS.md)

On your own computer, follow `KEYS.md` (`hf-push keys new-signer`, `new-box`, `sign`). Copy
`push_key_1` to the machine; the signer file never goes to the server.

Log in as `hf`, then `sudo -iu homeflight`, in the repository's `server/deploy`:

```sh
cp env.example .env
chmod 600 .env
install -d -m 0700 secrets
install -d -m 0755 tls
openssl rand -hex 32 > secrets/push_secret        # 64 hex digits, shared by hf-relay and hf-push
# copy your push_key_1, apns_key.p8 and fcm_service_account.json here, then:
podman unshare sh -c 'chown 65532:65532 secrets/* && chmod 0600 secrets/*'
```

The last line closes the secrets: nobody else on the machine reads them, and 65532, the user of the `hf-relay` and
`hf-push` images, does. `podman unshare` is needed because outside the containers that user is one of `homeflight`'s
subuids, so `ls -l` shows a large number as the owner. It lasts through `down`, `up -d`, updates and reboots. Run it
again whenever you put a file there: replace one with `cp -f`, and read one with `podman unshare cat secrets/<file>`.
`preflight.sh` refuses to go on if they are open.

Fill `.env`: `HF_DOMAIN=relay.<domain>`, `HF_ORIGIN=https://relay.<domain>`,
`HF_IROH_ORIGIN=https://iroh.relay.<domain>`, `HF_PUSH_KEYS_HEX=<hex from hf-push keys sign>`,
`HF_PIPE_BYTES_PER_SECOND` (step 8), and keep `HF_ACME_CA` as copied
(Let's Encrypt production; it must be set). The APNs and FCM files are
needed when push is enabled.

The files that git keeps are the same for everybody, and `preflight.sh` refuses to go on if they were edited. What is
yours and cannot go in `.env` goes in copies, in `local/`, which git ignores:

```sh
mkdir -p local
cp hf-push.toml local/       # when you publish apps: put the ids of your Firebase project and Apple key
```

and in `.env` `HF_PUSH_TOML=./local/hf-push.toml`. After an update, `diff` the copy with the file it came from. `HF_SITE=<name>` in `.env` serves `site/` (the page of the invitation links)
under that name, in plain http, for a web server that holds its certificate; without it no page is served. That server is
on this machine's loopback, or sends `X-Forwarded-Proto: https`: everybody else is sent to `https://<name>`.
`HF_WELL_KNOWN=./local/well-known` serves your copy of `site/.well-known/`, with the ids of your apps in place of
`REPLACE_`. `HF_SITE_FILES=./local/site` serves the finished site (`site/README.md`) in place of `site/`; then
`HF_WELL_KNOWN=./local/site/.well-known`.

Check:

```sh
ls -ld .env secrets secrets/* tls    # -rw------- .env, drwx------ secrets, -rw------- each file in it
grep -E '^HF_(DOMAIN|ORIGIN|IROH_ORIGIN|PUSH_KEYS_HEX|PIPE_BYTES_PER_SECOND|ACME_CA)=' .env
```

## 6. Start the services

As `homeflight` (`sudo -iu homeflight`), in `server/deploy`. Caddy obtains certificates for
`relay.<domain>` and `iroh.relay.<domain>` by HTTP-01 on port 80; `iroh-cert.sh` copies the certificate and key for `iroh.relay.<domain>` from Caddy's data
volume to `tls/`, where `iroh-relay` reads them.

The four services share the network namespace of a fifth container, `net`, which only runs a
pause process (`network_mode: pasta`, which keeps the clients' real addresses). Only Caddy's
ports and 7842/udp are published, and the services talk over `127.0.0.1`. `podman-compose`
starts `net` with whichever service needs it, and each service can crash or be restarted alone.
After a change to `Caddyfile`, run
`./logs-test.sh <caddy binary>` on your computer, with the version `compose.yaml` pins (it needs no
container and fails when Caddy writes who asked or for what) and `./site-test.sh <caddy binary> [<folder>]` (every page of `site/`, or of the finished site, is
served with its headers, and nothing else of that directory), then `podman-compose restart caddy` (`up -d` does not see it). After
a change to `compose.yaml`, `up -d` recreates every container, with a short cut; the
certificates stay in the `caddy_data` volume. Never restart `net` alone. It is the one container that
does not come back by itself: if it dies or is restarted, run
`podman-compose down && podman-compose up -d caddy hf-relay iroh-relay` (with `hf-push` when it
runs) or reboot.

```sh
podman-compose up -d caddy    # starts net too
./iroh-cert.sh        # fails with "Caddy has no certificate" until Caddy has it: wait and run it again.
                      # "no container ... iroh-relay" is nothing the first time: it does not run yet
install -d -m 0755 ~/.config/systemd/user
install -m 0644 iroh-cert.service iroh-cert.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now iroh-cert.timer
podman-compose up -d caddy hf-relay iroh-relay    # add hf-push when push is enabled
```

`hf-relay` itself speaks `iroh-relay`'s protocol at `iroh.relay.<domain>`, only with the devices it knows,
so that what goes that way spends the same daily limit as the pipe. The `iroh-relay` container only tells
each device its public address (7842/udp). If it is down, fewer sends find a direct way. An update from a
version where `iroh-relay` carried sends needs the new `hf-relay` image and all of `Caddyfile`,
`iroh-relay.toml` and `hf-relay.toml` at once; the old `hf-relay.toml` does not start the new image.

To try a deployment first, set `HF_ACME_CA` to Let's Encrypt's staging CA (`env.example`). Both
names then get certificates that nothing trusts: check with `curl -k`; `smoke.sh` fails, since it
verifies them. For production, set `HF_ACME_CA` back to the URL in `env.example`,
run `podman-compose down && podman-compose up -d caddy`, wait for the certificates, run
`./iroh-cert.sh` and start the other services.

`iroh-cert.timer` runs the script daily and 2 minutes after boot, so renewed certificates reach
`iroh-relay` without hand work; RECOVERY.md and MIGRATION.md also run `iroh-cert.sh` after a
rebuild or a move.

Check:

```sh
podman-compose ps
podman ps
hf-cli relay check https://relay.<domain>            # from outside: what the relay offers
curl -si https://iroh.relay.<domain>/ping | head -1    # 200, from hf-relay
```

### Update

What was there must be easy to put back. First, `free -m` shows at least 256 MB spare; nobody has measured what
building `hf-relay` takes since it carries `iroh-relay`'s library, so build it on another machine if you can, and
bring it with `podman save` and `podman load`.

1. Keep what runs. As `homeflight`: `git rev-parse HEAD` (write it down) and
   `podman tag localhost/hf-relay:local localhost/hf-relay:before`. As root:
   `cp /etc/nftables.conf /root/nftables.before`.
2. Update the checkout. As `homeflight`, in `server/deploy`: `./preflight.sh`. Go on only if it says `ok`.
3. When `nftables.conf`, `journald.conf` or `host-setup.sh` changed, with a second SSH session open:

   ```sh
   sudo grep '^define' /etc/nftables.conf    # the values that run now: give host-setup.sh the same
   sudo systemd-run --on-active=10min --unit=nft-rescue \
       sh -c 'cp /root/nftables.before /etc/nftables.conf && systemctl restart nftables'
   sudo ADMIN_NETS="..." PROXY_IP=... GATEWAY_IP=... ./host-setup.sh
   # open a THIRD session; only if it works:
   sudo systemctl stop nft-rescue.timer
   ```

4. As `homeflight`: `podman-compose build hf-relay`, and only if it ends well `podman-compose down` and
   `podman-compose up -d caddy hf-relay iroh-relay hf-push`. After 30 seconds `podman ps` shows five
   containers up and `podman logs hf-relay` says `hf-relay listening`. If not, go back.
5. `smoke.sh` (step 7).

A restart loses the watches: each app posts its own again within 30 seconds of connecting. To go back, in this order: check out the commit written down;
`podman tag localhost/hf-relay:before localhost/hf-relay:local`, `podman-compose down` and the same `up -d`;
as root `cp /root/nftables.before /etc/nftables.conf && systemctl restart nftables`.

### pasta

Debian 13's `passt` (20250503) stalls transfers. When a client without TCP timestamps (Windows, by
default) loses one SYN-ACK, pasta takes its address for a very near one until pasta itself restarts:
it then offers the containers the client's whole window, drops what the host's socket cannot take and waits for them
to send it again, 0.2 s later, then 0.4, 0.8... up to minutes. passt fixed it in 5e7a154
(2026_12_04) and a similar fault in 0c57bbe (2026_12_23). `preflight.sh` refuses anything older than
20261223. Backports' 20260728 has both faults. Until the update, `podman-compose down` and `up -d` clear
the table, until the next lost SYN-ACK.

1. As root, on the machine. apt checks Debian's signature and the hash; unstable is
   read from a list of its own, so nothing else can come from it:

   ```sh
   install -d -m 0755 /root/passt/lists/partial && cd /root/passt
   apt-get download passt=0.0~git20250503.587980c-2+deb13u1      # the way back
   echo 'deb [arch=amd64 signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] https://deb.debian.org/debian sid main' > sid.list
   O="-o Dir::Etc::SourceList=$PWD/sid.list -o Dir::Etc::SourceParts=/dev/null -o Dir::State::Lists=$PWD/lists -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache="
   apt-get $O update && apt-get $O download passt=0.0~git20261223.4f22a85-1
   sha256sum -c <<'SUMS'
   dfbca023b20c84a3345e36bbbe182c18bf262583d31386fc7e3050a708850f0d  passt_0.0~git20250503.587980c-2+deb13u1_amd64.deb
   4d37e10e812aa0923d9fa1fc502cb931c8fa4f7541b6cb8e88578f7381e0afe1  passt_0.0~git20261223.4f22a85-1_amd64.deb
   SUMS
   ```

   Both lines must say `OK`. If unstable has moved on and the version is gone, take the same file from
   `snapshot.debian.org`: the hash above still decides.
2. `dpkg -V passt` prints nothing (nobody edited its AppArmor profile). Then
   `apt-get install -s ./passt_0.0~git20261223*.deb` must name `passt` alone (it needs only
   `libc6 >= 2.38`; Debian 13 has 2.41), and the same without `-s` installs it. This cuts nothing: the
   running pasta stays the old one.
3. As `homeflight`, in `server/deploy`: `./preflight.sh` says `ok`. Then the cut, for everybody:
   every connection and transfer under way is lost.

   ```sh
   time { podman-compose down && podman-compose up -d caddy hf-relay iroh-relay hf-push; }
   podman ps                                                     # five containers
   ```

4. As root, `for p in $(pgrep pasta); do readlink /proc/$p/exe; done` shows no `(deleted)` and
   `journalctl -k --since -5min | grep -i 'apparmor="DENIED".*pas'` prints nothing, `smoke.sh`
   passes (step 7) and a 20 MB send from a Windows PC ends in seconds.

The way back: as root, `apt-get install --allow-downgrades /root/passt/passt_0.0~git20250503*.deb`, then
step 3's `down` and `up -d` without `preflight.sh`, which refuses that version.

Security updates: nothing replaces this version by itself. `unattended-upgrades` follows Debian 13, whose
version number is lower even when it is fixed later, so passt's fixes come by hand: once a month, and when
[passt's security tracker page](https://security-tracker.debian.org/tracker/source-package/passt) names a new
fault, repeat these steps with the new version and its hash. Once `trixie-backports` has 20261223 or
later, install that one with `apt-get install -t trixie-backports passt`.

## 7. `smoke.sh`

From a machine outside the server's network, with `curl`, `openssl` and `hf-cli` in `PATH`:

```sh
./smoke.sh https://relay.<domain>
```

It prints one line per check and exits non-zero on the first failure: `GET /v1/capabilities` is
200 and decodes, the mailbox is off, `GET /v1/mailbox/x` is 404, TLS 1.2 is refused and TLS 1.3
accepted, `GET /` is 404, port 8080 is closed, the iroh relay answers on its origin, and port 80
answers only `/.well-known/acme-challenge/` (404 with no active challenge) and redirects the rest
to each HTTPS origin. With `--resolve`, the same names reach a different address (MIGRATION.md):

```sh
./smoke.sh https://relay.<domain> --resolve relay.<domain>:443:<address>
```

## 8. QoS

Measure the real upload speed of the line. The relay gets half of it, in bytes per second:

```sh
# <upload_mbit> is the measured upload in Mbit/s; half of it in bytes/s:
echo $(( <upload_mbit> * 62500 ))
```

For 100 Mbit/s that is `100 * 62500 = 6250000`. Set your value in `.env` as `HF_PIPE_BYTES_PER_SECOND`, and set the
router's QoS so the relay uses at most half the upload. Then `podman-compose up -d`.

Check:

```sh
grep HF_PIPE_BYTES_PER_SECOND .env
```

## 9. Under attack

Close the ports of step 2 in the provider's firewall or in the router. The apps treat the relay as offline and the sends
wait on the devices until the ports are open again.

Check: from outside, `nc -zvw5 relay.<domain> 443` times out; new sends stay on the devices.

## What this machine knows


| Data | Where | How long |
|---|---|---|
| IP of each connection | RAM of the relay, of `iroh-relay` and of Caddy | **In clear while the connection lasts**; for limits, only a keyed hash of it, whose key changes every day: about 1 h (rates), 24 h (quota and charged chunks) or as long as a `watch` (7 days at most). No log holds it (next rows) |
| Registered mailboxes: id, public key and time of the last connection | RAM of the relay | **30 days after the last connection** (`mailbox_ttl_secs`), not only while connected; less if the relay restarts or its table is full |
| Presence and hashes of the registered send tokens | RAM of the relay | While connected |
| Value derived from the send token of each send through the pipe (relationship pseudonym) | RAM of the relay | As long as the send lasts |
| `watch`: watched mailbox, hash of its send token, keyed hash of the watcher's IP and, next to them, its sealed wake identity | RAM of the relay | 7 days at most; lost on restart |
| Wake tokens | On the sender (its own, only in a `watch`); `hf-push` opens them for each notification and does not store them | 24 h; own ones, 7 days at most |
| A hash of the push token (and of the relationship), with the times of its latest pushes, for the limits per hour | RAM of `hf-push` | 1 h after the latest push, and up to a minute more; each time goes when it stops counting, and all is lost on restart |
| Pairs of iroh nodes (who connects to whom) and their IPs | RAM of the relay | While the connection lasts. **The ids are stable, and the live connection ties them to the mailbox** |
| Node ids of the connected devices, each with its mailbox | RAM of the relay | While connected and 10 minutes after |
| Quota counters and `(transfer_id, chunk)` already counted | RAM of the relay, per mailbox and IP | 1 day (counters); 24 h (counted chunks) |
| Server logs | The journal of the machine | 7 days, 200 MB at most (`journald.conf`). `hf-relay`: two byte counts an hour. Caddy: the time and the status of each request that ends in 5xx, and nothing of the request (`logs-test.sh` runs the pinned version and looks). `hf-push`: an outcome and the provider's status. `iroh-relay`: warnings without addresses or node ids (by reading its 1.7.0 source, not by running it) |
| Server mailbox (if enabled) | Server disk, encrypted | Until acknowledgement; 24 h at most (configurable) |

The server mailbox is disabled (`enabled = false` in `hf-relay.toml`), and `hf-relay` does not start in
production with it on. Everything that says
"relay RAM" assumes an honest operator: a dishonest operator or whoever compromises the server
can store it (threat model).
