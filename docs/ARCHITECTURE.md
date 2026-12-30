# Architecture

Sivryn exists because screen sharing on mainstream platforms looks bad. Every decision below
puts screen sharing quality first, then easy self-hosting, then everything else.

```
 Desktop client (Rust)                             Server (Docker Compose)
┌──────────────────────────────┐             ┌──────────────────────────────────┐
│ Dioxus Native UI (Vello/wgpu)│   HTTPS     │ Caddy (TLS, one domain)          │
│  └ video → wgpu texture      │────────────▶│  ├ /api, /gateway → sivryn-server│
│ client-core (REST, gateway)  │  WebSocket  │  └ /rtc, /twirp   → LiveKit       │
│ crypto (OpenMLS)             │             │ sivryn-server (axum)             │
│ media                        │             │  ├ PostgreSQL                    │
│  ├ capture (libwebrtc)       │  WebRTC     │  └ event bus (in-process / NATS) │
│  ├ HW encode AV1 / H.264     │════════════▶│ LiveKit SFU (UDP 7882, TCP 7881) │
│  └ LiveKit Rust SDK          │  (SRTP+E2EE)│                                  │
└──────────────────────────────┘             └──────────────────────────────────┘
```

## Decisions

| Area | Choice | Why | Trade-off |
|---|---|---|---|
| SFU | **LiveKit** | Mature, no transcoding, simulcast/SVC, AV1, Rust SDK, single Docker image | Written in Go and runs as its own service |
| Client | **Native Rust with native media** | Full control over capture and encoder (resolution, fps, bitrate, codec, degradation), low RAM | More UI work than a web stack |
| UI toolkit | **Dioxus Native (Blitz)** | GPU rendering without a webview, video as a wgpu texture, the same RSX later for web and mobile | Still experimental. Video rendering sits behind `VideoSurface` so it can be swapped |
| First platform | **Windows** | Where the founding users are | `DesktopCapturer` from libwebrtc already covers macOS and Linux |
| Codecs | **Adaptive AV1 → H.264** | AV1 needs 30–50 % less bitrate for the same quality and has screen content tools. H.264 is decodable everywhere | Detection and fallback logic |
| Backend | **axum + tokio** | De-facto standard, tower middleware | none |
| Database | **PostgreSQL + sqlx** | Robust, full-text search later, migrations embedded in the binary | One more container |
| Realtime protocol | **JSON over WebSocket** | Debuggable, any language can build bots and clients | Larger than binary formats, which doesn't matter for chat traffic |
| Scaling | **In-process bus, optional NATS** | Small instances need no extra service | Abstraction from day one |
| Auth | **Local accounts + optional OIDC** | Works out of the box, and homelabs can use SSO | Two login paths |
| Model | **Discord-like, standalone instances** | Familiar and simple | No federation |
| E2EE | **MLS for text and media** | The server never sees content, and keys rotate on membership changes | No server-side search; devices must be added to groups |
| Deployment | **Docker Compose + Caddy** | Automatic HTTPS, one domain, `setup.sh` generates secrets | Ports 80/443 must be free (otherwise disable the Caddy profile) |
| License | **AGPL-3.0** | Hosted forks must share improvements | Some companies avoid AGPL |
| Audio engine | **Own engine (cpal/WASAPI) instead of WebRTC's audio device module** | The microphone chain and playback are ours: noise filter choice, echo cancellation, voice activity / push-to-talk gate, per-user volume, output device, UI sounds | More code to maintain; WebRTC's ADM did device handling for free |
| Noise suppression | **DeepFilterNet3 (default), RNNoise and WebRTC NS selectable** | DeepFilterNet reduces keyboard and fan noise with ~30 ms of latency. RNNoise is the lighter option | DeepFilterNet uses the GitHub version with `tract` pinned to 0.21.4 and an 8 MB embedded model |
| Echo cancellation / AGC | **sonora** (pure Rust port of WebRTC AEC3 and AGC2) | Keeps echo cancellation with our own pipeline, no C++ build | Young crate (0.2); two of its crates are vendored (see `vendor/SIVRYN-PATCHES.md`) |
| Local storage | **SQLite (bundled) + OS credential store** | MLS keys are single-use, so decrypted history must be kept locally; per-row XChaCha20-Poly1305 under a key in Windows Credential Manager, together with the session token | Channel/author IDs and timestamps are readable in the database |
| Camera | **nokhwa (Media Foundation)** | Cross-platform later (V4L2, AVFoundation) without new code | MJPEG decoded on the CPU (zune-jpeg); NV12/YUY2 preferred when the camera offers them |
| Global hotkeys | **Polling `GetAsyncKeyState` every 10 ms** | No keyboard hook: no input lag if the app stalls, nothing for anti-cheat to flag, mouse side buttons work | Up to 10 ms detection delay; Windows only for now |
| Screen share audio | **WASAPI process loopback** | Window share: only that app's sound. Screen share: everything except Sivryn, so voices never echo back | Windows 10 2004 or newer |
| UI design | **Graphite & violet, Inter bundled, dark + light** | Modern and calm; identical text rendering on every platform | +0.9 MB font in the binary |
| Attachments | **Encrypted files on a local volume** | Each file gets its own XChaCha20-Poly1305 key, which travels inside the MLS message; the server stores only ciphertext under `SIVRYN_FILES_DIR` | No server-side thumbnails or deduplication; S3 would need another backend |
| Edits, reactions, replies | **MLS messages of their own kind** (`edit`, `reaction`, pointing at a message) | The server never sees what was changed or which emoji was used | Clients fold them into the message; history pages contain them too |
| Link previews | **Built by the sender** (like Signal) | Receivers never contact the linked site, the server never sees the URL; preview images are uploaded encrypted | The sender's IP is visible to the linked site; can be turned off |
| Video playback | **Media Foundation source reader** | Decodes H.264/HEVC/VP9/AV1 with the GPU where available, no extra codecs shipped | Windows only; formats depend on installed codecs |
| Emoji | **Bundled Twemoji font and Unicode shortcodes** | One lookup for input, picker search and hover. Blitz reports the text cluster under the pointer so joined emoji stay selectable | The picker covers the bundled font. Newer emoji may need a fallback font |
| Text selection | **Blitz patch** | Select within one message, double/triple click, Ctrl+C | Selection can't span several messages |
| Friends and DMs | **Request + accept; DMs from friends and (optionally) server members** | Familiar, and blocking or turning off server DMs stops unwanted messages | Groups are capped at 10 members |

