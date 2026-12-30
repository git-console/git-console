// Records the films of films.js from the studio page, frame by frame,
// and encodes them. See README.md in this folder.
//
//   node record.mjs --takes                  record the takes (cargo test)
//   node record.mjs --serve                  watch the studio live
//   node record.mjs hero next --gif          GIFs for the README
//   node record.mjs film --mp4 --mode dark   the launch film
//   node record.mjs follow --stills          one picture per beat, on one
//                                            sheet: a look in seconds
//   node record.mjs preview --png            the social preview
//   --publish copies the GIFs and the picture to media/.
//
// Needs Google Chrome (or CHROME=<path>), ffmpeg and gifski.

import { createServer } from "node:http";
import { readFile, mkdir, rm, copyFile, readdir } from "node:fs/promises";
import { execFileSync, spawnSync } from "node:child_process";
import { extname, join, normalize, dirname, sep } from "node:path";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

const HERE = dirname(fileURLToPath(import.meta.url));
const OUT = join(HERE, "out");

const VALUE_FLAGS = ["mode", "fps", "port", "extra", "quality", "scale"];
const args = process.argv.slice(2);
const flag = (name) => args.includes(`--${name}`);
const value = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : fallback;
};
const films = args.filter((a, i) => !a.startsWith("--") && !(i > 0 && VALUE_FLAGS.includes(args[i - 1].slice(2))));

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".json": "application/json", ".png": "image/png", ".gif": "image/gif", ".mp4": "video/mp4", ".woff2": "font/woff2" };

// A static server for this folder, on loopback only.
function serve(port) {
  const server = createServer(async (req, res) => {
    let file;
    try {
      file = join(HERE, normalize(decodeURIComponent(new URL(req.url, "http://x").pathname)));
    } catch {
      res.writeHead(400).end();
      return;
    }
    if (file.endsWith(sep)) file += "index.html";
    if (!file.startsWith(HERE + sep)) {
      res.writeHead(403).end();
      return;
    }
    try {
      const body = await readFile(file);
      res.writeHead(200, { "content-type": TYPES[extname(file)] || "application/octet-stream" }).end(body);
    } catch {
      res.writeHead(404).end();
    }
  });
  return new Promise((ok) => server.listen(port, "127.0.0.1", () => ok(server)));
}

function run(cmd, argv, env) {
  const r = spawnSync(cmd, argv, { stdio: ["ignore", "inherit", "inherit"], env: { ...process.env, ...env } });
  if (r.status !== 0) throw new Error(`${cmd} failed (${r.status})`);
}

async function record(page, base, film, mode, fps, extra) {
  const url = `${base}/studio/index.html?film=${film}&mode=${mode}${extra ? "&" + extra : ""}`;
  await page.goto(url);
  await page.waitForFunction(() => window.studio && (window.studio.ready || window.studio.error), null, { timeout: 30000 });
  const info = await page.evaluate(() => (window.studio.error ? { error: window.studio.error } : { total: window.studio.total, size: window.studio.size, poster: window.studio.poster, stills: window.studio.stills }));
  if (info.error) throw new Error(info.error);
  await page.setViewportSize({ width: info.size.w, height: info.size.h });
  // Let Chrome draw at the new size: the first picture after a resize
  // was once a tiled frame. Take one picture and drop it.
  await page.evaluate(() => new Promise((ok) => requestAnimationFrame(() => requestAnimationFrame(ok))));
  await page.screenshot({ clip: { x: 0, y: 0, width: info.size.w, height: info.size.h } });
  const tag = `${film}-${mode}${extra ? "-" + extra.replace(/[^a-z0-9]+/gi, "") : ""}`;
  const dir = join(OUT, "frames", tag);
  await rm(dir, { recursive: true, force: true });
  await mkdir(dir, { recursive: true });
  if (flag("png")) {
    const out = join(OUT, "media", `${film}.png`);
    await page.evaluate(() => window.studio.renderAt(0.5));
    await page.screenshot({ path: out, clip: { x: 0, y: 0, width: info.size.w, height: info.size.h } });
    if (flag("publish")) await copyFile(out, join(HERE, "media", `${film}.png`));
    console.log(`${film}: ${out}`);
    return null;
  }
  if (flag("stills")) {
    for (const [i, t] of info.stills.entries()) {
      await page.evaluate((t) => window.studio.renderAt(t), t);
      await page.screenshot({ path: join(dir, `${String(i).padStart(5, "0")}.png`), clip: { x: 0, y: 0, width: info.size.w, height: info.size.h } });
    }
    await mkdir(join(OUT, "media"), { recursive: true });
    const sheet = join(OUT, "media", `${tag}-sheet.png`);
    run("ffmpeg", ["-y", "-loglevel", "error", "-framerate", "1", "-i", join(dir, "%05d.png"), "-vf", `scale=960:-1,tile=2x${Math.ceil(info.stills.length / 2)}:padding=12`, "-frames:v", "1", "-update", "1", sheet]);
    console.log(`${tag}: ${info.stills.length} beats, ${info.total.toFixed(1)} s, ${sheet}`);
    return null;
  }
  const n = Math.round(info.total * fps);
  let last = null;
  let shots = 0;
  for (let i = 0; i < n; i++) {
    const key = await page.evaluate((t) => window.studio.renderAt(t), i / fps);
    const file = join(dir, `${String(i).padStart(5, "0")}.png`);
    if (key === last) {
      await copyFile(join(dir, `${String(i - 1).padStart(5, "0")}.png`), file);
    } else {
      await page.screenshot({ path: file, clip: { x: 0, y: 0, width: info.size.w, height: info.size.h } });
      shots++;
    }
    last = key;
  }
  console.log(`${tag}: ${n} frames (${shots} drawn), ${info.total.toFixed(1)} s`);
  return { dir, tag, width: info.size.w, first: Math.round(info.poster * fps) % n };
}

