// Films the highlights' scenes into `public/media/`:
//
//   npm run record              all of them
//   npm run record dock finder  some
//
// A Chromium without a window draws each frame in its own time, so the films are smooth however
// slow the computer is. It needs ffmpeg on the PATH, and Chromium: the one of Playwright, or
// another in CHROMIUM.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { globSync, mkdtempSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from 'vite';

const FPS = 60;
const SECONDS = 5;
const SHOWS = ['dock', 'spotlight', 'finder', 'menubar', 'switcher', 'calendar'];
const SIZES = [
  { suffix: '', width: 960, height: 518 },
  { suffix: '-tall', width: 360, height: 450 },
];
const SCALE = 2;
const AT_ONCE = 3;
const OUT = join(import.meta.dirname, '../public/media');

const chromium =
  process.env.CHROMIUM ??
  globSync('ms-playwright/chromium_headless_shell-*/*/*.exe', { cwd: process.env.LOCALAPPDATA })
    .filter((path) => path.includes('headless'))
    .map((path) => join(process.env.LOCALAPPDATA!, path))
    .at(-1);
if (!chromium) throw new Error('No Chromium: set CHROMIUM to its path');

const run = async (...args: string[]) => {
  const job = spawn('ffmpeg', ['-y', '-v', 'error', ...args], { stdio: ['ignore', 'inherit', 'inherit'] });
  const [code] = await once(job, 'exit');
  if (code) throw new Error(`ffmpeg ${args.join(' ')}`);
};

/** A connection to the browser's debugger. */
async function connect(url: string) {
  const socket = new WebSocket(url);
  await once(socket, 'open');
  const waiting = new Map<number, { done(value: any): void; fail(error: Error): void }>();
  let last = 0;
  socket.onmessage = ({ data }) => {
    const { id, result, error } = JSON.parse(String(data));
    const call = waiting.get(id);
    waiting.delete(id);
    if (error) call?.fail(new Error(error.message));
    else call?.done(result);
  };
  return (method: string, params: object = {}, sessionId?: string) =>
    new Promise<any>((done, fail) => {
      waiting.set(++last, { done, fail });
      socket.send(JSON.stringify({ id: last, method, params, sessionId }));
    });
}

const temp = mkdtempSync(join(tmpdir(), 'mako-record-'));
const server = await createServer({ server: { port: 5210, strictPort: false, hmr: false }, logLevel: 'error' });
await server.listen();
const origin = server.resolvedUrls!.local[0];
const browser = spawn(chromium, [
  '--remote-debugging-port=0',
  `--user-data-dir=${join(temp, 'profile')}`,
  '--use-angle=d3d11',
  '--enable-gpu',
  '--ignore-gpu-blocklist',
  '--force-color-profile=srgb',
  '--hide-scrollbars',
]);

async function film(call: Awaited<ReturnType<typeof connect>>, show: string, size: (typeof SIZES)[number]) {
  const name = show + size.suffix;
  const { targetId } = await call('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await call('Target.attachToTarget', { targetId, flatten: true });
  const page = (method: string, params?: object) => call(method, params, sessionId);
  const evaluate = async (expression: string) => {
    const { result, exceptionDetails } = await page('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(`${name}: ${exceptionDetails.exception?.description ?? exceptionDetails.text}`);
    return result.value;
  };
  const { width, height } = size;
  await page('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: SCALE, mobile: false });
  await page('Page.navigate', { url: `${origin}record/?show=${show}` });
  const limit = Date.now() + 30_000;
  while (!(await evaluate('"ready" in window').catch(() => false))) {
    if (Date.now() > limit) throw new Error(`${name} does not load`);
    await new Promise((done) => setTimeout(done, 100));
  }
  await evaluate('window.ready');

  const master = join(temp, `${name}.mkv`);
  const encoder = spawn('ffmpeg', ['-y', '-v', 'error', '-f', 'image2pipe', '-c:v', 'png', '-framerate', String(FPS), '-i', '-', '-c:v', 'libx264rgb', '-crf', '0', '-preset', 'ultrafast', master], { stdio: ['pipe', 'inherit', 'inherit'] });
  const ended = once(encoder, 'exit');
  for (let i = 0; i < FPS * SECONDS; i++) {
    await evaluate(`window.next(${1000 / FPS})`);
    const { data } = await page('Page.captureScreenshot', { format: 'png', optimizeForSpeed: true });
    if (!encoder.stdin.write(Buffer.from(data, 'base64'))) await once(encoder.stdin, 'drain');
  }
  encoder.stdin.end();
  await ended;
  await call('Target.closeTarget', { targetId });

  const color = ['-vf', 'scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int,format=yuv420p', '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-color_range', 'tv'];
  const vp9 = ['-i', master, ...color, '-c:v', 'libvpx-vp9', '-crf', '30', '-b:v', '0', '-row-mt', '1', '-g', '300', '-passlogfile', join(temp, name)];
  await run(...vp9, '-pass', '1', '-deadline', 'good', '-cpu-used', '4', '-f', 'null', '-');
  await run(...vp9, '-pass', '2', '-deadline', 'good', '-cpu-used', '1', join(OUT, `${name}.webm`));
  await run('-i', master, ...color, '-c:v', 'libx264', '-crf', '22', '-preset', 'slower', '-movflags', '+faststart', join(OUT, `${name}.mp4`));
  // The last moment, for while the film does not play.
  await run('-sseof', '-0.1', '-i', master, '-update', '1', '-c:v', 'libwebp', '-quality', '62', '-compression_level', '6', join(OUT, `${name}.webp`));
  rmSync(master);
  const kb = (type: string) => `${type} ${Math.round(statSync(join(OUT, `${name}.${type}`)).size / 1024)} KB`;
  console.log(name, ['webm', 'mp4', 'webp'].map(kb).join(', '));
}

try {
  let log = '';
  const url = await new Promise<string>((done, fail) => {
    browser.stderr.on('data', (text) => {
      log += text;
      const found = log.match(/ws:\/\/\S+/);
      if (found) done(found[0]);
    });
    browser.on('exit', () => fail(new Error(log)));
  });
  const call = await connect(url);
  const asked = process.argv.slice(2);
  const jobs = SHOWS.filter((show) => !asked.length || asked.includes(show)).flatMap((show) =>
    SIZES.map((size) => () => film(call, show, size)),
  );
  await Promise.all(
    Array.from({ length: AT_ONCE }, async () => {
      for (let job = jobs.shift(); job; job = jobs.shift()) await job();
    }),
  );
} finally {
  const gone = once(browser, 'exit');
  browser.kill();
  await gone;
  await server.close();
  // The browser's other processes hold their files for a moment longer.
  rmSync(temp, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
}