## Screen sharing pipeline

1. **Capture**: `libwebrtc::desktop_capturer` (Windows Graphics Capture on Windows) on a
   dedicated thread at the configured frame rate, cursor included.
2. **Convert**: BGRA → I420 with libyuv, then downscale to the instance limit if needed
   (e.g. 4K → 1440p), keeping the aspect ratio.
3. **Codec choice** (`sivryn_media::codec`): query the LiveKit WebRTC runtime for
   encoders and decoders. On Windows, test AV1 and H.264 through NVENC and AMD AMF
   where WebRTC exposes passthrough but lacks a built-in hardware encoder. Each
   successful probe produces a keyframe. Intersect these capabilities with all
   viewers' decoder lists. An explicit preference must be compatible with every
   viewer. Auto prefers hardware in server preference order. AMF loads only
   from the Windows system directory and selects a Radeon DXGI device. It
   interleaves I420 chroma into NV12 on the capture thread.
4. **Encode and publish**: LiveKit `TrackPublishOptions` carry the selected codec,
   encoder backend, bitrate, frame rate and content hint. The native WebRTC
   path uses temporal SVC for AV1/VP9 and simulcast for H.264/VP8. The direct
   NVENC or AMF path sends a single layer from I420 through an encoded source, using
   WebRTC bitrate and keyframe requests. A codec or quality change replaces the track and
   source while capture, preview and audio continue. A driver or publication
   error disables direct encoding for the rest of that share. Only the pre-encoded
   path reduces capture based on the outgoing bandwidth estimate. Native
   WebRTC encoders handle resolution and frame rate adaptation internally.
   - *Sharp text* → `MaintainResolution` (reduce frame rate)
   - *Smooth motion* → `MaintainFramerate` (reduce resolution)

   **HDR displays**: libwebrtc captures 8-bit frames, which look washed out from an HDR desktop.
   For a screen or window on a display with HDR on (DXGI color space G2084), Sivryn captures
   with Windows Graphics Capture in 16-bit float (scRGB) instead and tone-maps on the GPU with
   a D3D11 compute shader: divide by Windows' SDR white level (so SDR content looks as on an
   SDR screen), keep values below a knee, roll the highlights off smoothly, encode as sRGB.
   The result enters the normal path through libyuv.
   **Mouse pointer**: both paths capture without it (libwebrtc's DXGI capturer never draws one,
   and on the HDR path it is up to Windows). Sivryn draws the current pointer into each I420
   frame instead: its shape rendered once per cursor on black and white (for transparency,
   including inverting cursors), placed by the source's screen or window rectangle. When only
   the pointer moved, the HDR path sends its last frame again with the pointer in its new place.
