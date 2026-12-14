<p align="center"><img src="assets/icon-1024.png" width="128" alt="LanView icon"></p>

<h1 align="center">LanView</h1>
<p align="center">View and control a Mac from any browser on your local network.<br>
Hardware-accelerated H.264, encrypted, paired with a one-time PIN.</p>

---

LanView runs on the Mac you want to reach (the **host**) as a small menu-bar app. On any other
device on the same LAN (a Mac, PC, phone or tablet) you open a web page, enter a PIN, and see
and control the host's screen. There is nothing to install on the viewer.

> **Status: early.** The secure connection, PIN pairing, video, audio and mouse/keyboard control
> are tested. Clipboard and touch input are implemented but not yet verified on real devices.
> See [Status](#status).

## Features

- **Native sharp video**: ScreenCaptureKit capture, VideoToolbox H.264 hardware encoding, WebCodecs decoding in the browser. Retina resolution by default.
- **Any modern browser**: Safari, Firefox and Chromium-based browsers (Chrome, Edge, Vivaldi …), desktop or mobile.
- **Mouse and keyboard**, plus **text clipboard sync** and **audio** (AAC). Host to viewer clipboard is automatic; viewer to host uses a "Paste to host" button, so the browser never prompts on every click.
- **Touch friendly**: tap, long-press for right-click, drag, two-finger scroll, pinch zoom, on-screen keyboard.
- **Encrypted**: HTTPS and secure WebSocket only. LanView creates its own local certificate authority, or you can bring your own certificate.
- **Safe pairing**: a one-time 6-digit PIN shown in the menu bar. It expires, is locked after 5 wrong tries, and one viewer controls the Mac at a time.
- **Menu-bar app** with permission checks, plus a `--headless` mode for the terminal.
- **Few dependencies**, locked, and checked with `cargo deny` and `cargo audit`.

## Quick start

1. Build and open the app (see [Build](#build)), then grant **Screen Recording** and **Accessibility** when macOS asks. The menu shows ✓ or ✗ for each, and clicking an entry opens the right System Settings pane.
2. On the viewer, open `https://<host-name>.local:8443/` or the host's IP address.
3. The first time, install and trust the certificate authority from `/ca.pem` on that page, otherwise the browser warns about the certificate.
4. Enter the **Pairing PIN** from the LanView menu. After pairing, the viewer reconnects by itself for 30 minutes.

The menu's **Help** item opens a longer guide.

## Languages

The viewer and the Help page follow the browser language; the menu bar follows the macOS language (override with `LANVIEW_LANG=de`, or `?lang=de` in the viewer URL). Supported: English, 简体中文, हिन्दी, Español, Français, العربية (right-to-left), Português, Українська, 日本語, Deutsch, Čeština. Translations were machine-written and need native review; corrections are welcome.

## Build

Requirements: macOS 13 or newer, a current stable [Rust](https://rustup.rs) toolchain, Xcode command-line tools.

```sh
cargo build --release --locked      # binary at target/release/lanview
tools/make_app.sh                   # dist/LanView.app, ad-hoc signed for local use
```

Run the binary directly for a terminal session:

```sh
target/release/lanview --headless --port 8443
```

### Options

| Option | Meaning |
| --- | --- |
| `--bind <ADDR>` / `-p, --port <PORT>` | Listen address and port (default `0.0.0.0:8443`) |
| `--headless` | No menu-bar UI; log to the terminal, stop with Ctrl-C |
| `--cert <PEM>` `--key <PEM>` | Use your own certificate instead of the local CA |
| `--san <NAME>` | Extra DNS names or IPs for the local-CA server certificate |
| `--pin-ttl <SECS>` | How long a PIN stays valid (default 300) |
| `--token-ttl <SECS>` | Reconnect window after the viewer leaves (default 1800) |
| `--data-dir <DIR>` | Where the CA and config live (default `~/Library/Application Support/lanview`) |

The same port and lifetimes can be set in `config.json` in the data folder; command-line options win. In the menu-bar app, **Pause sharing** closes the listening port (and ends any session) until resumed, and **Change port…** rebinds to a new port and saves it to `config.json`.

### Signing and notarizing a release

```sh
SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" \
NOTARY_PROFILE=your-notarytool-profile \
BUNDLE_ID=de.osnadigit.lanview \
tools/make_app.sh
```

This signs with the hardened runtime, submits to Apple's notary service, staples the ticket and
writes `dist/LanView-<version>.zip`.

## Security notes

- Everything travels over TLS. Use LanView only on networks you trust; the host is exposed on the chosen port while the app runs.
- The local CA's private key stays in the data folder and is limited by X.509 name constraints to your host names. Keep that folder private.
- Session tokens live in memory only. Quitting LanView ends all sessions.
- Report security problems to the author privately rather than in a public issue.

## Trusted certificate with Let's Encrypt (experimental)

Instead of trusting the local CA on every viewer, LanView can obtain a publicly trusted certificate through ACME with the DNS-01 challenge. This is **experimental** and talks to the real Let's Encrypt production service, which rate-limits failed validations, so LanView backs off between retries.

1. Put your domain on [deSEC](https://desec.io) and add an `A` record, for example `mac.example.org`, pointing to this Mac's LAN IP (done once).
2. Store a deSEC API token in the macOS Keychain: `echo "$TOKEN" | lanview --desec-save-token`. The token is never written to `config.json` or the command line. You can also set `LANVIEW_DESEC_TOKEN`.
3. Start with `lanview --acme-domain mac.example.org --acme-email you@example.org`. Using ACME means you accept the CA's terms of service.

LanView starts at once with the local-CA certificate and swaps in the ACME certificate when it is issued. It then renews about 30 days before expiry. Before asking the CA to validate, it waits for the TXT record to appear on deSEC's name servers, for at most `--acme-propagation-wait` seconds (default 600). `--acme-directory` selects another ACME server (for example Let's Encrypt staging). The same settings are available in `config.json` as `acme_domain`, `acme_email`, `acme_dns`, `acme_propagation_wait` and `acme_directory`.

## Status

| Area | State |
| --- | --- |
| TLS, viewer page, PIN pairing | Working, verified |
| Video capture, encode and decode | Working, verified |
| Mouse and keyboard input, audio | Working, verified |
| Clipboard | Implemented, awaiting device testing |
| Menu-bar UI, permissions, config, touch input | Implemented, partly verified |
| Let's Encrypt (ACME, DNS-01 with deSEC) | Experimental, untested against the live service |
| mDNS, adaptive quality | Planned |
| Other DNS providers (Cloudflare, Google, AWS, Azure) | Planned |

The design and wire protocol are described in [SPEC.md](SPEC.md).

## License

LanView is source-available under the [PolyForm Noncommercial License 1.0.0](LICENSE). You may
read, build, use and modify it for **non-commercial** purposes, including personal use, hobby
projects, study, and use by charities, schools and public institutions. Commercial use needs a
separate license from the author. This is not an OSI "open source" license.

Third-party components keep their own licenses, listed in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) and bundled with the app. Regenerate the list
with `python3 -I tools/gen_notices.py`.

"Mac" and "macOS" are trademarks of Apple Inc. LanView is not affiliated with or endorsed by Apple.
