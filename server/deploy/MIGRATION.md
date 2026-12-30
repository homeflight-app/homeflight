# Moving the relay to another machine

A rented server (VPS) with Debian 13 takes over from the first machine. Target: under one hour once the VPS
exists. The relay keeps no data with the mailbox off, so nothing is copied: the same `compose.yaml`,
`.env` and secrets run there, with the same origins. The relay's origin is signed in handshakes and kept on every
device, so the VPS keeps the same one, with its port if it has one; changing it means setting the relay again on each
device. Commands run on the first machine in the repository's `server/deploy` unless a step says otherwise; replace
`<domain>`, `<vps IPv4>`, `<vps gateway IPv4>`, `<user>` and `<management computer IPv4>`.

## The origin

With the same origins no device notices the move. Another origin (another name, or a port that goes or comes) is
another relay for the devices: the new one refuses those that still have the old one, until the user sets the relay
again on each, in Settings, Advanced, Relay.

No device is paired again. Each sends its new card, which names its relay, to its paired devices, and goes on
until they have it. Until then they look for it at the old address: step 6 keeps an old `:8443` open for a while. An
invitation made before the change is no longer good: make another.

## 1. The VPS

Rent a VPS with Debian 13 minimal (disk encryption if the provider offers it), with a public
IPv4 address, and log in as a sudo user. Note its default gateway:

```sh
cat /etc/debian_version     # 13.x
ip route show default        # the gateway IPv4, for GATEWAY_IP below
```

Install your management computer's SSH public key for `<user>` before going on:
`host-setup.sh` sets `PasswordAuthentication no` and `PermitRootLogin no`.

```sh
ssh-copy-id <user>@<vps IPv4>
```

## 2. Copy the checkout and set up the machine

From the repository's root on the first machine (not `server/deploy`), copy it without `.env`, `secrets/` and `tls/` (step 3), then
install the machine's packages, firewall, user and updates (README step 4, `host-setup.sh`):

```sh
rsync -a --exclude target/ --exclude server/deploy/.env --exclude server/deploy/secrets \
    --exclude server/deploy/tls ./ <user>@<vps IPv4>:~/homeflight/
ssh -t <user>@<vps IPv4> 'cd ~/homeflight/server/deploy && sudo ADMIN_NETS="<management computer IPv4>" PROXY_IP=0.0.0.0/0 GATEWAY_IP=<vps gateway IPv4> ./host-setup.sh'
ssh -t <user>@<vps IPv4> 'sudo mv ~/homeflight /home/homeflight/homeflight && sudo chown -R homeflight:homeflight /home/homeflight/homeflight'
```

The first machine's own values (`local/`: the FCM project and the APNs fields) travel
with the checkout. `PROXY_IP=0.0.0.0/0` lets the VPS accept ACME HTTP-01 on
port 80 from anywhere; the VPS firewall still restricts SSH to
`ADMIN_NETS`. If the VPS has its own management address, use it there.

## 3. Copy `env` and the secrets over SSH

From the first machine's `server/deploy`, copy `.env` and `secrets/` to the same place on
the VPS and give them to `homeflight`. Keep the origins as they are in `.env` ("The origin", above): if they carry a port, the VPS must
serve that public port to Caddy's 443/tcp. Its Caddy obtains its own certificates for both names by HTTP-01 on port 80:

```sh
ssh <user>@<vps IPv4> 'install -d -m 0700 ~/hf-values'
podman unshare tar -c .env secrets | ssh <user>@<vps IPv4> 'tar -xp -C ~/hf-values'    # as homeflight
ssh -t <user>@<vps IPv4> 'sudo cp -a ~/hf-values/. /home/homeflight/homeflight/server/deploy/ &&
    sudo chown -R homeflight:homeflight /home/homeflight/homeflight/server/deploy && rm -rf ~/hf-values'
```

