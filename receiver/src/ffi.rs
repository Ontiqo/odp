// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The receiver through a C interface (Apple TV links it as a static library; anything with a C FFI can).
//!
//! Every event comes to one callback as a JSON object (`t` names it: `listening`, `pin`, `paired`, `started`, `frame`,
//! `stopped`, `renamed`, `cinema.open`, `cinema.control`, `cinema.close`, `problem`); a frame's encoded bytes come in
//! `data`/`len` (null and 0 otherwise). The strings and bytes are only valid during the call. `started`, `frame`,
//! `audio` and `stopped` carry their `slot`: each host showing here has its own (a split screen, one tile each).

use crate::{Config, Event, Receiver};
use odp::control::Caps;
use std::ffi::{c_char, c_void, CStr, CString};

/// `event` is a JSON object; `data`/`len` a frame's bytes.
pub type Callback = extern "C" fn(ctx: *mut c_void, event: *const c_char, data: *const u8, len: usize);

struct Ctx(*mut c_void);
// The screen app owns the context and says it may be used from the receiver's threads.
unsafe impl Send for Ctx {}
unsafe impl Sync for Ctx {}

/// An event as the JSON the callback gets.
pub fn event_json(e: &Event) -> serde_json::Value {
    use serde_json::json;
    match e {
        Event::Listening { port, fingerprint } => json!({"t": "listening", "port": port, "fingerprint": fingerprint}),
        Event::Pin(pin) => json!({"t": "pin", "pin": pin}),
        Event::Paired { host } => json!({"t": "paired", "host": host}),
        // region: {x, y, w, h}, each 0..65535 of the picture (a wall's screen), or absent.
        Event::Started { slot, host, codec, w, h, region } => json!({"t": "started", "slot": slot, "host": host, "codec": codec, "w": w, "h": h, "region": region}),
        Event::Frame { slot, show_at_us, captured_us, key, .. } => json!({"t": "frame", "slot": slot, "show_at_us": show_at_us, "captured_us": captured_us, "key": key}),
        Event::Audio { slot, play_at_us, .. } => json!({"t": "audio", "slot": slot, "play_at_us": play_at_us}),
        Event::Stopped { slot, host } => json!({"t": "stopped", "slot": slot, "host": host}),
        Event::Renamed { name } => json!({"t": "renamed", "name": name}),
        // The monitor's other inputs changed (ODP 1.2): `odp_receiver_monitor_inputs` has them.
        Event::Inputs => json!({"t": "inputs"}),
        Event::Switched { id, ok, text } => json!({"t": "switched", "id": id, "ok": ok, "text": text}),
        Event::Power { days, on, off } => json!({"t": "power", "days": days, "on": on, "off": off}),
        Event::CinemaOpen { service, url, position_ms, rate, playing, at_us } => {
            json!({"t": "cinema.open", "service": service, "url": url, "position_ms": position_ms, "rate": rate, "playing": playing, "at_us": at_us})
        }
        Event::CinemaControl { position_ms, rate, playing, at_us } => {
            json!({"t": "cinema.control", "position_ms": position_ms, "rate": rate, "playing": playing, "at_us": at_us})
        }
        Event::CinemaClose => json!({"t": "cinema.close"}),
        Event::Problem(text) => json!({"t": "problem", "text": text}),
    }
}

unsafe fn text(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
}

