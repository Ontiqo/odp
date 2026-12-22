// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The cast's sound: 16-bit PCM, 48 kHz stereo, 10 ms a frame, each frame played at its time on the shared clock
// through Web Audio, in step with every other screen (Playout, the same as Omninput Screen's apps').
"use strict";

// Each frame is due at a time; the player knows when the next sample it gives would play. The difference is taken out
// by playing a touch faster or slower (at most 0.2%), a lasting one over 15 ms by cross-fading frames with themselves
// shifted (up to 5 ms a frame), never with a gap or a jump.
class Playout {
  constructor() {
    this.started = false;
    this.err = 0;
    this.rate = 0;
    this.frac = 0;
    this.prev = [0, 0];
    this.far = 0;
    this.ease = 0;
  }

  // One frame (`ch`: two Float32Arrays) that would play `e` microseconds late. { silence (samples), ch }, or null:
  // leave it out.
  frame(ch, e) {
    const n = ch[0].length, last = [ch[0][n - 1], ch[1][n - 1]];
    this.far = this.started && Math.abs(e) > 15000 ? this.far + 1 : 0;
    if (this.started && this.far >= 5) {
      this.far = 0;
      this.ease += e;
    }
    if (this.started && this.ease !== 0) {
      const step = Math.max(-5000, Math.min(5000, this.ease));
      this.ease = Math.abs(this.ease - step) < 21 ? 0 : this.ease - step;
      this.err = 0;
      this.prev = last;
      const s = Math.min(Math.floor(Math.abs(step) * 0.048), n - 1);
      return { silence: 0, ch: ch.map((x) => (step > 0 ? Playout.shorten(x, s) : Playout.lengthen(x, s))) };
    }
    if (!this.started) {
      if (e > 0) return null;
      this.started = true;
      this.err = this.rate = this.frac = this.far = 0;
      this.prev = last;
      return { silence: Math.floor(-e * 0.048), ch };
    }
    this.err += (Math.max(-15000, Math.min(15000, e)) - this.err) * 0.1;
    const s = this.err / 1e6, most = 0.002;
    if (Math.abs(this.rate + s / 2) < most) this.rate = Math.max(-most, Math.min(most, this.rate + s * 0.005));
    return { silence: 0, ch: this.resample(ch, 1 + Math.max(-most, Math.min(most, this.rate + s / 2)), last) };
  }

  static shorten(x, s) {
    const m = x.length - s, out = new Float32Array(m);
    for (let i = 0; i < m; i++) out[i] = x[i] * (1 - i / m) + x[i + s] * (i / m);
    return out;
  }

  static lengthen(x, s) {
    const n = x.length, out = new Float32Array(n + s);
    for (let i = 0; i < n + s; i++) {
      if (i < s) out[i] = x[i];
      else if (i < n) out[i] = x[i] * (1 - (i - s) / (n - s)) + x[i - s] * ((i - s) / (n - s));
      else out[i] = x[i - s];
    }
    return out;
  }

  resample(ch, speed, last) {
    const n = ch[0].length, out = [[], []];
    let pos = this.frac - 1;
    while (pos < n - 1) {
      const i = Math.floor(pos), t = pos - i;
      for (let c = 0; c < 2; c++) {
        const a = i < 0 ? this.prev[c] : ch[c][i];
        out[c].push(a + (ch[c][i + 1] - a) * t);
      }
      pos += speed;
    }
    this.frac = pos - (n - 1);
    this.prev = last;
    return out.map((o) => Float32Array.from(o));
  }
}

const Sound = (() => {
  let ctx = null, next = 0, playout = new Playout();
  return {
    /** Browsers allow sound only after a key press or a click, which calls this. */
    start() {
      if (!ctx) ctx = new AudioContext({ sampleRate: 48000 });
      if (ctx.state !== "running") ctx.resume();
    },
    push(pcm, playAtMs) {
      const a = ctx;
      if (!a || a.state !== "running") return;
      const n = pcm.length / 4;
      let ch = [new Float32Array(n), new Float32Array(n)];
      const dv = new DataView(pcm.buffer, pcm.byteOffset, pcm.length);
      for (let i = 0; i < n; i++) {
        ch[0][i] = dv.getInt16(i * 4, true) / 32768;
        ch[1][i] = dv.getInt16(i * 4 + 2, true) / 32768;
      }
      const now = a.currentTime;
      // Nothing waiting (the start, or the network stopped): a fresh start, on time.
      if (next < now + 0.002) {
        next = now + 0.005;
        playout = new Playout();
      }
      if (playAtMs > 0) {
        const due = now + (playAtMs - Date.now()) / 1000;
        const out = playout.frame(ch, (next - due) * 1e6);
        if (!out) return;
        next += out.silence / 48000;
        ch = out.ch;
      }
      const buf = a.createBuffer(2, ch[0].length, 48000);
      buf.getChannelData(0).set(ch[0]);
      buf.getChannelData(1).set(ch[1]);
      const src = a.createBufferSource();
      src.buffer = buf;
      src.connect(a.destination);
      src.start(next);
      next += ch[0].length / 48000;
    },
    stop() {
      next = 0;
      playout = new Playout();
    },
  };
})();
