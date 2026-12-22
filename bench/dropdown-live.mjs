// SPDX-License-Identifier: GPL-3.0-or-later
// The page right below a short suggestions card must be the live page, not a picture or a blank box:
// node bench/dropdown-live.mjs <browsella binary>. Needs an X display (xvfb-run) and ffmpeg.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'; import http from 'node:http';
const bin = process.argv[2]; if (!bin) { console.log('usage: node bench/dropdown-live.mjs <browsella binary>'); process.exit(2); }
const sleep = ms => new Promise(r => setTimeout(r, ms));
const server = http.createServer((_, res) => { res.setHeader('content-type', 'text/html'); res.end('<title>Colour page</title><body style="margin:0;height:100vh;background:#f00">'); });
await new Promise(r => server.listen(0, '127.0.0.1', r));
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'browsella-dropdown-'));
for (const file of ['filter-lists-checked', 'password-manager-off']) fs.writeFileSync(path.join(profile, file), '');
const page = `http://localhost:${server.address().port}/`;
const child = spawn(bin, ['--ozone-platform=x11', '--password-store=basic', `--user-data-dir=${profile}`, '--remote-debugging-port=0', page, ...['a', 'b', 'c'].map(name => page.replace('localhost', `${name}.localhost`))], { stdio: 'ignore', detached: true });
let ok = false;
try {
  let debug;
  for (let i = 0; i < 80 && !debug; i++) { await sleep(250); try { debug = fs.readFileSync(path.join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0]; } catch {} }
  const call = async (prefix, method, params) => {
    const target = (await (await fetch(`http://127.0.0.1:${debug}/json/list`)).json()).find(t => t.url.startsWith(prefix)); if (!target) return undefined;
    const ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r);
    const out = await new Promise(r => { ws.onmessage = m => r(JSON.parse(m.data).result); ws.send(JSON.stringify({ id: 1, method, params })); });
    ws.close(); return out;
  };
  const run = async (prefix, expression) => (await call(prefix, 'Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }))?.result?.value;
  const UI = 'browsella://chrome', CARD = 'browsella://popover';
  await sleep(2500); await run(UI, "localStorage.setItem('setup-done','1');location.reload()"); await sleep(2500);
  const [x, y] = JSON.parse(await run(UI, "(r=>JSON.stringify([r.x+r.width*.6,r.y+r.height/2]))(document.querySelector('.address-field').getBoundingClientRect())"));
  for (const type of ['mousePressed', 'mouseReleased']) await call(UI, 'Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 });
  await call(UI, 'Input.insertText', { text: 'zebra' }); await sleep(1200);
  const read = async () => JSON.parse(await run(CARD, "JSON.stringify([document.querySelector('.omnibox-suggestions-card').getBoundingClientRect().height,document.querySelectorAll('.omnibox-suggestions-card .suggestion').length])"));
  await run(page, "document.body.style.background='#00f'"); await sleep(400);
  const [wx, wy] = JSON.parse(await run(UI, 'JSON.stringify([screenX,screenY])')), top = Math.round(wy + y + 40);
  // Straight down from the address bar: the card, then the live page.
  const look = async name => {
    const raw = execFileSync('ffmpeg', ['-loglevel', 'error', '-f', 'x11grab', '-video_size', '2x400', '-i', `${process.env.DISPLAY}+${Math.round(wx + x)},${top}`, '-frames:v', '1', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']);
    const live = row => raw[row * 6 + 2] > 200 && raw[row * 6] < 60;
    let covered = 0; while (covered < 400 && !live(covered)) covered++;
    const [card, rows] = await read(), clear = Math.abs(covered - card) < 20 && [...Array(400 - covered).keys()].every(i => live(covered + i));
    console.log(`${clear ? 'PASS' : 'FAIL'} ${name}: ${rows} rows, card ${Math.round(card)} px, page hidden for ${covered} px`);
    return clear ? rows : 0;
  };
  const one = await look('page below a short card is live');
  await run(UI, 'document.activeElement.select()'); await call(UI, 'Input.insertText', { text: '@tabs' }); await sleep(900);
  ok = await look('card grows with its rows') > one && one > 0;
} catch (error) { console.log('FAIL', error); }
try { process.kill(-child.pid); } catch {}
await sleep(500); fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5 }); server.close(); process.exit(ok ? 0 : 1);
