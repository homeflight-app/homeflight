# Changes

## 0.1.2

- What you send starts sooner when the two devices cannot connect directly: it usually no longer waits up to ten
  seconds first.
- With nothing paired yet, the app opens on its usual Home and says how to add the first device.
- Removing a person cancels what was waiting for them, also on the computer that held it for later.
- Pairing again with a person takes effect at once on both sides.

## 0.1.1

- A person you are paired with cannot change the name you see them under.
- The names of received files keep no hidden characters, runs of spaces or endings that Windows takes for its own objects.
- Received files are marked as coming from outside before they have their name, on Windows and macOS.
- Linux: the Nautilus menu sends the right file when a folder's name has a line break.
- `hf-cli send` says when the relay's limit for today is spent.

## 0.1.0

The first version.

- Files, photos, links and short texts between paired devices, encrypted from end to end; directly, through a relay, or
  held on a computer that is on until the other device wakes up.
- Pairing by QR code, link or a code of nine digits.
- Desktop app for Linux, Windows and macOS in seven languages, `hf-cli`, and the relay with its deployment guide.
- Version 1 of the protocol, with its test vectors.
