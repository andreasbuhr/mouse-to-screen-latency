// Runs the finished page in Chrome, with an artificial film as the webcam.
//
//   cargo xtask build && node e2e/run.mjs [delay in ms] [seconds]
//
// First it takes a picture of the page. The film then shows this very page on
// its screen, together with a mouse and a cursor that is late by a known time.
// Needs Playwright (npm install playwright) and the output of the first line.

import { execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, "target", "e2e");
mkdirSync(out, { recursive: true });
const delay = Number(process.argv[2] ?? 80);
const seconds = Number(process.argv[3] ?? 24);
const viewport = { width: 1920, height: 950 };
const executablePath = process.env.CHROME || undefined;

const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
const requests = [];
const server = createServer((request, response) => {
  requests.push(request.url);
  const name = request.url === "/" ? "/index.html" : request.url;
  try {
    const body = readFileSync(join(root, "dist", name));
    response.writeHead(200, { "content-type": types[extname(name)] ?? "text/plain" });
    response.end(body);
  } catch {
    response.writeHead(404).end();
  }
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const url = `http://localhost:${server.address().port}/`;

const open = async (args) => {
  const browser = await chromium.launch({
    executablePath,
    args: ["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", ...args],
  });
  const page = await browser.newPage({ viewport });
  const problems = [];
  page.on("console", (m) => ["error", "warning"].includes(m.type()) && problems.push(m.text()));
  page.on("pageerror", (e) => problems.push(String(e)));
  await page.goto(url);
  return { browser, page, problems };
};

// 1. A picture of the page, and where things are on it.
let { browser, page } = await open([]);
await page.waitForTimeout(2500);
const layout = await page.evaluate(() => {
  const r = (id) => document.getElementById(id).getBoundingClientRect();
  const middle = (b) => [b.x + b.width / 2, b.y + b.height / 2];
  const [tl, tr, br, box] = ["marker-tl", "marker-tr", "marker-br", "box"].map(r);
  const cursor = Math.min(128, Math.max(48, Math.round(0.034 * innerWidth))) - 2;
  return [
    middle(tl)[0], middle(tr)[0], middle(tl)[1], middle(br)[1], tl.width,
    box.x, box.y, box.width, box.height, cursor,
  ];
});
await page.screenshot({ path: join(out, "page.png") });
await browser.close();
execFileSync("ffmpeg", ["-loglevel", "error", "-y", "-i", join(out, "page.png"), "-pix_fmt", "rgb24", join(out, "page.ppm")]);

// 2. The film.
const cargo = ["run", "--quiet", "--release", "--bin", "video", "--"];
execFileSync(
  "cargo",
  [...cargo, join(out, "film.y4m"), String(seconds), String(delay), join(out, "page.ppm"), layout.join(",")],
  { cwd: root, stdio: "inherit" },
);

// 3. The measurement.
let problems;
({ browser, page, problems } = await open([
  `--use-file-for-fake-video-capture=${join(out, "film.y4m")}`,
]));
const loaded = requests.length;
const text = (id) => page.textContent(`#${id}`);
const results = [];
for (let s = 0; s < seconds - 2; s++) {
  await page.waitForTimeout(1000);
  const fresh = (await page.getAttribute("#value", "class")) === "";
  if (fresh) results.push(parseInt(await text("value")));
  console.log(
    `${s + 1} s: ${(await text("value")).trim()} | ${await text("detail")} | ${await text("rate")} | ${await text("instruction")}`,
  );
  if (s === 12) await page.screenshot({ path: join(out, "measuring.png") });
}
writeFileSync(join(out, "results.json"), JSON.stringify(results));
await browser.close();
server.close();

const mean = results.reduce((a, b) => a + b, 0) / results.length;
const failures = [];
if (results.length < 5) failures.push("too few results");
if (!(Math.abs(mean - delay) < 3)) failures.push(`mean ${mean} instead of ${delay}`);
if (requests.length > loaded) failures.push(`requests after loading: ${requests.slice(loaded)}`);
if (problems.length) failures.push(`messages in the console: ${problems.join("; ")}`);
console.log(`true ${delay} ms, measured ${results.join(" ")}`);
console.log(failures.length ? `FAILED: ${failures.join(", ")}` : "OK");
process.exit(failures.length ? 1 : 0);
