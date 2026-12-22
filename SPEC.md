# Open Display Protocol (ODP): version 1.0

Status: **frozen** (2026-11-27): 1.0 changes only by errata; new features come as 1.x minor versions (optional
messages and fields). The reference implementation is this repository's `odp` crate.
This text is licensed under CC BY 4.0; the code in this repository under MPL-2.0.

Goals: a receiver can be written on any platform from this document alone. It must not depend on Omninput's private
formats (heartbeats on UDP 54321, the 39-byte input packets, `omninput-peer-v1`), which stay as they are for
Omninput-to-Omninput use. A host speaks both.

Terms: **host** sends a screen (or runs cinema); **receiver** shows it; **session** is one host–receiver link; **group**
is the set of receivers in one synced presentation.

## Versioning

- The protocol is `odp/<major>.<minor>`. Both sides send the versions they support in `hello`; they use the highest
  common one. A minor version only adds optional messages and fields; unknown fields and message types are ignored.
  A major version may break; hosts keep the previous major for at least a year.
- Capabilities, not versions, decide features (`caps` in L3): codecs, profiles, touch, audio, cinema, latency info.
- 1.0 is the 0.1 draft frozen: the same messages and packets. Both sides send `["odp/1.0", "odp/0.1"]` so that
  implementations of the draft keep working. The key-derivation labels below (`odp/0.1 pair`, `odp/0.1 session`,
  `odp/0.1 <direction> <channel>`) are fixed strings in every version, not the version spoken. The discovery TXT record
  says `v=1.0` (receivers that say `v=0.1` are treated the same).

## Layers

| Layer | What | Transport |
|---|---|---|
| L0 Discovery | finding receivers and hosts | DNS-SD over mDNS |
| L1 Control | one ordered, reliable channel per session | TCP (54330-54332 when free, else any port) |
| L2 Pairing and keys | PIN/QR pairing, per-session keys, encryption | inside L1, then AEAD everywhere |
| L3 Session | capabilities, start/stop, mode, layout | L1 messages |
| L4 Media | video and audio packets with presentation times | UDP (port from L3), or the web profile |
| L5 Clock and sync | shared clock, latency reports, calibration | UDP (same socket as L4) |
| L6 Input | keyboard, pointer, touch from receiver to host | UDP (same socket), reliable keys via L1 |
| L7 Cinema | co-playback signalling | L1 messages |

### L0 Discovery
- Receivers advertise `_odp-receiver._tcp.local` with TXT records: `v=0.1`, `id=<receiver id>`, `fp=<key fingerprint>`,
  `name=<display name>`, `paired=0|1`, `role=receiver`; optionally (1.3) `pin=remote|touch|click|pad|shown`: how
  someone at the screen brings up its PIN (OK on a remote, a tap, a click, A on a game controller, or it shows one
  already), so a host's "type the PIN" step can say the right thing. Absent: the host says it generally.
- The SRV record gives L1's port. Receivers try 54330, 54331 and 54332 first (easy to type) and take any free port
  when those are taken, so hosts use the advertised port, and a receiver shows its address and port for typing.
- Hosts may advertise `_odp-host._tcp.local` (used by receivers for wake rules and to show "who can cast here").
- Receivers may also answer a unicast `probe` on L1's port, for networks that block multicast.
- Omninput hosts additionally see receivers in their own heartbeats (`role: "receiver"`); that is internal.

### L1 Control channel
- Framing: `u32` big-endian length (at most 64 KiB), then a JSON object, sealed on the control channel once the session
  keys exist. Each message has `t` (type) and, for requests, `id` (echoed in the reply). JSON (not CBOR) keeps it easy
  to implement and read everywhere; the messages are small.
- Message families: `hello`, `pair.*`, `session.*`, `clock.*` (bootstrap only), `input.key` (reliable key events),
  `cinema.*`, `error`, `bye`. Every reply to a request is either the matching `*.ok` or `error {code, text}`.