// Frames must never show a real account or repo. Every `owner/repo` is
// in the demo org, every `repo#N` names a repo of the demo world, no text
// holds a github.com path, and no text holds a name from NGT_DEMO_DENY
// (comma-separated, for example your login), this checkout's git user
// or the fixtures' viewer. Checks the takes and the words in films.js.
const ORG = "ochre-labs";

async function check() {
  const deny = ["torben", ...(process.env.NGT_DEMO_DENY || "").split(",")];
  for (const key of ["user.name", "user.email"]) {
    try {
      deny.push(execFileSync("git", ["config", key], { encoding: "utf8" }).trim().split("@")[0].replace(/^\d+\+/, ""));
    } catch {}
  }
  const names = deny.map((s) => s.trim().toLowerCase()).filter((s) => s.length >= 4);
  const dir = join(OUT, "takes");
  const files = await readdir(dir).catch(() => {
    throw new Error("no takes in out/takes: run `node record.mjs --takes` first");
  });
  await labels(files);
  const texts = [["films.js", await readFile(join(HERE, "films.js"), "utf8")]];
  for (const f of files.filter((f) => f.endsWith(".json"))) {
    const take = JSON.parse(await readFile(join(dir, f), "utf8"));
    texts.push([f, take.frames.flatMap((fr) => fr.rows.map((r) => r.map((x) => x[1]).join(""))).join("\n")]);
  }
  const world = await readFile(join(HERE, "..", "..", "crates", "core", "src", "demo", "world.rs"), "utf8");
  const list = world.match(/const REPOS: \[&str; \d+\] = \[([^\]]+)\]/);
  if (!list) throw new Error("no list REPOS in the demo world (crates/core/src/demo/world.rs)");
  const repos = new Set([...list[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]));
  const bad = [];
  for (const [f, text] of texts) {
    const low = text.toLowerCase();
    for (const d of names) if (low.includes(d)) bad.push(`${f}: "${d}"`);
    for (const m of text.matchAll(/github\.com\/[\w.-]+/gi)) bad.push(`${f}: ${m[0]}`);
    for (const m of text.matchAll(/\b([\w.-]+)\/([\w.-]+)(?=\s*#\d|@[0-9a-f]{7}|\s+[0-9a-f]{7}\b)/g)) if (m[1] !== ORG) bad.push(`${f}: ${m[0]}`);
    // A name cut at the end of a row is the start of a demo repo's name.
    for (const m of text.matchAll(new RegExp(`\\b${ORG}/([\\w-]+)`, "g"))) if (![...repos].some((r) => r.startsWith(m[1]))) bad.push(`${f}: ${m[0]}`);
    // A name cut at the start of a row is the end of a demo repo's name.
    for (const m of text.matchAll(/(?<![\w./-])([a-z][\w.-]*)#\d+/gi)) if (![...repos].some((r) => r.endsWith(m[1]))) bad.push(`${f}: ${m[0]}`);
  }
  if (bad.length) throw new Error(`takes show names that are not demo data:\n  ${[...new Set(bad)].slice(0, 20).join("\n  ")}`);
}

// Every frame label films.js names is in its take, so a changed take
// fails here, not halfway through a recording.
async function labels(files) {
  const sandbox = {};
  vm.runInNewContext(await readFile(join(HERE, "films.js"), "utf8") + "\nthis.FILMS = FILMS;", sandbox);
  const takes = {};
  for (const f of files.filter((f) => f.endsWith(".cendre-dark.json"))) {
    const take = JSON.parse(await readFile(join(OUT, "takes", f), "utf8"));
    takes[f.split(".")[0]] = new Set(take.frames.map((fr) => fr.label).filter(Boolean));
  }
  const missing = [];
  for (const [name, film] of Object.entries(sandbox.FILMS)) {
    for (const b of film.beats) {
      if (b.card || b.end || b.hand) continue;
      const take = b.take || film.take;
      for (const label of [b.at, b.from].filter(Boolean)) {
        if (!takes[take]) missing.push(`${name}: no take ${take}`);
        else if (!takes[take].has(label)) missing.push(`${name}: no frame ${label} in take ${take}`);
      }
    }
  }
  if (missing.length) throw new Error(`films.js names frames the takes do not have:\n  ${[...new Set(missing)].join("\n  ")}`);
}

async function main() {
  if (flag("takes")) {
    const root = join(HERE, "..", "..");
    run("cargo", ["test", "--manifest-path", join(root, "Cargo.toml"), "-p", "ngt-tui", "--test", "render", "--", "--ignored", "--exact", "shots::demo::demo"], { NGT_DEMO: join(OUT, "takes"), NGT_SHOTS_THEME: "cendre" });
    await check();
    console.log("takes: written and checked");
    return;
  }
  if (flag("serve")) {
    const port = Number(value("port", 5173));
    await serve(port);
    console.log(`studio: http://127.0.0.1:${port}/studio/index.html?film=hero&mode=dark&play`);
    return;
  }
  await check();
  const { chromium } = await import("playwright-core");
  const server = await serve(0);
  const base = `http://127.0.0.1:${server.address().port}`;
  const browser = await chromium.launch(process.env.CHROME ? { executablePath: process.env.CHROME } : { channel: "chrome" });
  // GIFs for the README draw at 1.5x: sharp text on high-density screens.
  const scale = Number(value("scale", flag("gif") ? 1.5 : 1));
  const page = await browser.newPage({ viewport: { width: 1920, height: 1080 }, deviceScaleFactor: scale });
  page.on("console", (m) => m.type() === "error" && console.error("page:", m.text()));
  // Dark only by default: the README shows one GIF per film (see
  // docs/demo/README.md). `--mode light` or `--mode dark,light` for more.
  const modes = value("mode", "dark").split(",");
  const fps = Number(value("fps", flag("gif") ? 15 : 30));
  const extra = value("extra", "");
  await mkdir(join(OUT, "media"), { recursive: true });
  try {
    for (const film of films.length ? films : ["hero"]) {
      for (const mode of modes) {
        const done = await record(page, base, film, mode, fps, extra);
        if (!done) continue;
        const { dir, tag, width, first } = done;
        const all = (await readdir(dir)).filter((f) => f.endsWith(".png")).sort().map((f) => join(dir, f));
        if (flag("gif")) {
          // A GIF loops, so it can start anywhere: at the film's poster.
          // gifski keeps the order given with --no-sort. Without --width
          // it shrinks the frames to about 800 px wide.
          const frames = [...all.slice(first), ...all.slice(0, first)];
          const out = join(OUT, "media", `${tag}.gif`);
          run("gifski", ["--no-sort", "--fps", String(fps), "--quality", value("quality", "92"), "--width", String(Math.round(width * scale)), "-o", out, ...frames]);
          if (flag("publish")) {
            await mkdir(join(HERE, "media"), { recursive: true });
            await copyFile(out, join(HERE, "media", `${tag}.gif`));
          }
        }
        if (flag("mp4")) {
          run("ffmpeg", ["-y", "-loglevel", "error", "-framerate", String(fps), "-i", join(dir, "%05d.png"), "-c:v", "libx264", "-preset", "slow", "-crf", "16", "-tune", "animation", "-pix_fmt", "yuv420p", "-movflags", "+faststart", join(OUT, "media", `${tag}.mp4`)]);
        }
      }
    }
  } finally {
    await browser.close();
    server.close();
  }
}

main().catch((e) => {
  console.error(e.message || e);
  process.exit(1);
});