5. **Receive**: decoded frames → RGBA → `watch` channel (latest frame only, no lag build-up)
   → `VideoSurface` uploads to a wgpu texture and draws it letterboxed into the canvas.
   Windowed screen shares align to physical pixels and restore local contrast
   during moderate reductions. Fullscreen and enlarged views keep area filtering.

Encrypted AV1 requires the `sivryn.video.decoders.v2` participant attribute.
For legacy peers the advertised decoder list omits AV1. The WebRTC binding
wraps the opaque encrypted access unit in sized AV1 OBUs, including routing
markers for the RTP packetizer and LiveKit keyframe detection. It removes
this envelope before handing the frame to the original decryptor. The SDK
handles frame authentication and encryption. See `vendor/SIVRYN-PATCHES.md`.
The opt-in LiveKit test in `screen/live_test.rs` exercises codec switches,
key changes, live quality changes, hardware where available and software fallback.

### Viewer and sender controls

The shell maps a visible feed to a large view or tile and suspends hidden video. Screen
reception preferences belong to the broadcaster within the active call, so a codec
republish can replace a track without resetting the viewer's choice. Only subscribed
GCM publications are eligible. Pausing a share also disables its associated share
audio. Microphone subscriptions are independent. Camera simulcast allows dimension
requests. Single-layer shares scale with libyuv before conversion to RGBA. A returned
watch buffer is reusable only after all rendering references have gone away.

The Windows player has a dedicated Win32 message thread and borrows the same decoded
RGBA frame as the main window. The pointer is valid only through the synchronous
paint step. A channel change can open the player automatically. Leaving the call
drops the player. Sender pause replaces the outgoing picture with black and discards
loopback samples. The capture devices remain open until sharing stops. A fresh
connection requires the user to select the source again.

The performance panel counts successful presentations of the main surface, including
idle periods in the FPS denominator. Active gap excludes intervals of 250 ms or more.
Codec timings are WebRTC cumulative averages where available. Hardware
passthrough time is omitted because it excludes the actual encoder. Network charts
retain up to 30 samples while the call statistics dialog is open.

## End-to-end encryption

- Every channel is one MLS group whose members are **devices**.
- DMs and groups are MLS groups like any channel.
- The server is the delivery service. It stores one-time key packages (only claimable by
  people who share a guild, a DM or a friendship), orders commits per channel through a primary key on
  `(channel_id, epoch)` (a losing commit gets `409`, and the client discards it and catches
  up), and relays welcomes.
- Messages are stored as MLS ciphertext. The server cannot read them. Edits and reactions
  are encrypted messages of their own kind; files are encrypted with a per-file key carried in
  the message.
- Voice and video E2EE: `media_key = MLS-Exporter("sivryn media e2ee v1", channel_id, 32)`
  feeds LiveKit's frame encryption (AES-GCM) for every call, including DMs,
  camera, screen video and shared audio. The client requires a key even with
  legacy server settings. New MLS epochs replace the active shared key in slot
  zero, including after local membership commits. Group membership controls
  key access. Joining or leaving the call alone does not change the MLS group.
- Signaling, participant attributes, typing events and pin IDs are service
  metadata. Guild emoji images are guild assets. Messages, polls, replies and
  votes are encrypted. Bookmarks and unread markers stay in the local account
  store.
