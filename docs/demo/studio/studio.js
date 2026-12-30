// The studio draws one film at a time t: a take's frame in a window on a
// backdrop, the keys pressed, and a caption. `window.studio.renderAt(t)`
// is all record.mjs needs. Open index.html?film=hero&mode=dark&play to
// watch a film live (serve this folder with `node record.mjs --serve`).

"use strict";

// Seconds per step on the way to a beat's frame.
const TYPE_STEP = 0.075;
const KEY_STEP = 0.34;
const FADE = 0.2;

// The camera: a beat's `focus` fills the screen after the whole view has
// shown for a moment. Going to another frame zooms out first. The text
// is drawn again at each scale, so it stays sharp.
const LOOK = 0.7;
const ZOOM_IN = 0.75;
const ZOOM_OUT = 0.3;
const MAX_ZOOM = 2.6;
// An area is { from, to, less, more, cols }: the rows from the first one
// that holds the text `from` to the next one that holds `to`, `less` rows
// before and `more` after, in the columns `cols` (searched there only). Words, not numbers: a
// view whose rows move keeps its close-up, and one that lost the words
// stops the recording. [row0, row1, col0, col1] works too.
// A beat's `spot` (an area, as `focus`) stays bright and the rest of the
// screen dims, once the camera is there. `close: true` opens a beat on
// its focus, with no look at the whole view first: for a view the film
// has shown before. A film's `view: { cols, rows, top }` gives its window
// one shape for every take: `rows` for a take `cols` wide, fewer for a
// narrower one, whose text is larger. The first `top` rows (a tall
// header) never show.
const DIM_IN = 0.45;
const DIM_OUT = 0.2;

// Colours around the frames, per theme and mode. The frames bring their
// own colours. Text on the backdrop has a contrast of 4.5:1 or more.
const LOOKS = {
  "cendre-dark": {
    backdrop: "radial-gradient(130% 100% at 12% 0%, #5c2f1d 0%, #2b1812 46%, #120d0b 100%)",
    dim: "rgba(18,13,11,.52)", bar: "#221a17", barText: "#a09384", barEdge: "rgba(255,255,255,.06)", winEdge: "rgba(255,240,230,.10)",
    cap: "#f1e4d6", muted: "#b3a493", accent: "#ef9d78",
    keyBg: "rgba(255,240,230,.07)", keyEdge: "rgba(255,240,230,.16)", keyText: "#f1e4d6",
    roles: { fg: "#e6d5c2", muted: "#a09384", faint: "#76695e", accent: "#ea9875", good: "#43b16a", alert: "#d7688d", warn: "#f4a21c" },
  },
  "cendre-light": {
    backdrop: "radial-gradient(130% 100% at 12% 0%, #f6d3bf 0%, #efe1d7 48%, #e3d4ca 100%)",
    dim: "rgba(250,244,241,.56)", bar: "#f1e7e1", barText: "#6c5d52", barEdge: "rgba(60,30,20,.08)", winEdge: "rgba(60,30,20,.14)",
    cap: "#2b201c", muted: "#625348", accent: "#8f3b12",
    keyBg: "rgba(255,255,255,.55)", keyEdge: "rgba(60,30,20,.18)", keyText: "#2b201c",
    roles: { fg: "#2b201c", muted: "#685b51", faint: "#908277", accent: "#9b4318", good: "#08723a", alert: "#ba2462", warn: "#8a5906" },
  },
};

// Canvas sizes. `pad` is the margin around the window, `band` the room
// under it for the caption and keys. Vertical keeps window, caption and
// keys in the middle of the part TikTok and Reels leave free (about
// 200 px at the top and 420 px at the bottom hold their buttons).
const FORMATS = {
  readme: { w: 1200, h: 760, pad: 34, band: 58, gap: 12, bar: 30, inner: 12, cap: 21, key: 15 },
  film: { w: 1920, h: 1080, pad: 40, band: 110, gap: 18, bar: 40, inner: 18, cap: 46, key: 28, card: 76, word: 128 },
  square: { w: 1080, h: 1080, pad: 44, band: 250, gap: 22, bar: 34, inner: 14, cap: 46, key: 26, stack: true, card: 74, word: 124 },
  vertical: { w: 1080, h: 1920, pad: 44, band: 520, gap: 30, bar: 34, inner: 14, cap: 58, key: 30, stack: true, card: 86, word: 138, top: 370 },
  // One picture: GitHub's social preview, which also shows where someone
  // posts the link. Words on the left, and a window that runs out of the
  // picture on the right. `font` is the size of its text.
  preview: { w: 1280, h: 640, pad: 64, bar: 36, inner: 16, cap: 30, word: 84, window: { x: 548, y: 84, font: 16.5 } },
};