Then, as `homeflight` on the VPS, in `server/deploy`, close the secrets again (README step 5), since they now belong to
`homeflight`:

```sh
podman unshare sh -c 'chown 65532:65532 secrets/* && chmod 0600 secrets/*'
```

## 4. Start the containers on the VPS

As `homeflight` on the VPS, in `server/deploy`. Start Caddy (which also starts `net`, the
container that holds the network of all the services), run `iroh-cert.sh` once Caddy has
the certificate for `iroh.relay.<domain>` (README step 6), then start the rest:

```sh
podman-compose up -d caddy
./iroh-cert.sh
podman-compose up -d
```

Check:

```sh
podman-compose ps
```

## 5. `smoke.sh` against the VPS address

Before DNS moves, run the smoke test from the first machine with `--resolve` so it reaches the VPS
at the relay name while keeping the same origin (with its port, if it has one):

```sh
./smoke.sh https://relay.<domain> --resolve relay.<domain>:443:<vps IPv4>
```

It prints one line per check and must exit 0.

## 6. Keep the old port open for a while

Only when the origins had `:8443` before and now have no port. The origin is `https://relay.<domain>`; what comes to public
8443/tcp just goes to 443/tcp too, so that a device that changed is found by those that only know its old address.
It does not let in a device that still has the old origin. As root on the VPS, in `server/deploy`:

```sh
install -m 0644 port-8443.nft /etc/nftables-8443.nft
install -D -m 0644 port-8443.conf /etc/systemd/system/nftables.service.d/port-8443.conf
systemctl daemon-reload && systemctl restart nftables
```

Open 8443/tcp in the provider's firewall too, if it has one. `compose.yaml` and `.env` do not change. Check, from
the first machine; both print 200:

```sh
curl -so /dev/null -w '%{http_code}\n' --resolve relay.<domain>:8443:<vps IPv4> https://relay.<domain>:8443/v1/capabilities
curl -so /dev/null -w '%{http_code}\n' --resolve relay.<domain>:443:<vps IPv4> https://relay.<domain>/v1/capabilities
```

Remove it once every device has the new origin and has been connected at the same time as each of its paired devices.
A device that changed later, or was off, still finds the others on the same network or through
`iroh.relay.<domain>`. As root on the VPS:

```sh
rm /etc/systemd/system/nftables.service.d/port-8443.conf /etc/nftables-8443.nft
systemctl daemon-reload && systemctl restart nftables
nft list tables        # no homeflight_8443
```

Close 8443/tcp in the provider's firewall. From outside, `nc -zvw5 relay.<domain> 8443` must time out.

## 7. Change the DNS records

If the first machine runs the dynamic DNS timer, stop it so that it does not put the records back.
As `homeflight` on the first machine:

```sh
systemctl --user disable --now ddns.timer
```

At the DNS provider, point both `relay.<domain>` and `iroh.relay.<domain>` to `<vps IPv4>`, with
TTL 300 as in README step 3. Check:

```sh
dig +short relay.<domain>
dig +short iroh.relay.<domain>
```

## 8. Wait 10 minutes

TTL is 300 s, so wait two TTLs before the first machine is turned off:

```sh
sleep 600
```

## 9. Stop its containers

As `homeflight` on the first machine, in `server/deploy`:

```sh
podman-compose down
```

## 10. Close its ports

Close the ports of README step 2 on the first machine's side. Check from outside against the old address (each must
time out):

```sh
nc -zvw5 <old public IPv4> 443
nc -zuvw5 <old public IPv4> 7842
```

## Nothing is copied

With the mailbox off (`enabled = false` in `hf-relay.toml`) the relay keeps no data on disk: all of
it is RAM and disappears with the containers, so there is no state to move.

## Rollback

Point both DNS records back to the old address; if the containers or the ports there were
already stopped or closed, start and open them first, and the dynamic DNS timer if it had one. Caches expire in one TTL (300 s). The VPS can then be destroyed.