- KLIPY queries originate in the desktop client. An authenticated
  `GET /api/v1/instance/klipy` returns the optional client app key with
  `Cache-Control: private, no-store`. No Sivryn session or user identifier
  is sent to KLIPY. The picker sends a canonical page link as MLS text.
  Sender-side link previews exclude KLIPY. By default, visible GIFs resolve
  via the Items API after a short scroll delay. Disabling automatic loading
  in Privacy requires a click for each GIF. Search slugs can have a query
  suffix missing in Items responses. Matching preserves the original
  slug for requests and sharing. The client accepts HTTPS
  media URLs from KLIPY's documented static domains, refuses redirects,
  bounds decoding and keeps active previews in memory. Loading reveals
  the viewer's IP and the requested GIF to KLIPY. Favorites and recent
  slugs are local, sealed per account. The server stores neither list.

- Chat attachments keep ciphertext on disk. In RAM both file bytes and decoded
  previews belong to the signed-in session and distinguish attachment keys.
  The decoded LRU holds at most 128 entries and 128 MiB of pixels. Animations
  outside the viewport stop advancing. KLIPY playback bypasses both caches.
- Diagnostic JSON uses an explicit allowlist of GPU models, driver versions,
  supported codecs and aggregate media metrics. It excludes logs, ICE addresses,
  SDP, tokens, participant IDs, names, chat contents and window titles.

**Client state:** each device's MLS state (identity, signing key, groups, unused key
packages) is exported after every change into an encrypted SQLite database, next to the
decrypted message history. Groups keep the keys of the last 16 epochs, so after being offline
a client applies missed commits first and still decrypts the messages sent in between
(`GET /messages?after=`). Key packages are topped up when fewer than 20 are left
(`GET /devices/{id}/key-packages`). Decrypted messages are stored before the MLS state that
consumed their keys, so a crash can cause a refetch but never a lost message.

If two devices create the same channel group at the same moment, the server accepts only one
first commit; the other device drops its provisional group (epoch 0, only itself) and joins from
the winner's welcome, even when the welcome arrives before its own commit is rejected.

A group whose creator is still alone in it has no commit on the server, so a device only
creates a channel's group when the channel has neither commits nor messages; otherwise it waits
to be added. A second group would leave the first one's messages and history keys behind.
Members add newcomers when they join, when they register a device (the server sends
`ChannelAccessChanged` to the guilds of whoever registered one: someone who signed up with a
server invite joined before having a device), and at start for everyone who joined while they
were away. A device that joins by welcome while holding history keys for the channel hands them
to the group.

**History for new members:** MLS deletes message keys after use, so a device added later can't
read what was sent before. Guilds that share history (`share_history`, on by default) therefore
also seal every message, edit and reaction with the channel's *history key* (XChaCha20-Poly1305,
bound to channel, author, kind and target) and store that copy next to the MLS ciphertext
(`messages.history`). The keys only travel inside MLS, in messages of their own kind
(`history_keys`, never shown):

- the first message in a channel starts a key and hands it to the group;
- whoever adds devices to a channel's group hands them all of the channel's keys;
- removing someone starts a new key, so they can't read what comes after.

A client that receives new keys opens the copies MLS couldn't decrypt and goes back up to 2000
messages on the server for the ones they unlock. A key is kept only after it was handed out.
The price is weaker forward secrecy for history: whoever gets hold of a history key can read
everything sealed with it. DMs and groups don't use history keys.

**Known limits:** without history sharing (DMs, groups, guilds that turned it off, and messages
from before the feature), messages sent before a device joined cannot be decrypted (forward
secrecy by design). A device of the same user added later only sees history through the same
history keys.

## Audio pipeline

```
mic ─ cpal ─ resample 48k ─ gain ─ HPF+AEC3 ─ noise filter ─ AGC2 ─ gate ─ LiveKit (Opus 64k, DTX, RED)
                                      ▲
LiveKit ─ per-user volume ─ mixer ─ cpal ─ speakers/headset
          sounds, mic test ─┘   └─ far-end reference for AEC3
```