const params = new URLSearchParams(location.search);
const FILM = params.get("film") || "hero";
const MODE = params.get("mode") || "dark";
const THEME = params.get("theme") || "cendre";
const TAKES_DIR = params.get("takes") || "../out/takes";
const NO_CAPTIONS = params.has("nocaptions");
const NO_KEYS = params.has("nokeys");

// The mark: a prompt, then the place a change is at. mark.svg is the same
// drawing on a dark square, for the organization's picture.
const MARK = `<svg class="mark" viewBox="105 119 295 274"><path d="M132 146 L242 256 L132 366" fill="none" stroke="currentColor" stroke-width="54" stroke-linecap="round" stroke-linejoin="round"/><circle cx="348" cy="256" r="52" fill="#4fc1b8"/></svg>`;

const looks = LOOKS[`${THEME}-${MODE}`];

function el(tag, cls, parent) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (parent) parent.appendChild(e);
  return e;
}

function esc(s) {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

// Arrows and symbols (U+2190 to U+23FF) that JetBrains Mono may lack
// (↻, ⋅) each get a cell of their own: a fallback font with another
// width would move the rest of the row.
function cells(text) {
  return esc(text).replace(/[\u2190-\u23ff]/g, (c) => `<span class="g">${c}</span>`);
}

function mix(a, b, t) {
  const p = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
  const [x, y] = [p(a), p(b)];
  return "#" + x.map((v, i) => Math.round(v + (y[i] - v) * t).toString(16).padStart(2, "0")).join("");
}

// ---- takes ----

// A take as the render test wrote it, made ready to draw: one HTML
// string per frame and one CSS class per look.
function prepare(raw) {
  const counts = new Map();
  for (const f of raw.frames)
    for (const row of f.rows)
      for (const [s, text] of row) {
        const bg = raw.styles[s][1];
        counts.set(bg, (counts.get(bg) || 0) + [...text].length);
      }
  const bg = [...counts.entries()].sort((a, b) => b[1] - a[1])[0][0];
  const id = `t${Object.keys(TAKES).length}`;
  const css = raw.styles
    .map(([fg, back, flags], n) => {
      const dim = flags & 2;
      const rules = [`color:${dim ? mix(fg, back, 0.42) : fg}`];
      if (back !== bg) rules.push(`background:${back}`);
      if (flags & 1) rules.push("font-weight:700");
      if (flags & 4) rules.push("font-style:italic");
      const lines = [flags & 8 && "underline", flags & 16 && "line-through"].filter(Boolean);
      if (lines.length) rules.push(`text-decoration:${lines.join(" ")}`);
      return `.${id} .s${n}{${rules.join(";")}}`;
    })
    .join("\n");
  const style = el("style", null, document.head);
  style.textContent = css;
  const frames = raw.frames.map((f) => ({
    ...f,
    text: f.rows.map((row) => row.map(([, text]) => text).join("")),
    html: f.rows.map((row) => row.map(([s, text]) => `<span class="s${s}">${cells(text)}</span>`).join("")).join("\n"),
  }));
  // The text colour most cells on the main background use.
  const fgs = new Map();
  for (const f of raw.frames)
    for (const row of f.rows)
      for (const [s, text] of row)
        if (raw.styles[s][1] === bg) fgs.set(raw.styles[s][0], (fgs.get(raw.styles[s][0]) || 0) + [...text].length);
  const fg = [...fgs.entries()].sort((a, b) => b[1] - a[1])[0][0];
  return { ...raw, id, bg, fg, frames };
}

const TAKES = {};

async function loadTake(name) {
  if (TAKES[name]) return TAKES[name];
  const res = await fetch(`${TAKES_DIR}/${name}.${THEME}-${MODE}.json`);
  if (!res.ok) throw new Error(`no take ${name} (${res.status})`);
  TAKES[name] = prepare(await res.json());
  return TAKES[name];
}

// A screen drawn by hand (the shell and agent scenes): lines of
// [role, text] in the theme's role colours.
function handTake(name, lines, cols, rows) {
  const r = looks.roles;
  const html = [];
  for (let i = 0; i < rows; i++) {
    const line = lines[i] || [];
    html.push(line.map(([role, text]) => `<span style="color:${r[role] || r.fg}">${esc(text)}</span>`).join(""));
  }
  const take = { id: `h_${name}`, hand: true, cols, rows, bg: TAKES_BG(), frames: [{ label: "start", kind: "key", keys: [], text: lines.map((l) => l.map(([, text]) => text).join("")), html: html.join("\n") }] };
  TAKES[`hand:${name}`] = take;
  return take;
}

function TAKES_BG() {
  const any = Object.values(TAKES).find((t) => !t.id.startsWith("h_"));
  return any ? any.bg : MODE === "dark" ? "#171311" : "#faf4f1";
}

// ---- the film as segments in time ----

function addKeys(tokens, frame) {
  for (const k of frame.keys) {
    const last = tokens[tokens.length - 1];
    if (frame.kind === "type" && last && last.word) last.text += k;
    else if (k === ":" || k === "/") tokens.push({ text: k, word: true });
    else if (last && !last.word && last.key === k) last.times = (last.times || 1) + 1;
    else tokens.push({ text: k, key: k, special: k.length > 1 || k === "⏎" });
  }
}

// An area of a beat as cells of the frame it stops on.
function area(a, take, idx) {
  if (!a || Array.isArray(a)) return a;
  const cols = a.cols || [0, take.cols];
  const rows = take.frames[idx].text.map((row) => [...row].slice(...cols).join(""));
  const find = (words, from) => {
    const i = rows.findIndex((row, n) => n >= from && row.includes(words));
    if (i < 0) throw new Error(`no row with "${words}" in the frame ${take.frames[idx].label}`);
    return i;
  };
  const first = find(a.from, 0);
  const last = a.to ? find(a.to, first) : first;
  return [Math.max(0, first - (a.less || 0)), Math.min(take.rows, last + 1 + (a.more || 0)), ...cols];
}

function compile(film) {
  const segs = [];
  let t = 0;
  let prev = null;
  for (const b of film.beats) {
    const start = t;
    if (b.card || b.end) {
      segs.push({ t0: t, t1: t + b.hold, kind: "card", beat: b, start });
      t += b.hold;
      prev = null;
      continue;
    }
    const take = b.hand ? TAKES[`hand:${b.hand}`] : TAKES[b.take || film.take];
    const idx = take.frames.findIndex((f) => f.label === b.at);
    if (idx < 0) throw new Error(`no frame ${b.at} in ${b.take || film.take}`);
    let from = prev && prev.take === take && prev.idx < idx ? prev.idx + 1 : idx;
    if (b.from) {
      from = take.frames.findIndex((f) => f.label === b.from) + 1;
      if (from === 0) throw new Error(`no frame ${b.from} in ${b.take || film.take}`);
    }
    b.focusAt = area(b.focus, take, idx);
    b.spotAt = area(b.spot, take, idx);
    const tokens = [];
    // A second beat on the same frame has no key of its own.
    const again = !b.from && prev && prev.take === take && prev.idx === idx;
    for (let i = from; i <= idx; i++) {
      const f = take.frames[i];
      if (!again) addKeys(tokens, f);
      const d = i === idx ? b.hold : b.step || (f.kind === "type" ? TYPE_STEP : KEY_STEP);
      segs.push({ t0: t, t1: t + d, kind: "frame", take, frame: i, tokens: tokens.map((x) => ({ ...x })), beat: b, start, final: i === idx });
      t += d;
    }
    prev = { take, idx };
  }
  for (const s of segs) s.end = segs.filter((x) => x.beat === s.beat).at(-1).t1;
  return { segs, total: t };
}

// ---- layout and drawing ----

const F = FORMATS[params.get("format") || (window.FILMS && FILMS[FILM] && FILMS[FILM].format) || "readme"];
const canvas = document.getElementById("canvas");
const dom = {};
let current = { take: null, frame: -1, layout: null };
let film = null;
let timeline = null;

function build() {
  canvas.style.width = F.w + "px";
  canvas.style.height = F.h + "px";
  const root = canvas.style;
  const vars = {
    "--cap": looks.cap, "--muted": looks.muted, "--accent": looks.accent,
    "--key-bg": looks.keyBg, "--key-edge": looks.keyEdge, "--key-text": looks.keyText,
    "--bar-bg": looks.bar, "--bar-text": looks.barText, "--bar-edge": looks.barEdge,
    "--win-edge": looks.winEdge, "--dim": looks.dim,
  };
  for (const [k, v] of Object.entries(vars)) root.setProperty(k, v);
  dom.backdrop = el("div", "backdrop", canvas);
  dom.backdrop.style.background = looks.backdrop;
  dom.win = el("div", "win", canvas);
  dom.bar = el("div", "bar", dom.win);
  dom.bar.innerHTML = `<span class="lights"><i style="background:#ff5f57"></i><i style="background:#febc2e"></i><i style="background:#28c840"></i></span><span class="title"></span>`;
  dom.screen = el("div", "screen", dom.win);
  // The view cuts at whole rows; the stage inside it moves and scales.
  dom.view = el("div", "view", dom.screen);
  dom.stage = el("div", "stage", dom.view);
  dom.pre = el("pre", null, dom.stage);
  dom.spot = el("div", "spot", dom.stage);
  dom.band = el("div", "band", canvas);
  dom.caption = el("div", "caption", dom.band);
  dom.keys = el("div", "keys", dom.band);
  const words = F.window && FILMS[FILM].words;
  if (words) {
    dom.band.style.display = "none";
    dom.words = el("div", "words", canvas);
    Object.assign(dom.words.style, { left: F.pad + "px", width: F.window.x - F.pad - 36 + "px" });
    dom.words.innerHTML = `${MARK}<div class="name" style="font-size:${F.word}px">Git Console</div>
      <div class="line" style="font-size:${F.cap}px">${words.line}</div>
      <div class="small" style="font-size:${F.cap * 0.68}px">${words.small}</div>`;
  }
  dom.card = el("div", "card", canvas);
  dom.card.style.background = looks.backdrop;
}

// The rows of a take that the window shows at once. A hand screen has no
// header, and shows whole.
function viewRows(take) {
  if (!film.view) return take.rows;
  return Math.min(take.rows - topRow(take), Math.round((take.cols * film.view.rows) / film.view.cols));
}

function topRow(take) {
  return film.view && !take.hand ? film.view.top : 0;
}

// The window of a picture has one place and size, whatever the take.
function layoutPicture(take) {
  const { x, y, font } = F.window;
  const line = Math.round(font * 1.3);
  Object.assign(dom.win.style, { left: x + "px", top: y + "px", width: F.w - x + 40 + "px", height: F.h - y + 40 + "px", background: take.bg });
  dom.bar.style.height = F.bar + "px";
  dom.bar.style.justifyContent = "flex-start";
  dom.bar.querySelector(".title").style.marginLeft = "86px";
  Object.assign(dom.screen.style, { padding: F.inner + "px", background: take.bg });
  dom.view.style.height = F.h - y + "px";
  current.cell = { w: CHAR_W * font, h: line };
  Object.assign(dom.pre.style, { fontSize: font + "px", lineHeight: line + "px", color: take.fg });
}

// Font size and window place for a take's size.
function layout(take) {
  dom.bar.querySelector(".title").textContent = "Git Console";
  if (F.window) return layoutPicture(take);
  const rows = viewRows(take);
  const key = `${take.cols}x${take.rows}`;
  if (current.layout === key) return;
  current.layout = key;
  const cw = CHAR_W, lh = 1.3;
  const top = F.top || F.pad;
  const availW = F.w - 2 * F.pad;
  const availH = F.h - top - F.pad - F.band - F.gap;
  let fs = Math.min((availW - 2 * F.inner) / (take.cols * cw), (availH - F.bar - 2 * F.inner) / (rows * lh));
  fs = Math.floor(fs * 4) / 4;
  const line = Math.round(fs * lh);
  const w = Math.ceil(take.cols * cw * fs + 2 * F.inner);
  const h = F.bar + rows * line + 2 * F.inner;
  const x = Math.round((F.w - w) / 2);
  const y = F.stack ? top : Math.round(top + (availH - h) / 2);
  Object.assign(dom.win.style, { left: x + "px", top: y + "px", width: w + "px", height: h + "px", background: take.bg });
  dom.bar.style.height = F.bar + "px";
  Object.assign(dom.screen.style, { padding: F.inner + "px", background: take.bg });
  dom.view.style.height = rows * line + "px";
  current.cell = { w: cw * fs, h: line };
  Object.assign(dom.pre.style, { fontSize: fs + "px", lineHeight: line + "px", color: take.fg });
  const bandTop = y + h + F.gap;
  if (F.stack) {
    Object.assign(dom.band.style, { left: x + "px", top: bandTop + 18 + "px", width: w + "px", height: F.band - 18 + "px", flexDirection: "column", alignItems: "flex-start", justifyContent: "flex-start", gap: "26px" });
    Object.assign(dom.caption.style, { fontSize: F.cap + "px", whiteSpace: "normal", lineHeight: 1.15 });
  } else {
    Object.assign(dom.band.style, { left: x + 2 + "px", top: bandTop + "px", width: w - 4 + "px", height: F.band + "px" });
    dom.caption.style.fontSize = F.cap + "px";
  }
}

// ---- camera ----

// The whole view of a take, from the first row the film shows.
function whole(take) {
  return { s: 1, x: 0, y: take ? topRow(take) / take.rows : 0 };
}

function ease(p) {
  p = Math.max(0, Math.min(1, p));
  return p < 0.5 ? 4 * p * p * p : 1 - Math.pow(-2 * p + 2, 3) / 2;
}

// The scale and place that show a beat's focus, in shares of the text's
// own size. It never shows a part outside the frame, and it shows whole
// rows: half a row at the edge reads as a fault.
function target(beat, take) {
  if (!beat || !beat.focusAt) return whole(take);
  const [r0, r1, c0, c1] = beat.focusAt;
  const view = viewRows(take);
  const fit = Math.max(1, Math.min(MAX_ZOOM, view / (r1 - r0), take.cols / (c1 - c0)));
  const rows = Math.ceil(view / fit - 1e-6);
  const s = view / rows;
  const clamp = (v, size, min) => Math.max(min, Math.min(1 - size, v));
  return {
    s,
    x: clamp((c0 + c1) / 2 / take.cols - 0.5 / s, 1 / s, 0),
    y: clamp(Math.floor((r0 + r1 - rows) / 2) / take.rows, rows / take.rows, topRow(take) / take.rows),
  };
}

function between(a, b, p) {
  const m = (u, v) => u + (v - u) * p;
  return { s: m(a.s, b.s), x: m(a.x, b.x), y: m(a.y, b.y) };
}

function camera(segs, i, t) {
  const seg = segs[i];
  if (seg.kind !== "frame") return whole(null);
  const WHOLE = whole(seg.take);
  const before = segs.slice(0, i).reverse().find((x) => x.beat !== seg.beat);
  // Another take is a cut: the camera does not carry over.
  const was = before && before.kind === "frame" && before.take === seg.take ? target(before.beat, before.take) : WHOLE;
  const last = segs.filter((x) => x.beat === seg.beat).at(-1);
  const goal = target(seg.beat, seg.take);
  // The same frame again (a second focus on it): straight from one to the other.
  const same = before && before.kind === "frame" && before.take === seg.take && before.frame === last.frame;
  if (same) return between(was, goal, ease((t - seg.start) / ZOOM_IN));
  if (seg.beat.close) {
    const cut = !before || before.kind !== "frame" || before.take !== seg.take;
    return cut ? goal : between(was, goal, ease((t - seg.start) / ZOOM_IN));
  }
  const out = between(was, WHOLE, ease((t - seg.start) / ZOOM_OUT));
  if (!seg.beat.focusAt || t < last.t0 + LOOK) return out;
  return between(WHOLE, goal, ease((t - last.t0 - LOOK) / ZOOM_IN));
}

// How bright the spot is at t: 0 is off.
function spotAt(segs, seg, t) {
  if (seg.kind !== "frame" || !seg.beat.spotAt) return 0;
  const last = segs.filter((x) => x.beat === seg.beat).at(-1);
  const wait = seg.beat.close ? 0.35 : seg.beat.focusAt ? LOOK + ZOOM_IN * 0.5 : LOOK;
  return Math.max(0, Math.min(1, (t - last.t0 - wait) / DIM_IN, (seg.end - t) / DIM_OUT));
}

function keysHtml(tokens) {
  const size = F.key;
  return tokens
    .map((k) => {
      const text = (k.text === " " ? "space" : k.text) + (k.times ? `×${k.times}` : "");
      const pad = `${Math.round(size * 0.32)}px ${Math.round(size * 0.55)}px`;
      return `<span class="cap${k.special ? " special" : ""}" style="font-size:${size}px;padding:${pad};min-width:${Math.round(size * 1.9)}px">${esc(text)}</span>`;
    })
    .join("");
}

function cardHtml(b) {
  if (b.end) {
    return `<div class="word" style="font-size:${F.word}px">${MARK}<div>Git Console</div></div>
      <div class="sub" style="font-size:${F.cap * 0.95}px">${b.sub || ""}</div>
      ${b.cmd ? `<div class="cmd" style="font-size:${F.cap * 0.8}px"><b>$</b> ${esc(b.cmd)}</div>` : ""}`;
  }
  return `<div class="big" style="font-size:${F.card}px">${b.card.join("<br>")}</div>`;
}

function renderAt(t) {
  const { segs, total } = timeline;
  t = Math.max(0, Math.min(total - 1e-6, t));
  const i = segs.findIndex((s) => t >= s.t0 && t < s.t1);
  const seg = segs[i === -1 ? segs.length - 1 : i];
  const b = seg.beat;

  // Cards fade over the window.
  let cardOp = 0;
  if (seg.kind === "card") {
    const first = i === 0, last = i === segs.length - 1;
    cardOp = Math.min(1, first ? 1 : (t - seg.t0) / 0.3, last ? 1 : (seg.t1 - t) / 0.3);
    if (dom.card.dataset.beat !== String(film.beats.indexOf(b))) {
      dom.card.dataset.beat = String(film.beats.indexOf(b));
      dom.card.innerHTML = cardHtml(b);
    }
  }
  dom.card.style.opacity = cardOp.toFixed(3);

  // The frame: the card's own, or the last one drawn before it.
  let fseg = seg;
  if (seg.kind === "card") {
    fseg = segs.slice(0, i).reverse().find((s) => s.kind === "frame") || segs.find((s) => s.kind === "frame");
  }
  if (fseg && (fseg.take !== current.take || fseg.frame !== current.frame)) {
    layout(fseg.take);
    dom.pre.className = fseg.take.id;
    dom.pre.innerHTML = fseg.take.frames[fseg.frame].html;
    current.take = fseg.take;
    current.frame = fseg.frame;
  }

  // The camera moves the text inside the window; the window stays. A
  // picture starts at the first cell of its focus, at the same size.
  const cam = F.window
    ? { s: 1, x: b.focusAt[2] / fseg.take.cols, y: b.focusAt[0] / fseg.take.rows }
    : camera(segs, i === -1 ? segs.length - 1 : i, t);
  const move = cam.s === 1 && !cam.x && !cam.y ? "none" : `scale(${cam.s.toFixed(4)}) translate(${(-cam.x * 100).toFixed(3)}%, ${(-cam.y * 100).toFixed(3)}%)`;
  if (dom.stage.style.transform !== move) dom.stage.style.transform = move;

  const spotOp = spotAt(segs, seg, t);
  if (spotOp > 0) {
    const [r0, r1, c0, c1] = b.spotAt;
    const { w, h } = current.cell;
    Object.assign(dom.spot.style, { left: (c0 - 0.6) * w + "px", top: r0 * h - 2 + "px", width: (c1 - c0 + 1.2) * w + "px", height: (r1 - r0) * h + 4 + "px" });
  }
  dom.spot.style.opacity = spotOp.toFixed(3);

  // Caption: from the start of the beat, kept across beats with the same words.
  let capOp = 0;
  let capText = "";
  if (seg.kind === "frame" && b.cap && !NO_CAPTIONS) {
    // Two spaces part a key from its words; HTML would fold them.
    capText = b.cap.replace(/ {2}/g, "&ensp;");
    const prevCap = segs.slice(0, i).reverse().find((s) => s.beat !== b);
    const nextCap = segs.slice(i + 1).find((s) => s.beat !== b);
    const inT = prevCap && prevCap.beat.cap === b.cap ? -1 : seg.start + 0.05;
    const outT = nextCap && nextCap.beat.cap === b.cap ? total + 1 : seg.end;
    capOp = t < inT ? 0 : Math.min(1, inT < 0 ? 1 : (t - inT) / FADE, (outT - t) / FADE);
  }
  if (dom.caption.dataset.text !== capText) {
    dom.caption.dataset.text = capText;
    dom.caption.innerHTML = capText;
  }
  dom.caption.style.opacity = Math.max(0, capOp).toFixed(3);

  // Keys: from the first key of the beat to its end.
  let keyOp = 0;
  let keys = "";
  if (seg.kind === "frame" && seg.tokens.length && !NO_KEYS) {
    keys = keysHtml(seg.tokens);
    keyOp = Math.min(1, (seg.end - t) / FADE);
  }
  if (dom.keys.dataset.html !== keys) {
    dom.keys.dataset.html = keys;
    dom.keys.innerHTML = keys;
  }
  dom.keys.style.opacity = Math.max(0, keyOp).toFixed(3);

  const q = (x) => Math.round(Math.max(0, x) * 24);
  return [fseg ? fseg.take.id : "", current.frame, move, spotOp ? b.spotAt.join() : "", q(spotOp), q(cardOp), cardOp ? dom.card.dataset.beat : "", q(capOp), capText, q(keyOp), keys].join("|");
}

// ---- start ----

let CHAR_W = 0.6;

async function start() {
  build();
  film = FILMS[FILM];
  if (!film) throw new Error(`no film ${FILM}`);
  const names = new Set(film.beats.filter((b) => !b.card && !b.end && !b.hand).map((b) => b.take || film.take));
  for (const n of names) await loadTake(n);
  for (const [name, h] of Object.entries(HANDS)) handTake(name, h.lines, h.cols, h.rows);
  // Without its fonts a film has wrong widths and no error: stop.
  for (const font of [`16px "JetBrains Mono"`, `700 16px "JetBrains Mono"`, `600 16px "Inter"`, `700 16px "Inter"`]) {
    const faces = await document.fonts.load(font);
    if (!faces.length) throw new Error(`font not loaded: ${font}`);
  }
  await document.fonts.ready;
  const probe = el("pre", null, dom.screen);
  probe.style.cssText = "position:absolute;visibility:hidden;margin:0;font-size:100px";
  probe.textContent = "M".repeat(50);
  CHAR_W = probe.getBoundingClientRect().width / 5000;
  probe.remove();
  timeline = compile(film);
  // Where a GIF starts its loop: inside the beat named by `poster`,
  // once its caption and keys show. People with reduced motion, and
  // anyone who skims, see this frame first.
  let poster = 0;
  if (film.poster) {
    const seg = timeline.segs.find((x) => x.final && x.beat.at === film.poster);
    if (!seg) throw new Error(`no poster beat ${film.poster} in ${FILM}`);
    poster = seg.t0 + 0.6;
  }
  window.studio = {
    total: timeline.total,
    poster,
    // One time per beat, with its close-up, spot and caption on the screen.
    stills: film.beats.map((b) => timeline.segs.filter((x) => x.beat === b).at(-1).t1 - 0.4),
    size: { w: F.w, h: F.h },
    renderAt,
    ready: true,
  };
  renderAt(0);
  if (params.has("play")) play();
}

function play() {
  const bar = document.getElementById("controls");
  bar.hidden = false;
  const range = bar.querySelector("input");
  const label = bar.querySelector("span");
  range.max = timeline.total;
  let t = 0, last = performance.now(), paused = false;
  bar.querySelector("button").onclick = () => (paused = !paused);
  range.oninput = () => (t = Number(range.value));
  const loop = (now) => {
    if (!paused) t = (t + (now - last) / 1000) % timeline.total;
    last = now;
    renderAt(t);
    range.value = t;
    label.textContent = `${t.toFixed(1)} / ${timeline.total.toFixed(1)} s`;
    requestAnimationFrame(loop);
  };
  requestAnimationFrame(loop);
}

start().catch((e) => {
  document.body.innerHTML = `<pre style="color:#f88;padding:20px">${esc(String(e.stack || e))}</pre>`;
  window.studio = { error: String(e) };
});