/// Starts a receiver. `dir`: where it keeps its key and paired hosts; `caps_json`: its `hello.caps` (may be null);
/// `kiosk`: nobody sits at it, so a paired host may rename it. Returns null on failure, after a `problem` event
/// that says why.
///
/// # Safety
/// The strings must be valid C strings (or null where allowed); `callback` is called from other threads with `ctx`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_start(dir: *const c_char, name: *const c_char, caps_json: *const c_char, kiosk: bool, callback: Callback, ctx: *mut c_void) -> *mut Receiver {
    let (Some(dir), Some(name)) = (text(dir), text(name)) else { return std::ptr::null_mut() };
    let caps: Caps = text(caps_json).and_then(|c| serde_json::from_str(&c).ok()).unwrap_or_default();
    let ctx = Ctx(ctx);
    let cfg = Config { dir: dir.into(), name, port: 0, caps, kiosk, bind: std::net::IpAddr::from([0, 0, 0, 0]) };
    let sink = move |e: Event| {
        let json = CString::new(event_json(&e).to_string()).unwrap_or_default();
        let (data, len) = match &e {
            Event::Frame { data, .. } | Event::Audio { data, .. } => (data.as_ptr(), data.len()),
            _ => (std::ptr::null(), 0),
        };
        let ctx = &ctx;
        callback(ctx.0, json.as_ptr(), data, len);
    };
    let sink = std::sync::Arc::new(sink);
    let tell = sink.clone();
    match Receiver::start(cfg, move |e| sink(e)) {
        Ok(r) => Box::into_raw(Box::new(r)),
        Err(e) => {
            tell(Event::Problem(e));
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_pairing(r: *const Receiver, open: bool) {
    if let Some(r) = r.as_ref() {
        r.pairing(open);
    }
}

/// The sound output changed (`Receiver::output`).
///
/// # Safety
/// `r` comes from `odp_receiver_start`; `device` and `kind` are UTF-8 C strings.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_output(r: *const Receiver, device: *const std::os::raw::c_char, kind: *const std::os::raw::c_char, reported_us: i64) {
    let text = |p: *const std::os::raw::c_char| if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() };
    if let Some(r) = r.as_ref() {
        r.output(&text(device), &text(kind), reported_us);
    }
}

/// A meeting room's screen, or not (`Receiver::set_room`).
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_room(r: *const Receiver, on: bool) {
    if let Some(r) = r.as_ref() {
        r.set_room(on);
    }
}

/// Names this screen on itself (`Receiver::rename`); empty goes back to the device's own name.
///
/// # Safety
/// `r` comes from `odp_receiver_start`; `name` is a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_rename(r: *const Receiver, name: *const c_char) {
    if let (Some(r), false) = (r.as_ref(), name.is_null()) {
        r.rename(&CStr::from_ptr(name).to_string_lossy());
    }
}

/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_key(r: *const Receiver, usage: u16, down: bool, modifiers: u8) {
    if let Some(r) = r.as_ref() {
        r.key(usage, down, modifiers);
    }
}

/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_pointer(r: *const Receiver, x: u16, y: u16, buttons: u8, wheel: i16) {
    if let Some(r) = r.as_ref() {
        r.pointer(x, y, buttons, wheel);
    }
}

/// A pen: where (0..65535), how hard (0..65535), its flags (1 in range, 2 tip, 4 barrel, 8 eraser).
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_pen(r: *const Receiver, x: u16, y: u16, pressure: u16, flags: u8) {
    if let Some(r) = r.as_ref() {
        r.pen(x, y, pressure, flags);
    }
}

/// Whether the focused host takes game controllers as controllers (send them with `odp_receiver_pad`, else as keys).
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_controllers_taken(r: *const Receiver) -> bool {
    r.as_ref().is_some_and(|r| r.controllers_taken())
}

/// A game controller's whole state (ODP 1.1): which (0..3), buttons (odp::input::pad bits), triggers 0..255,
/// sticks -32768..32767 with up positive. Call it with each new state; the library resends as the protocol asks.
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn odp_receiver_pad(r: *const Receiver, index: u8, buttons: u16, lt: u8, rt: u8, lx: i16, ly: i16, rx: i16, ry: i16) {
    if let Some(r) = r.as_ref() {
        r.pad(odp::input::Pad { index, buttons, lt, rt, lx, ly, rx, ry });
    }
}

/// Touch: `count` contacts as `ids`, `xs`, `ys` and `states` (0 down, 1 move, 2 up), each array `count` long.
///
/// # Safety
/// `r` comes from `odp_receiver_start`; the arrays hold `count` items.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_touch(r: *const Receiver, count: usize, ids: *const u8, xs: *const u16, ys: *const u16, states: *const u8) {
    use odp::input::{Contact, TouchState};
    let Some(r) = r.as_ref() else { return };
    if count == 0 || ids.is_null() || xs.is_null() || ys.is_null() || states.is_null() {
        return;
    }
    let (ids, xs, ys, states) = (std::slice::from_raw_parts(ids, count), std::slice::from_raw_parts(xs, count), std::slice::from_raw_parts(ys, count), std::slice::from_raw_parts(states, count));
    let contacts = (0..count.min(255))
        .map(|i| Contact { id: ids[i], x: xs[i], y: ys[i], state: match states[i] { 0 => TouchState::Down, 1 => TouchState::Move, _ => TouchState::Up } })
        .collect();
    r.touch(contacts);
}

