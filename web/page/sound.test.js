// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The sound stays at its time through a correction, small or large, with no gap or overlap: node sound.test.js
"use strict";
const fs = require("fs"), path = require("path"), assert = require("assert");
let t = 0; // seconds
const played = [];
global.AudioContext = class {
  constructor() { this.state = "running"; this.destination = {}; }
  get currentTime() { return Math.floor(t * 48000 / 128) * 128 / 48000; }
  createBuffer(c, n) { const d = [new Float32Array(n), new Float32Array(n)]; return { getChannelData: (i) => d[i], length: n }; }
  createBufferSource() { const s = { connect() {}, start(when) { played.push({ when, n: s.buffer.length }); } }; return s; }
};
Date.now = () => Math.floor(1e12 + t * 1000);
const Sound = new Function(fs.readFileSync(path.join(__dirname, "sound.js"), "utf8") + "; return Sound;")();
Sound.start();
// When the frame captured at c plays: c + 200 ms, held back 30 ms more from 5 s, 12 ms more from 12 s, 8 ms less from
// 19 s; frames arrive 10-40 ms after capture.
const shift = (c) => (c < 5 ? 0 : c < 12 ? 30 : c < 19 ? 42 : 34);
const at = [];
for (let k = 0; k < 2600; k++) {
  const c = k * 0.01;
  t = c + 0.01 + 0.03 * Math.abs(Math.sin(k * 12.9898));
  const before = played.length;
  Sound.push(new Uint8Array(1920), 1e12 + c * 1000 + 200 + shift(c));
  if (played.length > before) at.push([c, played[before].when * 1000 - (c * 1000 + 200 + shift(c))]);
}
for (let i = 1; i < played.length; i++) assert(Math.abs(played[i].when - played[i - 1].when - played[i - 1].n / 48000) < 1e-6, `a gap or overlap at ${i}`);
for (const [from, to] of [[2, 5], [9, 12], [16, 19], [23, 26]]) {
  const off = at.filter(([c]) => c >= from && c < to).map((x) => x[1]).sort((a, b) => a - b);
  const mid = off[off.length >> 1];
  console.log(`${from}-${to} s: ${mid.toFixed(1)} ms from its time`);
  assert(Math.abs(mid) < 3.5, `${from}-${to} s: ${mid} ms off`);
}
console.log("sound ok");
