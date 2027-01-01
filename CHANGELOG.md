# Changelog

What changed in each release, newest first. The release workflow uses the section of a tag as
the notes of its GitHub release and of its update.

## v0.1.0-alpha.34

This update focuses on the desktop interface. Servers running Alpha 33 need no
upgrade. Chat and call media remain end-to-end encrypted.

### Inbox and chat

- Open the inbox from the top right of the chat or friends list. The unread count
  stays visible there. Browse unread messages, mentions, replies, reactions and
  saved messages in one row of tabs while keeping the conversation in view.
- Filter by server, direct messages or the current chat. Marking messages read
  applies only to the selected scope. Reaction previews show who reacted and when.
- Switch between GIFs, emoji and server stickers in one panel above the message
  box. It follows multiline drafts and stays aligned when the member list is open.
  Press Escape to return to the draft.
- Search local chat history with quick filters for images, videos, files and links.
  Search, media, pinned messages and threads now open in a side panel.

### Calls and settings

- Check latency, jitter, packet loss and encryption at a glance. Expand individual
  streams for technical details. The mixer groups volume controls and shows levels.
- Review audio and notification options before sharing a screen. Expand quality
  options to adjust the stream.
- Find status and activity settings separately from devices and sessions. Preview
  themes and adjust chat spacing, font size and animation speed under Appearance.
- Text inputs now display placeholder hints. Buttons, tabs and empty views use
  consistent spacing and contrast in light and dark themes.

## v0.1.0-alpha.33

Update the server for session management, temporary activity and the connection test.
The server applies migration 0011 on startup. Chat and call media remain end-to-end encrypted.

### Calls and streaming

- Follow Windows audio or communications defaults as devices change. A missing pinned
  microphone stays silent until it returns. Adjust voices, streams, notifications and media
  separately in the mixer, with speaker meters, optional level balancing and stream ducking.
- Enable the click-through voice overlay for windowed games under Appearance.
  Choose a corner, size, opacity and active speakers only. Ctrl+Shift+F9 toggles visibility.
- Receive AV1 and H.264 with Windows D3D11 hardware decoding when available. Change this
  under Video. Connection statistics show the actual decoder and transport. Unsupported
  streams fall back to software. The main viewer can convert YUV to RGB on the GPU.
- Enable Simulcast when sharing to prefer H.264 and offer up to three resolutions.
  The layers share the bitrate budget and can fall back to software independently.
  Tested locally with NVIDIA NVENC. AMD AMF remains experimental. Explicit AV1 keeps
  one resolution.
- Crop the capture area, hide the cursor, reuse app-specific quality settings and suppress
  notifications while sharing. Minimized windows pause automatically. Ctrl+Shift+F10
  switches to the previous shared window in the same call.
- Double-click a stream for fullscreen, use 1:1 viewing, copy a frame to the clipboard,
  move or hide controls and adjust the grid. The pop-out player remembers its bounds.
- Test connectivity from About without sharing media. Inspect ICE transport and likely
  bottlenecks in calls. Stalled reconnections trigger another join attempt.

### Chat and personalization

- Record and review an Opus voice note outside a call. Send it as an encrypted attachment,
  view its waveform and play it at 0.5× to 2× speed.
- Scroll through older local history with a bounded message view. Return to the previous
  position in each channel, jump to unread or latest messages and open search hits in place.
- Filter the local inbox by server or chat. Browse unread messages, mentions, replies,
  reactions to your messages and saved items. Mark the selected scope as read.
- Format selected text, hide spoilers with double pipes, highlight code, quote multiple
  lines, continue lists and optionally compress eligible images before upload.
- Pick recent and favorite emoji, use quick reactions, enlarge GIF previews on hover or
  pause animations. Guild emoji named with the `sticker_` prefix appear as stickers.
- Customize colors, corner radius, spacing and motion. Set a temporary status or opt in
  to displaying a selected foreground game. These are server-visible presence metadata.

### Accounts and reliability

- Review active sessions, sign out another session and get notified of new sessions.
  Compare channel device codes and optionally transfer locked history offline between
  verified devices on the same account. Keep the encrypted file and secret separate.
- Recover pending sends from encrypted local storage after restarting. Review and retry
  them manually. The client also reports unexpected exits and high memory usage.
- Use separate Windows test and release caches. Verify CI, the build revision, checksums
  and the signed update feed before publishing release assets.

## v0.1.0-alpha.32

### Streams and calls

- Pop out a remote stream into a resizable Windows player. Move it to another monitor,
  double-click for fullscreen, scroll for volume, press M to mute or T to toggle always
  on top. Automatic picture-in-picture on channel changes is optional under Settings → Video.