### L2 Pairing and encryption
- Each side has a long-term **Ed25519** identity key; fingerprint = first 16 hex of SHA-256 of the public key,
  shown `XXXX-XXXX-XXXX-XXXX`. (Omninput's P-256 key stays for its own protocol; hosts hold one ODP key too.)
- **Pairing with a PIN:** the receiver shows a 6-digit PIN. Both sides run **SPAKE2** (Ed25519 group; host is side A
  with identity `odp host`, receiver side B with `odp receiver`) with the PIN, derive `h2r` and `r2h` keys from the
  shared secret with HKDF-SHA-256 (salt `odp/0.1 pair`), and each sends its identity key sealed with ChaCha20-Poly1305
  under its direction's key. A wrong PIN fails the seal check and reveals nothing more; the receiver locks pairing for
  30 s after 3 failures.
- **Pairing with a QR code:** the QR carries `odp://pair?id=…&fp=…&pin=…`; scanning it on the host pins the
  fingerprint as well as supplying the PIN.
- **Order on a new connection** (framed JSON, before encryption): host `hello`, receiver `hello`; when pairing, host
  `pair.start`, receiver `pair.start`, host `pair.confirm`, receiver `pair.confirm`; then each side's `session.offer`
  (ephemeral and identity key, no signature), then each side's `session.offer` again with its signature over both
  offers (byte strings in JSON are standard base64). Everything after is sealed. A receiver not showing a PIN answers
  an unknown host's `pair.start` with `error {code: "not_pairing"}`. The receiver reads the host's first message
  before sending its own `session.offer`: a host it knows may send `pair.start` instead (it lost its keys), and while
  a PIN is shown pairing again replaces the stored key.
- **Every session:** an X25519 ephemeral exchange, signed by both identity keys, then HKDF-SHA-256 derives separate keys
  for control, media and input in each direction (HKDF-SHA-256, salt = the signed transcript, info `odp/0.1 h2r media`
  and so on). All L1 messages after the exchange and all UDP packets are sealed with **ChaCha20-Poly1305**: a sealed
  message is the 8-byte counter, then ciphertext and tag; nonce = 4-byte channel tag (`odpc`, `odpm`, `odpi`) ‖ the
  counter. Receivers accept a counter once, within 1024 of the highest seen. A session lasts at most 2^32 messages
  per channel or 24 h; then a new exchange.
- Unpairing removes the stored key; a receiver can be reset to forget all hosts (kiosk: a button on the boot screen).

### L3 Session
- `hello {versions, id, name, role, caps}`. Receiver caps: `decode` (list of `{codec, profile, level, max_w, max_h,
  max_fps, hw}`), `display` (`w, h, refresh_rates, hdr, edid_latency{video_ms, audio_ms}`), `audio` (channels, rates),
  `input` (`keyboard, pointer, touch{max_contacts}, pen`), `streams` (ODP 1.5: pictures it plays at once, one per computer
  shown side by side; absent or 0 means 1), `cinema` (`{drm: [widevine|playready|fairplay], level}` or
  absent), `profile` (`rt` | `web`).
- `session.start {mode: mirror|extend|cinema, video{codec, w, h, fps, bitrate}, audio{codec, rate, channels},
  udp_port, group, region?}` → `session.ok {udp_port}`. `region {x, y, w, h}` (each 0..65535 of the picture's width or
  height): a screen of a wall shows only that part, enlarged to fill it; absent, the whole picture.
- `session.update` (resolution, bitrate, cadence 24/30/60, group membership), `session.pause`, `session.stop`.
- `device.rename {name}`: a paired host names a device nobody sits at (a kiosk, a TV box); a device with its own
  owner answers `error` and keeps its name.
- `session.layout {screen_id, w_mm, h_mm}` lets the host place the receiver in its screen layout.
- Several hosts at once: a receiver may hold a link and session with more than one host. It shows their pictures side
  by side (a split screen), plays the sound of the one it focuses, and sends its keyboard, pointer, touch and pen to
  that one; each host sees an ordinary session. A host may also send each screen of a wall its own part, cropped
  before encoding, with no `region`.

### L4 Media
- UDP datagrams ≤ 1200 bytes (fits common MTUs, IPv4 and IPv6). Header: `version(1) kind(1) stream(1) flags(1)
  seq(4) pts_us(8) frame(4) frag_index(2) frag_count(2)`, then the sealed payload.
- Video: H.264 (baseline/main, required), HEVC (main, optional), AV1 (optional); Annex-B access units split into
  fragments; IDR on request (`session.keyframe`), intra refresh preferred; loss handling by NACK (`media.nack {seqs}`)
  within the jitter budget, then XOR-FEC (one parity per N fragments, N negotiated), then a keyframe request.
- Audio: Opus, 10 ms frames, 48 kHz, stereo or multichannel; PCM allowed for the `rt` profile on LAN only.
- `pts_us` is on the **shared clock** (L5): the time the frame should be visible / the sample should be heard.
- Congestion: the receiver reports loss and arrival jitter each second (`media.report`); the host adapts bitrate
  (simple delay-based control).
- **Web profile** (TV platforms whose apps can't use UDP: webOS, Tizen, browsers): the host serves the receiver page
  (`web/page`, with `web/` as WebAssembly) and the page connects back over a WebSocket at `/odp`. Each binary message
  is one byte for the channel (0: L1 control bytes, exactly as on TCP; 1: one L4 datagram, exactly as on UDP, clock
  probes included) and the bytes; L2 is unchanged, so pairing and encryption are end to end. Text messages: from the
  host first `{"udp_port", "name"}` (the port to give in `session.ok`) and `{"t": "connected"}` when a new control
  connection starts; from the page `{"id"}`, its receiver id. Frames decode with WebCodecs. No Cinema (a page can't
  play another site's protected title).

### L5 Clock and sync
- `clock.ping {t1}` / `clock.pong {t1, t2, t3}` on the UDP socket about once a second; the receiver keeps the
  lowest-delay samples and reports `offset_us`, `rtt_us` and its estimate of drift (ppm).
  On the wire: `odpk`, then `P t1` or `Q t1 t2 t3` (i64 microseconds, big-endian) sealed on the media channel with
  the additional data `odp clock`, in the sender's media counter sequence (so media packets and pongs never share a
  counter).
- `sync.target {delay_us}` from the host: the end-to-end delay the group plays at.
- `sync.latency {video_us, audio_us, source: edid|measured|reported}` from the receiver: its own output latency.
- Calibration: `cal.chirp {at_us, signal: "odp-chirp-1", gain}` asks a receiver to play a known 50 ms
  logarithmic sweep at a clock time; the device with the microphone reports `cal.result {receiver, arrival_us,
  level_db}`. The host computes each receiver's latency and proposes rooms (similar levels).
- `sync.output {device, kind: hdmi|speaker|bluetooth|airplay|headphones, reported_us}` from a receiver whenever its audio
  output changes; a host discards that receiver's measured latency on a change of `device`.
- `sync.offset {us}` from the host: a manual picture/sound offset for receivers that can't be measured.
- `sync.trim {us}` from the receiver (ODP 1.5, optional): the person at it set its sound that much later (below zero:
  earlier) by hand, on top of `sync.offset`; sent when it is set and at the start of a session where it isn't 0. The
  receiver applies it itself. A host that listens to the room takes it off what it hears from that receiver, so its
  own corrections don't undo it.
- Receivers resample audio by up to ±0.1 % to follow the host clock; video frames are presented on time and dropped or
  repeated only when more than half a frame off.

### L6 Input (receiver → host)
- Keyboard: USB HID usage codes (page 0x07) with modifiers, not platform key codes. Key down/up go on L1 (reliable,
  ordered) so a key is never stuck.
- Pointer: absolute position normalised to the receiver's screen (0..65535 each axis), buttons, wheel (1/120 notches),
  on UDP with a sequence filter. Each pointer or touch datagram is the event sealed on the input channel with the
  additional data `odp input`, sent from the receiver's media socket to the address the media comes from.
- Touch: contacts `{id, x, y, pressure?, state: down|move|up}`, up to `max_contacts`, on UDP; a lost `up` is repaired
  by the receiver resending the full contact set every 100 ms while any contact is down.
- Pen: `{x, y, pressure, flags: in_range|tip|barrel|eraser}` (datagram kind 3: `x(2) y(2) pressure(2) flags(1)`, pressure
  0..65535), on UDP, resent every 100 ms while the tip is down. A receiver says it can send one with `caps.pen: true`.
- Game controllers (1.1): datagram kind 4, `pad(1) buttons(2) lt(1) rt(1) lx(2) ly(2) rx(2) ry(2)` (big-endian): which
  controller (0..3), the buttons (bits: A 1, B 2, X 4, Y 8, left shoulder 16, right shoulder 32, view 64, menu 128,
  left stick 256, right stick 512, up 1024, down 2048, left 4096, right 8192, guide 16384; A is the bottom face
  button), triggers 0..255, sticks -32768..32767 with up positive. The whole state goes on each change and every
  100 ms while it isn't at rest; at rest three times. A receiver says how many it sends with `caps.controllers`. The
  host shows them to its programs as game controllers of its own (Omninput: a virtual controller per pad). A host
  that does says so after `session.ok` with `input.controllers {on: true}` (and `false` when it stops), sent only to
  receivers with `caps.controllers` above 0 (a 1.0 receiver would take an unknown message as an error); until then a
  receiver sends its controller as keys (a remote), so the same button never arrives twice.
- The host maps these onto its own input pipeline (Omninput: the existing injectors; touch becomes pointer input where
  the OS has no touch injection).

### L7 Cinema (co-playback signalling)
- `cinema.open {service, url, title?, position_ms, rate, state: playing|paused, at_us}`: the receiver opens the URL in its
  DRM-capable view, seeks and starts at the clock time.
- `cinema.control {state, position_ms, rate, at_us}`: play, pause, seek, rate, all scheduled on the shared clock.
- `cinema.status {position_ms, at_us, state, error?}` from each receiver once a second and on change; errors include
  `signin_required`, `stream_limit`, `unavailable`, `drm_unsupported`.
- `cinema.close`: return to the previous mode.
- Sign-in stays on the receiver; **no message carries credentials, cookies or tokens of a third-party service.**

## Conformance (for community receivers)
- A receiver is **ODP 0.1 Basic** if it does L0–L4 with H.264 and L5 clock pings; **Synced** if it adds L5 latency
  reports and calibration; **Interactive** if it adds L6; **Cinema** if it adds L7; **Rooms** (1.1) if it answers an
  owner's `room.watch`; **Inputs** (1.2) if it takes `monitor.inputs` and sends `monitor.switch` (and, 1.3, takes `monitor.switched`).
- The reference receiver (`receiver/`) and a conformance host (`conformance/`, `odp-check`: a test stream, a
  wrong PIN, a lost frame, a replayed packet, clock pings, delay reports, keys, Cinema, `room.*` and `monitor.*`) are
  in the repository.

## What runs today (2026-11-26)
- Hosts: Omninput on Windows (desktop capture with the pointer drawn in, H.264 on the graphics card or in software),
  macOS (ScreenCaptureKit and VideoToolbox) and Linux (GStreamer: the desktop's screen-cast portal on Wayland or the
  X11 screen; x264, VA-API, OpenH264 or V4L2), one encoder for every receiver of a mirror, each with its own session;
  `session.start {mode: extend, w, h}` gives the receiver a display of its own made for it (a Mac's virtual display,
  Wayland's virtual monitor), with its own encoder. Cinema's `cinema.*` from a browser extension that notices
  protected video.
- Sound inside ODP: L4 `stream 1`, 48 kHz stereo, 10 ms frames, as 16-bit PCM or, when the receiver lists `opus` in
  `caps.audio_codecs` and `session.start.audio_codec` says so, Opus (low-delay mode, in-band FEC: a lost frame is rebuilt
  from the next packet or concealed; frames stamped 2.5 ms early for the decoder's lookahead), each frame's
  `pts_us` the moment it should be heard on the shared clock; receivers play every sample at its time, correcting by
  up to 0.2 % in speed and easing larger steps out over several frames (each frame cross-faded with itself shifted).
  While no sound plays, the group's `sync.target` is 0 (each picture shown as soon as it is decoded).
- Tuning (the host's microphone): the host plays a few short sweeps through each receiver in turn, times where each
  is heard, and sends each receiver `sync.offset {us}` (how much later to play) so every screen is heard together.
  This takes the place of `cal.chirp` for receivers that can't take part themselves; hosts keep the offsets per
  receiver.
- Receivers, all checked with `odp-check`:
  - Omninput on Windows, macOS and Linux desktops and kiosks: Basic, Synced, Interactive and Cinema (the title in
    Edge or Chrome, steered over the DevTools protocol). Kiosks also take `device.rename`.
  - The reference receiver (`receiver/`), and the TV apps built on it: Android TV / Google TV (checked on a
    Chromecast with Google TV and a phone: Basic, Synced, Interactive, Cinema through the service app's media
    session) and Apple TV (checked on an Apple TV HD: Basic, Synced, Cinema).
  - Discovery: the TV apps advertise `_odp-receiver._tcp`, under a name of their own for each start (Android keeps an
    old registration for a while); Omninput hosts browse for it and follow a paired receiver to a new address by
    its fingerprint (`fp` in the TXT record).
- Also running: `sync.output` from the TV apps (the host tunes again when a screen's sound moves to a soundbar,
  Bluetooth or AirPlay); several hosts at once in every receiver (split screens); meeting rooms (a receiver that
  keeps a PIN open and forgets each host when it leaves); touch from Windows screens, kiosk touch screens and the
  tablet and phone apps, and pen (kind 3) from Windows screens, kiosk pen tablets, Android styluses and Apple Pencil.
- Not yet: `cal.chirp` in receivers (hosts tune instead, above), FEC. The web profile is a protocol option; Omninput itself doesn't ship a
  browser receiver. NACK: the reference receiver asks for lost packets (`media.nack`, gaps of up to 64 in the
  sequence) and `odp-check` checks it.

## 1.1 (2026-11-27)
- Game controllers (L6, kind 4, `caps.controllers`, `input.controllers`). `hello` lists `odp/1.1` first; a 1.0
  side ignores kind 4.
- Moderating who shows (L3): a receiver with `caps.room` accepts `room.watch {on}` from an **owner** (a host paired
  with it outside meeting-room mode; guests who joined with a meeting room's code are not owners) and then sends it
  `room.presenters {list: [{slot, name}]}` at once and whenever someone starts or stops showing; `room.end {slot}` from
  an owner ends that presenter's link, as the screen's own controls do. A host may hold a link that shows nothing,
  only to watch. Hosts send `room.*` only to receivers with `caps.room` (a 1.0 receiver would take an unknown message
  as an error); receivers send `room.presenters` only to owners who asked.
- ODP 1.5, combining: a receiver sends `screen.showing {list: [{slot, name, id}]}` to every host that speaks 1.5, at once
  and whenever someone starts or stops showing (`id`: the host's hello id). With `caps.streams` (pictures the screen
  plays at once) the computers showing agree, each on its own, whether one of them combines the pictures into one
  stream for the screen, and which (Omninput: docs/COMBINING.md). Hosts that don't speak 1.5 never receive it.
- ODP 1.5, power schedules: a receiver that can turn its picture on and off by itself (a kiosk's TV over HDMI-CEC) says
  `caps.power`; an owner may then send it `screen.power {days, on, off}`: on at `on` and off at `off` ("HH:MM", the
  screen's local time; a period ending earlier than it starts runs past midnight) on those `days` (1 Monday … 7
  Sunday), off all day on the others; no days clears it. The screen keeps the last one. A cast still turns the picture
  on outside those hours, and it goes off again once nothing is shown. Receivers take it only from owners;
  `odp::control::power_wanted` judges a schedule.
- ODP 1.5, from this version on: a control message of a type the receiving side doesn't know is passed over, not an
  error. New optional message types can then be added within 1.5 without a new version; sides before 1.5 still only
  receive types their version lists.

## 1.2 (2026-11-27)
- Switching the monitor from the screen (L3): a receiver that sits on one input of a monitor or TV (a games console's
  screen app) says `caps.inputs`; an owner on the same monitor then sends it `monitor.inputs {list: [{id, name}]}`
  (the monitor's other inputs: its computers and anything else named there) when the link starts and whenever the list
  changes, and the receiver may send one owner `monitor.switch {id}`, which switches the monitor to that input (to a
  computer, its keyboard and mouse go there too). The `id` is the host's own and opaque to the receiver. A host may
  hold a link that shows nothing for this. Hosts send `monitor.inputs` only to receivers with `caps.inputs`; receivers
  take it only from owners. `hello` lists `odp/1.2` first.

## 1.3 (2026-11-28)
- The answer to switching (L3): once an owner has acted on `monitor.switch`, it sends that receiver
  `monitor.switched {id, ok, text}`: `ok` when the monitor switched, or the computers that can switch it were asked;
  otherwise `text` says why not in plain words (no licence, the input isn't known, the computer is off), which the
  screen shows. Hosts send it only to receivers whose `hello` lists `odp/1.3`. `hello` lists `odp/1.3` first.

## 1.4 (2026-11-28): Connect-out
- For screens whose apps can only make outgoing connections (TV web apps on LG webOS and Hisense VIDAA: no listening
  sockets, no UDP, no mDNS). The host listens for them on a WebSocket port (54334 when free) and announces it as
  `_odp-host._tcp` (TXT `v=1.4`, `id`, `name`). The screen finds hosts by that announcement where it can browse, by
  trying its own network's addresses on that port where it can't, or by an address typed on the screen.
- **Lobby:** the screen keeps `ws://<host>:<port>/odp-out` open and says first `{"t":"screen","id","name","fp","pin"}`
  (as its announcement would; again after a rename). The host answers `{"t":"host","name"}`. Pings keep it; 30 s of
  silence ends it. While the lobby is open the host lists the screen as found on the network.
- **Dial:** when the host wants a control connection (pairing, a cast, watching who shows), it sends `{"t":"dial","n"}`
  on the lobby and the screen opens `/odp-out/dial/<n>` within 10 s. That WebSocket carries the web profile (L4, "Web
  profile") for that one connection: first a text `{"udp_port"}` from the host, then binary messages of one channel
  byte (0: L1 control bytes; 1: one L4 datagram) and the bytes. Each dial is a fresh L1 connection (`hello` first), so
  a screen runs one receiver per dial, sharing its PIN and paired hosts; L2 is end to end as always.
- `odp-out` (this repository) is a host's side: each screen that connects out appears to the host as an ordinary screen
  on a loopback address, so nothing else in a host changes.

## Settled for 1.0, and later
- Opus (2026-11-26): `caps.audio_codecs`, `session.start.audio_codec`; PCM stays for receivers that don't list it.
- Multichannel audio and HDR metadata (2026-11-27): a later 1.x. They are optional additions (a channel layout in
  `caps.audio`, colour metadata in `session.start`), which is what a minor version is for; 1.0 is stereo and SDR.