/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_decoder_failed(r: *const Receiver, slot: u32) {
    if let Some(r) = r.as_ref() {
        r.decoder_failed(slot);
    }
}

/// Ends a host's link (`Receiver::end`).
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_end(r: *const Receiver, slot: u32) {
    if let Some(r) = r.as_ref() {
        r.end(slot);
    }
}

/// Which slot keys and the pointer go to (`Receiver::focus`).
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_focus(r: *const Receiver, slot: u32) {
    if let Some(r) = r.as_ref() {
        r.focus(slot);
    }
}

/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_latency(r: *const Receiver, slot: u32, video_us: i64) {
    if let Some(r) = r.as_ref() {
        r.latency(slot, video_us);
    }
}

/// When `slot`'s sound plays, for the screen's panel: `{later_ms, live, grouped, earliest_ms}` (`{}`: nothing shows in
/// it); free it with `odp_receiver_free_string`.
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_timing(r: *const Receiver, slot: u32) -> *mut c_char {
    let Some(r) = r.as_ref() else { return std::ptr::null_mut() };
    CString::new(timing_json(r, slot)).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

pub fn timing_json(r: &Receiver, slot: u32) -> String {
    let t = r.timing(slot).map(|t| serde_json::json!({"later_ms": t.choice.later_ms, "live": t.choice.live, "grouped": t.grouped, "earliest_ms": t.earliest_ms()}));
    t.unwrap_or_else(|| serde_json::json!({})).to_string()
}

/// Moves `slot`'s sound (`Receiver::set_later`); returns what it became.
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_set_later(r: *const Receiver, slot: u32, ms: i32) -> i32 {
    r.as_ref().map_or(0, |r| r.set_later(slot, ms as i64) as i32)
}

/// `slot` in step with other screens, or as soon as it comes (`Receiver::set_in_step`).
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_set_in_step(r: *const Receiver, slot: u32, on: bool) {
    if let Some(r) = r.as_ref() {
        r.set_in_step(slot, on);
    }
}

/// `error` may be null (playing or paused fine).
///
/// # Safety
/// `r` comes from `odp_receiver_start`; `error` is a C string or null.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_cinema_status(r: *const Receiver, position_ms: i64, playing: bool, error: *const c_char) {
    if let Some(r) = r.as_ref() {
        r.cinema_status(position_ms, playing, text(error));
    }
}

/// # Safety
/// `r` comes from `odp_receiver_start`; `id` is a C string.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_forget(r: *const Receiver, id: *const c_char) {
    if let (Some(r), Some(id)) = (r.as_ref(), text(id)) {
        r.forget(&id);
    }
}

/// The other inputs of the monitor this screen is on (ODP 1.2), as JSON `[{id, name}]`; free it with
/// `odp_receiver_free_string`.
///
/// # Safety
/// `r` from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_monitor_inputs(r: *const Receiver) -> *mut c_char {
    let Some(r) = r.as_ref() else { return std::ptr::null_mut() };
    let list: Vec<serde_json::Value> = r.monitor_inputs().into_iter().map(|(id, name)| serde_json::json!({"id": id, "name": name})).collect();
    CString::new(serde_json::Value::Array(list).to_string()).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

/// Asks the monitor to switch to input `id` (one from `odp_receiver_monitor_inputs`). False: no owner lists it.
///
/// # Safety
/// `r` from `odp_receiver_start`; `id` a valid C string.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_switch_input(r: *const Receiver, id: *const c_char) -> bool {
    match (r.as_ref(), text(id)) {
        (Some(r), Some(id)) => r.switch_input(&id),
        _ => false,
    }
}

/// `{port, fingerprint, name, hosts: [{id, name}]}`; free it with `odp_receiver_free_string`.
///
/// # Safety
/// `r` comes from `odp_receiver_start`.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_info(r: *const Receiver) -> *mut c_char {
    let Some(r) = r.as_ref() else { return std::ptr::null_mut() };
    let hosts: Vec<serde_json::Value> = r.hosts().into_iter().map(|(id, name)| serde_json::json!({"id": id, "name": name})).collect();
    let info = serde_json::json!({"port": r.port(), "fingerprint": r.fingerprint(), "name": r.name(), "hosts": hosts});
    CString::new(info.to_string()).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

/// # Safety
/// `s` comes from `odp_receiver_info` and is freed once.
#[no_mangle]
pub unsafe extern "C" fn odp_receiver_free_string(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}