Everything runs in 10 ms frames at 48 kHz on two threads that exist only while needed
(call, mic test, sound). Device callbacks only touch lock-free ring buffers. RNNoise always
runs as the speech detector for automatic voice activity, whatever noise filter is selected.
DeepFilterNet processes the full model SNR range and limits suppression to 20 dB to protect
quiet speech. Its input gain can rise by up to 24 dB for quiet microphones. The filter
reverses this gain after the model's three-frame delay, before the optional automatic
gain control and voice gate.

Screen share audio (process loopback) is published separately as `ScreenshareAudio`: Opus
stereo at 128 kbit/s without DTX, with its own volume per viewer.

Each remote voice has a small jitter buffer in the mixer: it starts once 60 ms are buffered,
drains gently above 120 ms (one sample pair per frame, following clock drift without audible
cuts) and is cut back only after a stall (above 300 ms). The mixer also measures each voice it
plays; that level, together with the local voice detection, drives the speaking indicators
without the delay of LiveKit's server-side speaker report. Both audio threads run at raised
priority, and voices that ran dry are logged every 30 s.

## Event flow

REST writes go to PostgreSQL and then to `EventBus::publish`, addressed to a guild, a set of
users (DMs, friends) or devices (MLS welcomes). Every gateway connection subscribes to the bus
and keeps what is addressed to it. Presence is counted per user across their connections. With NATS configured, events cross instances. A client that falls too
far behind is disconnected and resyncs on reconnect.

Presence carries a status (online, away, busy). Invisible users are announced as offline to
everyone else; busy users get no desktop notifications.

## Invite links

The server answers `/` with a page about the instance and a download of the newest desktop
installer (the newest GitHub release, pre-releases included, cached for ten minutes), and
`/{code}` or `/invite/{code}` with the invite: server name, member count, and a button to open
`sivryn://join/{host}/{code}`, which the page also tries right away. `GET /api/v1/invites/{code}`
gives the same preview without signing in.

Installed clients register the `sivryn` scheme under `HKCU\Software\Classes` on every start
(the uninstaller removes it). Started with a link while Sivryn already runs, the new process
hands the link to the running one (`WM_COPYDATA` to its notification area window) and ends.
Signed in to the link's instance, the client joins at once; signed out, the login screen is
filled in with the instance and the code; signed in elsewhere, it offers to sign out and go
there.

## Roles and channel permissions

Permissions are a 64-bit mask per role. A member's guild permissions are the union of
`@everyone` and their roles; the owner and administrators have everything. In a channel,
overwrites are applied Discord style, the category's first, then the channel's: within each,
`@everyone`, then all of the member's roles together (denies before allows), then the member's
own overwrite. The same function (`sivryn_protocol::permissions::channel_permissions`) runs on
the server, which enforces it, and is reported to clients per channel.

Members can only manage roles and members below their own highest role and can't grant
permissions they lack. Channels someone can't see are left out of their guild, their read
states and voice lists; events about them only go to those who can see them.

Private channels stay end-to-end encrypted for exactly their readers: `/channels/{id}/members`
returns only members who may view the channel, and when roles or overwrites change the server
sends `ChannelAccessChanged`, after which devices in the channel's MLS group add the members who
gained access and remove those who lost it.

## Read states and notifications

The server stores, per user and channel, the newest message ID they have read (`read_states`).
Message IDs are UUIDv7, so "unread" is just "newer than the stored ID", and the counts are
computed on the server when a client starts. While running, the client counts new messages
itself and acknowledges the newest one once per channel when it is read (opening the channel,
or the window gaining focus with that channel open). Mutes (with an optional end time) and the
per-server notification level (all messages, mentions only, nothing) are stored on the server
too, so they follow the account to other devices. Notifications are Windows toasts (WinRT,
registered under the app ID `Sivryn.Desktop`); clicking one opens its channel.

## Client caching

Files are cached on disk in `%LOCALAPPDATA%\Sivryn\cache\files` exactly as the server stores
them: attachments and link preview images stay encrypted there (their keys only live in the
encrypted message store), public files such as server icons, avatars and banners are plain.
The cache is trimmed to 1 GB at startup, least recently used first. Decrypted files are only
kept in memory for the session. The share
picker's live previews use the same Windows Graphics Capture path as sharing itself, one frame
per second per source, scaled down on the capture thread.
