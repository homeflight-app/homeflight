# The machine was compromised or stolen

The machine holds service secrets only: the APNs and FCM keys, the `hf-push` box key, `push_secret`
and the TLS keys. It holds no user files and no user keys, and the server mailbox is off
(`enabled = false` in `hf-relay.toml`), so nothing on its disk opens a send or reads a file.

Do the steps in this order: until a step is done, whoever has the machine can still use what was
copied from it. Replace `<domain>`, `<old public hex>` and `<new public hex>`.

## 1. Close the ports

Close the ports of README step 2 in the provider's firewall or in the router.
The apps treat the relay as offline and new sends wait on the devices.

Check, from outside the server's network (each must time out):

```sh
nc -zvw5 relay.<domain> 443
nc -zuvw5 relay.<domain> 7842
```

## 2. Revoke the APNs key and the FCM service account

- **Apple Developer** → Certificates, Identifiers & Profiles → Keys → the APNs key → Revoke. Then
  create a new key (`.p8`), note its key id and the team id, and keep both off the machine.
- **Google Cloud** → IAM & Admin → Service Accounts → the `hf-push` service account → delete its
  key and then the account. Then create a new service account, download its JSON and note its
  project id; keep both off the machine.

## 3. New box key and a signed list with both keys

On your own computer, where `push_signer.key` and the old box key live (KEYS.md), make the new box
key and sign a list with the old one first and the new one second:

```sh
hf-push keys new-box --out push_key_2
# Prints the new box key's public half (64 hex).
hf-push keys sign --signer push_signer.key --key <old public hex> --key <new public hex> --valid-days 365
# Prints the signed key list as hex.
```

The signer file never goes to the server: the new list is accepted because it is signed with the
same signer key, which the machine never held. Keep `push_key_2` and the hex off the machine until
step 6. Devices seal to the new key (id 2) as soon as they see the list.

After 14 days, drop the old key with steps 4 and 5 of "Rotation" in KEYS.md: the `id = 2` entry stays 14 days more, or
the phones cannot be woken for up to a day.

## 4. New `push_secret`

On your own computer (not on the compromised machine):

```sh
openssl rand -hex 32 > push_secret
```

Copy it to `secrets/push_secret` of the rebuilt machine in step 6.

## 5. Delete Caddy's certificate volume

The TLS keys of `relay.<domain>` and `iroh.relay.<domain>` are in Caddy's `caddy_data` volume; removing it
makes Caddy generate new keys and ask ACME for new certificates on the next start. If the machine is
still at hand:

```sh
podman-compose down
podman volume ls
podman volume rm deploy_caddy_data
```

The volume list shows the exact name if the project was started with another name (it is
`<project>_caddy_data`). A rebuilt machine starts with no volumes anyway.

## 6. Rebuild the machine from zero

Trust nothing on the old disk: install Debian 13 minimal again (README step 1) or use a new
machine, copy a fresh checkout of this repository and run `host-setup.sh` as root in
`server/deploy` (README step 4):

```sh
sudo ADMIN_NETS="192.0.2.10 198.51.100.0/24" \
    PROXY_IP=0.0.0.0/0 GATEWAY_IP=192.0.2.1 ./host-setup.sh
```

Then open the ports again (README step 2), and do README steps 5 to 7 with
only new material: the signer file stays on your computer; place `push_key_1` (the old box key, id
1) and `push_key_2` (the new one, id 2) in `secrets/`, with `push_key_2` added to `compose.yaml`
and `[[keys]] id = 2 file = "/run/secrets/push_key_2"` in `local/hf-push.toml`; put the new
`push_secret` in `secrets/`; close them (README step 5, `podman unshare`); keep `HF_ACME_CA` in `.env` as in `env.example` (it must be set); fill `[apns]` and `[fcm]` in `local/hf-push.toml` with the new key id, team
id, project and service account JSON; put the new list hex in `HF_PUSH_KEYS_HEX` in `.env`.
Caddy obtains a new certificate for `iroh.relay.<domain>` there; start Caddy first and run
`./iroh-cert.sh` (README step 6), never putting an old `tls/iroh.crt` and `tls/iroh.key` pair
there. Never copy `.env`, `secrets/` or `tls/` from the old machine.

As `homeflight`, in `server/deploy` (README step 6: Caddy first, then the script, then the rest;
starting Caddy also starts `net`, the container that holds the network of all of them):

```sh
podman-compose up -d caddy
./iroh-cert.sh
podman-compose up -d
podman-compose ps
```

Check from outside the server's network:

```sh
./smoke.sh https://relay.<domain>
```

After the 14 days, finish the rotation of step 3 so the old box key is no longer in the list or on
the machine.

## 7. What users must do

Nothing. There was no user key on the machine: every device keeps its keys, its list and its
destinations, and nobody pairs or installs again. The new push key list is signed with the signer
key that stayed outside the server, so devices accept it when they next read
`/v1/capabilities`. Wake tokens already sent with the old key expire within 24 h.

## 8. What an attacker could do meanwhile

From the "Whoever compromises the relay's machine" row of the threat model, until each step above is
done the attacker had what the machine held:

- Everything the relay sees from the moment of compromise, and can store it from then on: IPs of
  the connections, connected mailboxes and presence, send tokens (one per relationship) with
  padded sizes and times, iroh node ids and which connect to each other.
- With the APNs and FCM keys, send notifications to devices whose push token it knows. Notifications
  show a fixed app string, never server text: the NSE and the FCM receiver only show what decrypts
  with a key from a known device.
- With the box key, open the wake tokens that reach it from then on. Once the list carries the new
  box key, wake tokens sealed to the new key cannot be opened with the old one.
- With the TLS key, impersonate the relay (presence and tokens; the content remains protected by
  the envelope).

It could not get files (the mailbox is off, so no envelope is stored on the machine either) or
user keys.