- Choose Auto, Original, 1080p, 720p, Audio only or Pause per broadcaster. Voice stays
  connected. Auto reduces small tiles and suspends hidden video. Single-layer shares
  scale locally at the original network bitrate. Multiple available layers can be
  selected through LiveKit.
- Switch sources, change shared audio or pause picture and sound from the sharing gear.
  Confirm resuming after reconnecting. A fresh call requires selecting the source again.
- Reuse video buffers, limit preview work and avoid converting invisible frames.
  About and connection statistics show GPU, renderer, presentation rate, frame intervals,
  rendering time, memory and cache usage. Calls add capture and codec timings where
  available, dropped frames and a recent history of jitter and packet loss.

### Chat and files

- Browse media, files, links and pins by chat. Find the original message with surrounding
  context, browse image sets with the arrow keys, copy images or save attachments.
- Combine local search filters such as `from:alex in:general has:image after:2026-01-01`.
  German equivalents include `von:`, `hat:`, `vor:` and `nach:`.
- View transfer progress and speed, cancel a transfer or retry a failed file. Completed
  attachments in the same outgoing message are kept for retries. Privacy settings let
  you clear the media cache and optionally strip EXIF from JPEG and PNG uploads.
- Shared KLIPY GIFs now show their favorite star inside the top-right corner. GIFs and
  images follow their own aspect ratio without a dark frame. Picker thumbnails fill their
  tiles, while the chat keeps the complete picture.

### Privacy and compatibility

- No server migration is required for these client features on Alpha 31. MLS chat and
  encrypted call media remain mandatory. Search stays on this device. Existing KLIPY
  loading preferences also apply to the media drawer. Loading a GIF contacts KLIPY.

## v0.1.0-alpha.31

### Screen sharing

- Switch resolution, frame rate, bitrate, content priority and preferred codec from the gear
  during sharing. The video may pause briefly as the encrypted track changes. The selected
  window or display and the audio share stay in place.
- Choose Data saver, Balanced, Gaming, High quality or Desktop & text, or adjust the individual
  values. The configured bitrate is a ceiling. Server limits, viewer compatibility, available
  bandwidth and the picture being shared still determine actual quality.
- Added experimental AMD AMF encoding for AV1 and H.264 on Windows. The desktop client tests
  each encoder with real frames before using it. Driver errors fall back to WebRTC with
  end-to-end encryption still required. AMD hardware validation is pending.
- Fixed duplicate bandwidth adaptation on the WebRTC path and the disappearing stream
  volume slider. Windowed streams use pixel alignment and adjustable sharpening when reduced.
- Enable the stream statistics overlay in Video settings. Connection statistics now show
  encoder targets, available bandwidth and reported quality limitations. Save a local JSON
  report from About or the call statistics dialog to help diagnose playback issues.

### Chat and media

- Paste screenshots and copied image files into the message box on Windows. Preview
  attachments and crop still images in the draft before sending.
- A loaded GIF or direct image preview replaces its link while keeping the caption. Removed
  the GIF close button. Failed previews keep their links.
- Returning to a chat reuses recently decoded image attachments and GIFs in session memory.
  Offscreen animations pause. KLIPY media still loads directly from the provider, with the
  existing click-to-load privacy option.

No server upgrade is required for these changes on an Alpha 30 instance.

## v0.1.0-alpha.30

### KLIPY playback

- Fixed GIFs incorrectly shown as too large or unavailable when KLIPY
  returned a shorter identifier. Previously shared links work without
  resending. Favorites and recent GIFs recognize the same GIF across searches.
- **Visible KLIPY GIFs now load automatically by default**, including after
  upgrading. Fast scrolling skips downloads and playback stops offscreen.
  To require a click, turn off **Load KLIPY GIFs automatically** in
  **Settings → Privacy**.
