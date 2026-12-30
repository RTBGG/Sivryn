# Sivryn

**Self-hosted voice, video and screen sharing for your friends, without compromising on quality.**

Sivryn is an open-source, Discord-style chat platform written in Rust. You run it on your own
server under your own domain with a single `docker compose up`.

> **Status: early development.** The server, the protocol and the media engine compile, and
> the core paths have tests. Nothing has been battle-tested yet. See the [roadmap](#roadmap).

## Features

- **Voice and video** over a LiveKit SFU. Sivryn's own audio engine brings AI noise
  suppression (DeepFilterNet3 or RNNoise), echo cancellation, voice activity or push-to-talk
  with global hotkeys, per-user volume and screen share audio that never echoes your friends'
  voices back. Cameras are published with simulcast.
- **Microphone test.** Check input and filtered levels, watch voice activation and compare
  a five-second local sample with RNNoise and DeepFilterNet outside calls. Pause briefly
  before speaking to get a suggested manual threshold. Leaving the page clears the sample.
- **Screen sharing.** Choose a preset or adjust resolution, frame rate, motion or detail,
  bitrate and preferred codec. Use the gear during sharing to apply a new quality level.
  Windows probes NVENC and experimental AMD AMF for AV1 and H.264. WebRTC remains
  available if direct hardware encoding fails. Enable the stream overlay and adjust
  windowed sharpening under Settings → Video. Open connection statistics in a call to
  inspect real rates or save a local JSON diagnostic report. About also offers the export.
  The sharing gear lets you pause, switch source or toggle stream sound. Resume explicitly
  after a reconnect. The gear on another person's stream controls your own reception.
  Single-layer 720p/1080p limits reduce display resolution locally. Audio only stops video
  and Pause also stops stream sound. Both leave call audio available.
- **Picture-in-picture.** Pop out a stream on Windows and drag it to another display.
  Double-click or press F11 for fullscreen, Esc to leave fullscreen, T to pin or unpin,
  M to mute, and the wheel or +/- for volume. Settings → Video can open the player
  automatically when you leave the call channel while staying connected.
- **End-to-end encryption.** Text channels use MLS (RFC 9420). Voice, camera, screen
  video and shared audio require an MLS media key. Keys change with the channel's
  MLS epoch. Signaling and participant metadata are visible to the service.
  Upgrade server and clients to Alpha 28 together and rejoin existing calls.
  Encrypted AV1 requires Alpha 28 or later on all endpoints.
  Servers can let new members read earlier messages through history keys that only travel
  inside MLS.
- **Chat history.** Search locally decrypted messages and file names from one or
  all chats. Combine filters, e.g. `von:alex in:chat hat:bild nach:2026-01-01`.
  `hat:` accepts `bild`, `video`, `datei` and `link`. English equivalents are
  `from:`, `has:image`, `has:video`, `has:file`, `has:link`, `before:` and `after:`.
  Dates exclude the specified day in local time. Open the media drawer in the chat
  header for media, files, links and pins. Left and right arrow keys browse pictures.
  Privacy settings include cache usage, clearing and optional JPEG/PNG EXIF removal.
  The encrypted account store keeps text drafts, mentions and replies
  per channel. Paste a screenshot with Ctrl+V or use Paste in the message
  box. On Windows, copied image files also work. Review attachments in the
  draft and crop still images before sending. Draft attachments are session-only. Markdown supports inline code,
  fenced code blocks with a copy button, emphasis, lists, quotes and headings.
  Right-click a message to pin it. Shared pins require server 0.1.0-alpha.27
  or later and Manage Messages in guild channels. The server stores pin metadata
  and the original encrypted messages. A pin grants no additional decryption keys.
- **Chat tools.** Ctrl+K searches channels and DMs. Save messages or mark them
  unread on this device, view reply threads, create polls and see who is typing.
  Server administrators can add custom emoji images, visible to guild members.
  Typing events carry a user, channel and active flag. Server emojis and typing
  require server Alpha 28 or later. The [KLIPY picker](#klipy-gif-search) supports
  trending GIFs, categories, animated previews, favorites and recent shares.
  Selected GIF links are end-to-end encrypted in chat. Visible GIFs load
  automatically by default, revealing your IP and the requested GIF to KLIPY.
  You can switch to click-to-load in Settings → Privacy.
- **At home on Windows.** Notification area icon with status and speaking indicator, call
  buttons in the taskbar preview, starting with Windows and closing to the notification area.
- **Familiar model:** servers (guilds) with categories, text and voice channels (voice channels
  have their own chat), roles with colors and a hierarchy, permissions per server and per
  channel or category (private channels), invites, bans, an AFK channel and a server-wide audio
  bitrate (64 to 320 kbit/s). Channels, categories and people in voice can be rearranged by drag
  and drop. Profiles with picture, banner, description, status (online, away,
  busy, invisible) and a name per server. Unread counts, muting channels and Windows
  notifications (all messages or only mentions, per server). Friends, direct messages and group chats with voice, video and screen
  sharing. Replies, edits, reactions, emoji, @mentions of people and #channels, link previews and files (images, GIFs, videos with
  an inline player), all end-to-end encrypted.
- **Sending and reconnecting.** Messages appear immediately and link previews load in
  the background. Retry or discard failed sends and edits before signing out or
  quitting. Sivryn catches up on missed messages and can rejoin interrupted calls
  with your mute and deafen settings intact.
- **Emoji shortcuts.** Type `:smile:` for 😄 or start with `:sm` to see suggestions. Use
  the arrow keys and Tab or Enter to pick one, or click it. Escape dismisses the list.
  Hover over an emoji to see its shortcut. Reactions also show who reacted.
- **Easy to self-host:** Docker Compose with automatic HTTPS via Caddy, PostgreSQL and LiveKit.
  Media runs on two ports.
- **Native desktop client** built with Dioxus Native: a GPU-rendered UI with no webview,
  where video frames go straight into GPU textures. Dark and light themes, German and English.
  Logins, keys and message history are kept encrypted on the device.

## Self-hosting

Requirements: a Linux server with Docker, a domain pointing to it, and ports
`80/tcp`, `443/tcp+udp`, `7881/tcp` and `7882/udp` open.

```sh
git clone https://github.com/RTBGG/Sivryn.git
cd Sivryn/deploy
./setup.sh            # asks for your domain, generates .env with random secrets
docker compose up -d
```

Open the desktop app, enter `https://your.domain` and register. The first account becomes the
instance admin. Registration defaults to invite-only: new people register with a server invite
(from "Invite friends", they join that server right away) or an instance invite. Change
`SIVRYN_REGISTRATION` in `deploy/.env` to `open` or `closed` as you like.

New installations using `setup.sh` start with PostgreSQL 19. Both Compose files fall back
to 18 when `SIVRYN_POSTGRES_VERSION` is unset, so existing volumes keep their database
version. Back up and migrate the database before changing the major version.

Update the server to Alpha 25 or later for duplicate protection on message retries
and silent automatic rejoins in direct and group calls. The server applies the
schema migration on startup. You can keep your existing PostgreSQL major version.

The domain itself shows a small page with a download of the newest desktop client (looked up
on GitHub; `SIVRYN_DOWNLOAD_REPO` names another repository, empty hides the button). Invites
are shared as links, `https://your.domain/CODE`: the page opens the installed app at the invite
(`sivryn://`) and offers the download to everyone else.

Files sent in chats are stored encrypted on the `files` volume (only ciphertext; the keys
travel inside the encrypted messages). `SIVRYN_MAX_UPLOAD_MB` limits the size per file
(default 100).

If you already run a reverse proxy, remove `caddy` from `COMPOSE_PROFILES` and proxy
`/rtc*` and `/twirp*` to `127.0.0.1:7880` (LiveKit) and everything else to
`127.0.0.1:8080` (Sivryn).

### Screen sharing presets

| Preset | Resolution | FPS | Video ceiling | Priority |
| --- | --- | --- | --- | --- |
| Data saver | 720p | 30 | 3 Mbit/s | Motion |
| Balanced | 1080p | 30 | 6 Mbit/s | Motion |
| Gaming | 1080p | 60 | 10 Mbit/s | Motion |
| High quality | 1440p | 60 | 12 Mbit/s | Motion |
| Desktop & text | 1440p | 30 | 8 Mbit/s | Detail |

The instance limits always apply. Static content and constrained networks can use far less
bandwidth. Auto prefers compatible hardware. An explicit AV1 or H.264 preference requires
support from all viewers. Changing the video track may briefly interrupt the picture.
Diagnostic exports include GPU models and driver versions when available, codec capabilities
and current call measurements. The client never uploads these reports automatically.

### KLIPY GIF search

Without an app key, the GIF button opens a search dialog with a browser option.
Copy a `https://klipy.com/gifs/…` page link into chat to share it. Recipients
can open the link in a browser. Local GIF files still use encrypted attachments.

To enable in-app search and playback, obtain a **client app key** in the
[KLIPY Partner Panel](https://partner.klipy.com/) and follow the
[KLIPY integration requirements](https://docs.klipy.com/integration-requirements).
Use an approved production key for a live deployment. Configure one of these
locations, listed in priority order.

1. Set `SIVRYN_KLIPY_APP_KEY` in the desktop process environment.
2. On Windows, place just the key in `%LOCALAPPDATA%\Sivryn\klipy.key` on
   the device, outside the project. Reopen the GIF picker after changing it.
3. For an instance-wide default, set `SIVRYN_KLIPY_APP_KEY` in `deploy/.env`
   or the Sivryn service environment in Coolify and recreate the Alpha 29 server.
   **All signed-in users can read this key.** Never use a private credential.
   No database migration or LiveKit setting is required for this feature.

The client requests trends on opening the configured picker. Searches send
the submitted term and UI locale directly to KLIPY. Favorites and the 48 most
recently shared GIF IDs are stored locally in the encrypted account store.
Opening a list resolves those IDs with KLIPY. KLIPY media is fetched again when returning
to a chat. Ordinary image attachments and direct image previews use a separate in-memory
cache of up to 128 decoded images or 128 MiB per session.
The selected link goes into your draft. With a configured app key, visible
GIFs load directly from KLIPY by default. To require a click, turn off
**Load KLIPY GIFs automatically** in **Settings → Privacy**. This option is
independent of outgoing link previews. A deleted GIF may become unavailable. See the [network allowlist](https://docs.klipy.com/network-requirements).

### Coolify

Use [`deploy/docker-compose.coolify.yml`](deploy/docker-compose.coolify.yml). It leaves HTTPS
to Coolify's proxy, lets Coolify generate all secrets and needs no repository files at runtime.

1. **New Resource → Public Repository** with `https://github.com/RTBGG/Sivryn`, build pack
   **Docker Compose**, compose file `/deploy/docker-compose.coolify.yml`.
2. Assign two domains: `sivryn` → `https://chat.example.com` (port 8080) and
   `livekit` → `https://livekit.example.com` (port 7880). LiveKit needs its own subdomain.
3. Open `7881/tcp` and `7882/udp` in your firewall. WebRTC media goes directly to LiveKit,
   not through the proxy.
4. Deploy, then register in the desktop app with `https://chat.example.com`.

Registration mode and screen share limits are listed under the resource's environment variables.
For a fresh database, set `SIVRYN_POSTGRES_VERSION=19` before the first deployment.

### Screen share quality

Every limit is configurable per instance in `deploy/.env`:

| Variable | Default | Meaning |
|---|---|---|
| `SIVRYN_SCREENSHARE_MAX_WIDTH` / `_HEIGHT` | `2560` / `1440` | Larger captures are downscaled |
| `SIVRYN_SCREENSHARE_MAX_FPS` | `60` | |
| `SIVRYN_SCREENSHARE_MAX_BITRATE` | `12000000` | bits per second |
| `SIVRYN_SCREENSHARE_CODECS` | `av1,h264` | Preference order among compatible codecs. The sender prefers hardware encoding and uses H.264 or VP8 for legacy viewers |

The bitrate is an upper limit for the main video layer. WebRTC adapts to
scene complexity and available bandwidth. In the sender's connection
statistics, compare the server limit and encoder target with the actual
outgoing bitrate (all screen layers combined). The estimated upload covers
the whole call. A viewer can receive a different layer from the SFU.

## Windows startup diagnostics

Open `%LOCALAPPDATA%\Sivryn` for `sivryn.log` (current launch), `sivryn.old.log`
(previous launch) and `crash.log` (Rust panics and native exceptions). If the directory
is unavailable, check `%TEMP%\Sivryn`. The startup log identifies the Windows display
outputs, graphics adapters, drivers, selected backend, renderer setup time and the first
frame presented. By default the desktop client tries Vulkan first and only loads
DirectX 12 if Vulkan cannot set up the window. An explicit `WGPU_BACKEND` limits the
test to the selected backends. You can also set `WGPU_POWER_PREF` or `WGPU_ADAPTER_NAME`
to select a GPU across backends.

Run `sivryn-desktop.exe --gpu-test` to render one frame in a hidden window without
accessing accounts or starting another session. This writes `gpu-test.log` separately.
For a hybrid GPU comparison, put [GPU-Test.cmd](apps/desktop/GPU-Test.cmd) next to
the executable in a writable folder and run it. It collects the results of automatic
selection and low-power and high-performance preferences for Vulkan and DirectX 12.
Review the report before sharing. The test does not upload anything.

## Development

```sh
cargo test                                  # all crates
cargo run -p sivryn-server                  # needs PostgreSQL + env vars, see deploy/.env.example
cargo run -p sivryn-desktop                 # desktop client
```

The server's integration tests (`crates/sivryn-server/tests`) start a real server per test,
each in its own PostgreSQL schema. They are skipped unless `DATABASE_URL` points to a database
the tests may create schemas in (in CI a missing `DATABASE_URL` fails the run):

```sh
DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres cargo test -p sivryn-server
```

To try something with two users on one PC, start more clients with `SIVRYN_PROFILE=<name>`:
each profile has its own settings and accounts (`%APPDATA%\Sivryn-<name>`) and runs next to
the usual client. The desktop's chat tests (`apps/desktop/src/chat.rs`) run against a server
given in `SIVRYN_TEST_INSTANCE` (registration open), e.g. `http://127.0.0.1:8080`.
On a test instance with LiveKit configured, also set `SIVRYN_TEST_LIVEKIT=1` to check
voice channel joins, encrypted audio and video, codec changes and key rotation.
For an isolated 1440p30 software H.264 benchmark, set `SIVRYN_TEST_MOTION=1`
and run `cargo test -p sivryn-media live_1440p_motion -- --nocapture`.
These tests generate their own inputs without accessing the microphone or desktop.
The native UI tests run without a window and exercise the composer, hover targets and animations.

The first build of `sivryn-media` and `sivryn-desktop` downloads a prebuilt libwebrtc
(about 200 MB). On Windows you need the MSVC build tools. `.cargo/config.toml` enables the
static CRT that libwebrtc requires.

| Crate | Purpose |
|---|---|
| [`sivryn-protocol`](crates/sivryn-protocol) | Wire types shared by server and clients (REST + gateway JSON) |
| [`sivryn-server`](crates/sivryn-server) | axum API, WebSocket gateway, MLS delivery service, LiveKit tokens |
| [`sivryn-client-core`](crates/sivryn-client-core) | UI-independent API and gateway client |
| [`sivryn-crypto`](crates/sivryn-crypto) | MLS groups per channel, message encryption, media key export |
| [`sivryn-media`](crates/sivryn-media) | Screen capture, hardware codec selection, LiveKit calls |
| [`sivryn-desktop`](apps/desktop) | Dioxus Native desktop client |

Design decisions and their trade-offs are documented in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

### Releases

Pushing a version tag runs [`release.yml`](.github/workflows/release.yml):

```sh
git tag -a v0.1.0-alpha.2 -m "Sivryn v0.1.0-alpha.2"
git push origin v0.1.0-alpha.2
```

It attaches the installer (`Sivryn.Desktop-win-Setup.exe`), the update packages and feed,
a portable `sivryn-desktop-<tag>-windows-x64.exe` and `SHA256SUMS.txt` to the GitHub release
and pushes the server image to `ghcr.io/rtbgg/sivryn-server:<version>`. Tags with a suffix such
as `-alpha.2` become pre-releases and don't update the image's `latest` tag. Release notes come
from the tag's section in [`CHANGELOG.md`](CHANGELOG.md) (`## v0.1.0-alpha.15`), so add it
before tagging; they also go into the update package. Without a section, a release drafted by
hand on GitHub keeps its notes, otherwise GitHub generates them from the commits.

Installed clients update themselves from these releases (pre-releases included) through
[Velopack](https://velopack.io): they check at start and every six hours, download in the
background and install at the next start or when the user restarts from the app. Every release
feed is signed with an Ed25519 key; the client only accepts feeds that verify against the public
key in `apps/desktop/src/updater.rs`. The private key (PEM) lives in the repository secret
`UPDATE_SIGNING_KEY`; without it the release job fails rather than publish unsigned updates.

The GHCR package is private after its first push. Make it public once under
*Package settings → Change visibility* so servers can pull it without logging in. Until there is
a non-pre-release, set `SIVRYN_VERSION` (e.g. `0.1.0-alpha.29`) in `deploy/.env` or let compose
build the image itself.

## Roadmap

- [x] Server: accounts, sessions, guilds, channels, roles, invites, gateway
- [x] MLS delivery service (key packages, ordered commits, welcomes)
- [x] LiveKit integration with per-source publish permissions
- [x] Media engine: capture, AV1/H.264 selection with hardware detection, E2EE media keys
- [x] Desktop client: login, servers, channels, encrypted chat, voice, screen share UI
- [x] Verify end-to-end on one machine (AV1 hardware encoding, 1440p received by a viewer)
- [x] Persist MLS state, sessions and message history on the client (credential store + SQLite)
- [x] Own audio engine: DeepFilterNet3/RNNoise, echo cancellation, voice activity, push-to-talk
- [x] Screen share audio (WASAPI process loopback), camera, device selection, per-user volume
- [x] Settings, global hotkeys, dark/light theme, German/English UI
- [ ] Verify across real networks (NAT, TURN) with several people
- [x] Friends, DMs and group calls, replies, edits, reactions, emoji, encrypted files and link previews
- [x] Categories, voice channel chat, profiles and statuses, unread counts, notifications, muting
- [x] Roles and channel permissions, drag and drop, image cropping, video posters
- [ ] OIDC login, rate limiting, search
- [ ] Linux and macOS clients, browser client, mobile

## License

Sivryn is licensed under the [GNU Affero General Public License v3.0 or later](LICENSE).
If you run a modified version as a service, you must publish your changes.
