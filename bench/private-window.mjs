// A private window leaves nothing on disk: not while it is open, not after closing, not after being killed.
// node bench/private-window.mjs <browsella binary>   (needs a display, PLAT=wayland for native Wayland; uses a throwaway home)
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { skipSetup } from './skip-setup.mjs';

const bin = process.argv[2], MEMORY = '/dev/shm', sleep = ms => new Promise(r => setTimeout(r, ms));
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'private-'));
const env = { ...process.env, HOME: home };
for (const [name, dir] of [['XDG_CONFIG_HOME', '.config'], ['XDG_CACHE_HOME', '.cache'], ['XDG_DATA_HOME', '.local/share'], ['TMPDIR', 'tmp']]) { env[name] = path.join(home, dir); fs.mkdirSync(env[name], { recursive: true }); }
const server = http.createServer((q, r) => { r.setHeader('content-type', 'text/html'); r.setHeader('cache-control', 'max-age=9999'); r.end(`<title>${q.url.slice(1)}</title>${q.url.slice(1)}`); }).listen(0, '127.0.0.1');
await new Promise(r => server.once('listening', r));
const site = `http://a.localhost:${server.address().port}/`;
let failed = 0; const check = (what, ok, detail = '') => { if (!ok) failed++; console.log(ok ? 'PASS' : 'FAIL', what, ok ? '' : detail); };
const files = dir => { try { return fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter(e => e.isFile()).map(e => path.join(e.parentPath, e.name)); } catch { return []; } };
const naming = (dir, word) => files(dir).filter(f => { try { return fs.readFileSync(f).includes(word); } catch { return false; } }).map(f => f.slice(dir.length));
const kept = pid => path.join(MEMORY, `browsella-private-${pid}`);

async function open(word) {
  const child = spawn(bin, [`--ozone-platform=${process.env.PLAT ?? 'x11'}`, '--password-store=basic', '--incognito', '--remote-debugging-port=0'], { detached: true, stdio: 'ignore', env });
  child.gone = new Promise(r => child.on('exit', r));
  let port; for (let i = 0; i < 80 && !port; i++) { await sleep(150); try { port = fs.readFileSync(path.join(kept(child.pid), 'DevToolsActivePort'), 'utf8').split('\n')[0]; } catch { } }
  if (!port) { try { process.kill(-child.pid, 'SIGKILL'); } catch { } throw new Error('the profile is not in memory, or the window did not start'); }
  await sleep(1500); await skipSetup(port); await sleep(400);
  const list = async () => (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const run = async (target, expression) => { const ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r); const answer = new Promise(r => ws.onmessage = m => { const d = JSON.parse(m.data); if (d.id === 1) r(d.result?.result?.value); }); ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true } })); const value = await Promise.race([answer, sleep(4000)]); ws.close(); return value; };
  child.tell = async command => run((await list()).find(t => t.url === 'browsella://chrome/'), `new Promise(r=>cefQuery({request:${JSON.stringify(JSON.stringify(command))},onSuccess:r,onFailure:(c,m)=>r(m)}))`);
  for (const tab of ['first', 'later']) {
    if (tab === 'later') { await child.tell({ type: 'newTab' }); await sleep(400); }
    await child.tell({ type: 'navigate', input: site + word + tab }); await sleep(1000);
    await run((await list()).find(t => t.url === site + word + tab), `localStorage.setItem('${tab}','${word}');document.cookie='c=${word};max-age=9999';caches.open('z').then(z=>z.put('/q',new Response('${word}'))).then(()=>1)`);
  }
  await sleep(2500);
  return child;
}

let child;
try {
  child = await open('umbrellaone');
  check('the window works from memory', naming(kept(child.pid), 'umbrellaone').length > 0);
  check('only its owner may look into it', (fs.statSync(kept(child.pid)).mode & 0o777) === 0o700);
  check('open: nothing about its pages on disk', !naming(home, 'umbrellaone').length, naming(home, 'umbrellaone').join(' '));
  const first = child.pid;
  child.tell({ type: 'closeWindow' }).catch(() => { }); await Promise.race([child.gone, sleep(8000)]); await sleep(500);
  check('closed: nothing on disk', !naming(home, 'umbrellaone').length, naming(home, 'umbrellaone').join(' '));
  check('closed: nothing in memory', !fs.existsSync(kept(first)), files(kept(first)).slice(0, 5).join(' '));
  child = await open('umbrellatwo');
  const second = child.pid; process.kill(-second, 'SIGKILL'); await child.gone; await sleep(500);
  const old = path.join(env.XDG_CACHE_HOME, 'browsella/private-999999999/Default'); fs.mkdirSync(old, { recursive: true }); // what older versions left
  child = await open('umbrellathree');
  check('killed: the next start clears it', !fs.existsSync(kept(second)));
  check("the next start clears an older version's leftovers", !fs.existsSync(old));
} catch (error) { failed++; console.log('FAIL', error.message); }
if (child?.exitCode === null && child.signalCode === null) { process.kill(-child.pid, 'SIGKILL'); await child.gone; await sleep(300); }
if (child) fs.rmSync(kept(child.pid), { recursive: true, force: true });
fs.rmSync(home, { recursive: true, force: true }); server.close(); server.closeAllConnections();
console.log(failed ? `${failed} failed` : 'all passed'); process.exit(failed ? 1 : 0);