- The link stays end-to-end encrypted in chat. Loading a GIF contacts KLIPY
  directly and reveals your IP address and the requested GIF to KLIPY.
  In-app playback still requires a [configured app key](https://github.com/RTBGG/Sivryn/blob/v0.1.0-alpha.30/README.md#klipy-gif-search).
- This is a desktop update. No server update or database migration is required.

## v0.1.0-alpha.29

### GIF search

- KLIPY replaces Openverse. Search for reactions, browse trends and categories,
  hover to animate previews and scroll for more results. Click a GIF to place
  its link into the draft. Favorites and the 48 most recently sent GIFs are
  saved locally as IDs in the encrypted account store.
- The link is end-to-end encrypted with the chat. Each viewer chooses when
  to load the GIF. Opening a GIF contacts KLIPY directly and reveals the
  viewer's IP address and the requested GIF. The picker sends search terms
  to KLIPY. Sivryn does not archive KLIPY media. Local file uploads continue
  to use encrypted attachments.
- **Setup required for in-app search and playback.** No app key is bundled.
  Without one, use the browser search and paste a KLIPY GIF page link into
  chat. For an instance-wide default, set `SIVRYN_KLIPY_APP_KEY` on the
  Alpha 29 server. All signed-in users can read that client key. A local
  key also works with older servers. See the [setup instructions](https://github.com/RTBGG/Sivryn/blob/v0.1.0-alpha.29/README.md#klipy-gif-search).
- No database or LiveKit changes are needed. Voice, video and screen sharing
  continue to require end-to-end encryption.

## v0.1.0-alpha.28

### Calls and screen sharing

- Voice, camera, screen video and shared audio always use end-to-end encryption,
  including in direct and group calls. The client waits for the channel's MLS
  key and blocks unencrypted tracks. Active calls refresh their media key when
  the MLS epoch changes.
- Encrypted AV1 screen sharing works through LiveKit with NVENC and software
  encoding. The transport preserves AV1 packet boundaries and keyframe markers.
  Older viewers trigger negotiation of a compatible codec such as H.264 or VP8.
- Upgrade the server and all clients together. The server migrates existing
  channels to encrypted media. Rejoin active calls after updating. AV1 requires
  Alpha 28 or newer on both ends. Signaling and participant metadata remain
  visible to the service.

### Chat

- Add static or animated server emojis in server settings with Manage Server.
  Use them in messages and reactions with the picker or type `:name:`.
- Search GIFs explicitly through Openverse. The search term goes to Openverse
  and previews load from Wikimedia Commons. Pick a GIF to attach it to the
  draft and send it as an encrypted file.
- Create multiple-choice polls with visible votes and follow reply threads in
  the available chat history. Typing indicators expire automatically.
- Press Ctrl+K to switch channels or direct messages. Save messages privately
  or mark them unread from the context menu. Both are stored on this device.
- Server emojis and typing indicators require the Alpha 28 server.

## v0.1.0-alpha.27

### Chat

- Search decrypted messages and file names on this device. Choose the current
  channel or all chats and open a match in context. Queries stay on this device.
- Drafts remember text, mentions and replies per account and channel across
  restarts. Editing a message preserves the draft. Attachments stay in memory.
- Right-click to pin a message. The pin button shows up to 50 pins per channel.
  Guild channels require Manage Messages. In private chats any member can pin
  or unpin. Pins sync live and disappear when the message is deleted.
- Format messages with bold, italics, strikethrough, lists, headings, quotes,
  inline code and fenced code blocks with a language label and copy button.

### Windows screen sharing

- Fixed missing AV1 and H.264 hardware encoding on supported NVIDIA cards.
  Sivryn tests NVENC with real frames and uses the codecs viewers can decode.
  If hardware encoding fails, the share retries through WebRTC.
- About shows the available screen encoder per codec. In a call, open connection
  statistics to check which encoder the share actually uses.

### Self-hosting

- Upgrade the server to 0.1.0-alpha.27 for shared pins. Migration 0008 runs
  automatically at startup. The remaining improvements are client-side.

## v0.1.0-alpha.26

### Microphone test

- Record five seconds in voice settings, then listen to the same sample
  unfiltered, with RNNoise or with DeepFilterNet. This comparison runs outside
  calls and stays in memory until you clear it or leave the page.
- Separate meters show input and processed levels. The voice gate indicator
  shows when speech passes through. The test flags clipping and quiet input
  and suggests a manual threshold when the sample has a clear pause.
- Muting immediately closes the voice gate, even during its speech hold.

### Call statistics

- Click the connection status to see quality, round-trip time, audio jitter,
  incoming packet loss, microphone bitrate and end-to-end encryption status.
  Clicking the channel name still takes you back to the call.
- Screen shares show measured resolution, frame rate, bitrate and codec for
  both directions, plus the encoder reported by WebRTC for your own stream.

### Screen sharing

- Choose Gaming, Video, Desktop or Text as a starting point. Resolution, frame
  rate and motion or detail preference can still be adjusted individually.
- Sivryn checks the available WebRTC encoders and the decoders announced by
  viewers. It can switch codecs during a share while keeping the audio track.
  The picture may pause briefly during a switch.
- WebRTC adapts the bitrate to the connection. When upload capacity falls,
  Sivryn also reduces frame rate or resolution according to your profile.
- No server upgrade is required from Alpha 25. Older viewers that do not
  announce their decoders use a compatibility fallback.

## v0.1.0-alpha.25

### Chat

- Your message appears immediately with its send status. If a send or edit fails,
  retry it or discard it without losing the next draft. The outbox keeps unsent
  text, replies and files for the current session only.
- Link previews load after delivery. A slow website no longer holds up the next
  message. Older clients may show the added preview as an edit.
- The client checks for a missing confirmation before resending. The updated
  server also recognizes repeated requests, including simultaneous retries.

### Calls and connections

- Sivryn detects unresponsive chat connections, reconnects and catches up on
  missed messages. If the live connection is blocked at startup, the client can
  still load chats over HTTP.
- After a temporary connection failure, Sivryn can rejoin a call if LiveKit
  cannot resume it. Mute and deafen settings carry over. Hang up to cancel.
  After a full rejoin, turn your camera or screen sharing back on yourself.

### Self-hosting

- Update the server to Alpha 25 for duplicate protection on retries and to
  prevent automatic rejoins from ringing direct and group calls again.
  The server applies the database migration at startup. Older clients can
  continue to connect.

## v0.1.0-alpha.24

### Windows startup

- Sivryn now tries Vulkan first and loads DirectX 12 only if needed during automatic
  graphics setup. The renderer skips unused shaders while keeping the same antialiasing.
- If the preferred graphics device fails to open, Sivryn tries other compatible
  devices. Startup logs now show the selected GPU, driver, renderer setup time and
  whether the first frame reached the window.
- Use `sivryn-desktop.exe --gpu-test` to test rendering without opening a session.
  The optional `apps/desktop/GPU-Test.cmd` script in the repository compares both
  graphics backends on hybrid systems.

### Calls

- DeepFilterNet preserves more quiet speech and reduces cutouts on low-level
  microphones. Some background noise may remain. If the filter fails during a
  call, Sivryn switches to RNNoise. Your saved filter choice stays the same.

These changes require no server update.

## v0.1.0-alpha.23

### Emoji and reactions

- Type `:smile:` for 😄 or start with `:sm` to see suggestions. Use the arrow keys
  and Tab or Enter to choose one. Escape closes the list.
- Hover over an emoji to see its shortcode. Reactions also show who reacted.
- Reactions fade in and out, counts animate and the remaining emoji slide into place.
  Messages move smoothly when the reaction bar appears, wraps or disappears.

### Desktop

- New messages fade in and deleted messages fade out. The surrounding messages
  slide into place, even when several arrive in quick succession.
- Scrolling and video frames reuse the chat layout. Unchanged messages keep their
  text layout when other parts of the window change.
- Fixed a crash when the pointer moved just after a message was deleted.
- Call participants and other controls have short entrance animations.

### Self-hosting

- The new chat features need no server update.
- Updated dependencies and the LiveKit image to v1.14. New installations using
  `setup.sh` use PostgreSQL 19. Existing Compose installations without
  `SIVRYN_POSTGRES_VERSION` stay on PostgreSQL 18. Back up and migrate the database
  before changing its major version.

## v0.1.0-alpha.22

### Calls

- Streams have their own volume: hovering a screen share shows a speaker at the bottom right,
  which mutes it on click and shows a slider (0–200 %) above it on hover. In fullscreen the
  slider sits in the bar at the bottom. The volume is remembered per person, the same one the
  right-click menu sets.
- The fullscreen button of streams and cameras moved from the top right to the bottom right.

### Server list

- Servers can be put in any order by dragging them in the server list. The order is saved on
  the server, so every device shows it; servers joined later go to the end.
- Needs the server update (database migration).

## v0.1.0-alpha.21

### Start problems

- When Sivryn can't start, it says so in a message instead of disappearing after a moment of
  busy cursor, with the reason and where the log is.
- Sivryn writes a log of each run to `%LOCALAPPDATA%\Sivryn\sivryn.log` (the run before in
  `sivryn.old.log`), and `crash.log` there now also records crashes outside Sivryn's own code
  (e.g. in a graphics driver), with the module they happened in.
- Starting Sivryn while a running one hangs shows a hint to end it in Task Manager, instead of
  doing nothing.

## v0.1.0-alpha.20

### Fixed

- New members of a server can read the messages written before they joined. Their client
  opened the channel right away and, finding no sign of the existing encryption group (its
  creator was still alone in it), started a second one, which had neither the earlier messages
  nor their history keys. Clients now wait to be added to the existing group instead.
- Someone who signs up with a server invite is added to the server's channels as soon as their
  device exists; before, the members tried while there was no device yet. Members also add
  everyone who joined while they were offline when they start Sivryn.
- Needs the server update. Messages from servers where this already went wrong may stay
  unreadable for those members.

## v0.1.0-alpha.19

### Fixed

- The title bar keeps Sivryn's colors when the window was started hidden in the notification
  area (e.g. with Windows) and opened later.

## v0.1.0-alpha.18

### Fixed

- Memory use no longer grows while the window is open. Every layout pass (a blinking text cursor,
  a playing GIF or video) left a few nodes behind in Blitz, which added up to hundreds of
  megabytes over time.

### Media

- Images, GIFs and videos shrink with the chat when it gets narrow (member list shown, small
  window), keeping their aspect ratio. Before, only text did, and media ran under the member
  list.
- The chat keeps at least 480 px: in a narrower window the member list (and its button) steps
  aside until the window is wide enough again.
- Chat videos show their volume slider upright above the speaker while it is hovered, which
  leaves the timeline more room.

### Invite links

- Invites are links now (`https://chat.sivryn.com/CODE`, also `…/invite/CODE`); "Invite friends"
  copies the link. Opening one starts Sivryn: signed in, it joins the server right away; signed
  out, the login screen is filled in with the instance and the invite code; signed in to another
  instance, it offers to sign out and join there. Pasting a link into "Join a server" or the
  registration's invite field works too.
- The instance's address shows a small page with a download of the newest Sivryn, and invite
  links show the server's name and member count with buttons to open Sivryn or download it.
- Needs the server update.

### Screen sharing

- The mouse pointer shows in screen shares again. Sivryn now draws it into the picture itself,
  the same way on every screen (libwebrtc's capture on many PCs had no pointer at all), and it
  follows the mouse even when nothing else on the screen changes.

## v0.1.0-alpha.17

### Fixed

- Muting or deafening with the keyboard shortcut could crash the client.
- A hidden window could stop reacting until it got an event of its own (Blitz polled its tasks
  only once per wake-up).

### Message box

- Long messages wrap onto new lines, and the box grows with its text (up to a third of the
  window). Enter sends, Shift+Enter starts a new line.

### Media player

- Unmuting a video or audio file goes back to the volume it had before muting, instead of 100 %.
- The audio player uses two rows: play, name and download on top, a wide timeline with time and
  volume below.
- Muting a video in fullscreen no longer crashes the client, and the fullscreen volume slider
  follows the mouse smoothly while dragging.

### Channel list

- The buttons that appear when hovering a channel (chat, settings) sit closer to the edge and no
  longer jump while a channel is being dragged.

### Windows

- Sivryn has an icon in the notification area: the Sivryn mark with your status, or in a call a
  green bubble that fills while you speak. Click it to open Sivryn; its menu checks for updates
  or quits.
- New settings page "Windows": start with Windows, start minimized (only the notification area
  icon) and close to the notification area. All three are on by default; starting with Windows
  is only offered by the installed version.
- During a call, the taskbar preview has buttons for camera, microphone, headphones and hanging
  up.
- Starting Sivryn while it is already running brings the running one to the front.

### Look

- Status dots are cut cleanly out of avatars, also on hovered and selected rows.
- Text longer than the message box can show scrolls inside it, with a scroll bar, and follows
  the cursor while typing.

## v0.1.0-alpha.16

### Message history for new members

- New members of a server can read the messages written before they joined, still end-to-end
  encrypted: messages also get a copy sealed with the channel's history key, and whoever adds
  someone to a channel hands them the keys inside MLS. Removing someone starts a new key.
- On by default; server settings have a switch ("New members see earlier messages"). It applies
  to messages sent from now on. Direct messages and groups don't share history.
- Needs the server update (database migration).

### Voice

- In a server's AFK channel the microphone is always muted and can't be unmuted there.

### Members and channels

- Right-clicking yourself in the member list offers the roles you can give, like for others.
- Channel names that don't fit stay on one line and end with "…" instead of wrapping.
  `white-space: nowrap` now works in general, and text cut off by `overflow: hidden` ends with an
  ellipsis.

## v0.1.0-alpha.15

### Fixed

- The client could crash when switching servers. The same cause was likely behind a rare crash
  while dragging channels.

### Message box

- Right-click menu with Cut and Copy (when text is selected), Paste (when the clipboard holds
  text) and Select all. A right click keeps the selection.
- Double-click selects a word, triple-click the whole text.
- A selection made by dragging keeps going when the mouse leaves the box, and releasing it over
  the "+" button no longer opens the file picker.
- After picking an emoji, the cursor is back in the message box, right after the emoji.
