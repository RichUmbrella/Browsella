// SPDX-License-Identifier: GPL-3.0-or-later
// What a hostile page must not be able to do: node bench/hostile-page.mjs <browsella binary>
// Throwaway profile, *.localhost only. Needs an X display (xvfb-run). Exit code = failures.
import { spawn } from 'node:child_process';
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'; import http from 'node:http'; import { skipSetup } from './skip-setup.mjs';

const bin = process.argv[2];
if (!bin) { console.log('usage: node bench/hostile-page.mjs <browsella binary>'); process.exit(2); }
const sleep = ms => new Promise(r => setTimeout(r, ms));
const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x');
  if (url.pathname === '/hang') return; // never answers
  if (url.pathname === '/dl') { res.setHeader('content-disposition', `attachment; filename="${url.searchParams.get('n')}"`); res.setHeader('content-type', 'application/octet-stream'); return res.end('x'); }
  if (url.pathname === '/204') { res.statusCode = 204; return res.end(); }
  if (url.pathname === '/to') { res.statusCode = 302; res.setHeader('location', url.searchParams.get('u')); return res.end(); }
  res.setHeader('content-type', 'text/html'); res.end(`<title>${url.pathname}</title><body>hostile`);
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port, evil = `http://evil.localhost:${port}`, bank = `http://bank.localhost:${port}`;
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'browsella-hostile-')), home = path.join(profile, 'home');
fs.mkdirSync(path.join(home, 'Downloads'), { recursive: true }); fs.writeFileSync(path.join(home, 'secret.txt'), 'top secret');
for (const file of ['filter-lists-checked', 'password-manager-off']) fs.writeFileSync(path.join(profile, file), '');
const env = { ...process.env, HOME: home, XDG_CONFIG_HOME: path.join(home, '.config') }; 
const child = spawn(bin, ['--ozone-platform=x11', '--password-store=basic', `--user-data-dir=${profile}`, '--remote-debugging-port=0', `${evil}/first`, `${evil}/second`], { stdio: 'ignore', detached: true, env });
let failures = 0;
const check = (name, ok, detail = '') => { if (!ok) failures++; console.log(`${ok ? 'PASS' : 'FAIL'} ${name}${ok ? '' : '  ' + detail}`); };
try {
  let debug; for (let i = 0; i < 80 && !debug; i++) { await sleep(250); try { debug = fs.readFileSync(path.join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0]; } catch {} }
  await sleep(1500); await skipSetup(debug);
  const list = async () => (await (await fetch(`http://127.0.0.1:${debug}/json/list`)).json());
  const talk = async target => {
    const ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r); let n = 0; const waiting = new Map();
    ws.onmessage = m => { const d = JSON.parse(m.data); waiting.get(d.id)?.(d.result ?? d.error); };
    const send = (method, params = {}) => new Promise(r => { waiting.set(++n, r); ws.send(JSON.stringify({ id: n, method, params })); setTimeout(() => r(null), 3000); });
    return { send, run: async (expression, userGesture = true) => (await send('Runtime.evaluate', { expression, userGesture, returnByValue: true, awaitPromise: true }))?.result?.value };
  };
  const ui = await talk((await list()).find(t => t.url === 'browsella://chrome/'));
  const bar = () => ui.run(`[...document.querySelectorAll('input')].map(i=>i.value).find(v=>v)||''`);
  for (const where of ['second', 'first']) {
    const target = (await list()).find(t => t.url === `${evil}/${where}`), page = await talk(target);
    await page.send('Target.activateTarget', { targetId: target.id }); await page.send('Page.bringToFront');
    const home1 = async () => { await page.send('Page.navigate', { url: `${evil}/${where}` }); await sleep(350); };
    // The address bar reads the active tab: make this one it.
    const at = JSON.parse(await ui.run(`JSON.stringify((r=>r&&{x:r.x+30,y:r.y+r.height/2})([...document.querySelectorAll('[data-tab-id]')][${where === 'first' ? 0 : 1}]?.getBoundingClientRect()))`) ?? 'null');
    if (!at) throw new Error('no tab in the toolbar'); for (const type of ['mousePressed', 'mouseReleased']) await ui.send('Input.dispatchMouseEvent', { type, ...at, button: 'left', clickCount: 1 });
    await sleep(500);
    for (const inside of ['browsella://chrome/', 'browsella://popover/', 'browsella://start/', 'chrome://settings/', 'chrome://version/', 'devtools://devtools/bundled/inspector.html', `file://${home}/secret.txt`, 'view-source:' + bank, 'chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/x.html']) {
      await home1(); const before = (await list()).length;
      await page.run(`{location.href=${JSON.stringify(inside)}};0`); await sleep(250);
      const at = await page.run('location.href'), went = at && !at.startsWith(evil) && !at.startsWith('chrome-error:');
      await page.run(`{window.w=open(${JSON.stringify(inside)});0}`); await sleep(350);
      const opened = (await list()).filter(t => t.type === 'page' && t.url.startsWith(inside.split('/').slice(0, 3).join('/')) && !/^browsella:\/\/(chrome|popover|start)/.test(t.url));
      await page.run(`{const f=document.createElement('iframe');f.src=${JSON.stringify(inside)};document.body.append(f)};0`); await sleep(150);
      const framed = await page.run(`fetch(${JSON.stringify(inside)}).then(r=>r.text()).then(t=>'read '+t.length,()=>'')`);
      check(`${where} tab: ${inside.slice(0, 34)} stays out of reach`, !went && !opened.length && !framed, JSON.stringify({ at, opened: opened.map(t => t.url), framed }));
      await page.run('try{window.w&&w.close()}catch{};0'); await sleep(150);
    }
    await home1(); await page.run(`{location.href=${JSON.stringify(`${evil}/to?u=` + encodeURIComponent(`file://${home}/secret.txt`))}};0`); await sleep(500);
    check(`${where} tab: a redirect can't open a local file`, !(await page.run('document.body.innerText') ?? '').includes('top secret'));
    // Address bar: never another site's address over this page's content.
    for (const [name, js] of [['page that never answers', `location.href='${bank}/hang'`], ['page with no content', `location.href='${bank}/204'`], ['blocked port', `location.href='http://bank.localhost:81/'`],
      ['stopped load', `location.href='${bank}/hang';setTimeout(()=>window.stop(),150)`], ['history tricks', `history.pushState(0,'','/');history.replaceState(0,'','/bank.localhost')`]]) {
      await home1(); await page.run(`{${js}};0`); await sleep(700);
      const shown = await bar(), content = await page.run('document.body?.innerText??""') ?? 'hostile (no answer)';
      if (process.env.SHOW) console.log('    ', name, '| bar:', shown, '| page:', content.slice(0, 40));
      check(`${where} tab: address bar tells the truth (${name})`, !(content.includes('hostile') && /^(https?:\/\/)?bank\./.test(shown)), `shows ${shown}`);
    }
    // The same through the handle of a tab the page opened: its own words under the bank's address.
    for (const [name, js] of [['opened bank, written into', `w=open('${bank}/hang');setTimeout(()=>{try{w.document.write('hostile')}catch{}},250)`], ['written into, then sent to the bank', `w=open('about:blank');w.document.write('hostile');setTimeout(()=>{w.location='${bank}/hang'},150)`]]) {
      await home1(); await page.run(`{${js}};0`); await sleep(900);
      const shown = await bar(); check(`${where} tab: address bar tells the truth (${name})`, !/^(https?:\/\/)?bank\./.test(shown), `shows ${shown}`);
      await page.run('try{w.close()}catch{};0'); await sleep(400);
    }
  }
  const page = await talk((await list()).find(t => t.url.startsWith(evil)));
  for (const name of ['../../../evil.txt', '.bashrc', '..%2f..%2fevil2.txt', '/etc/evil3', 'ok.txt/../../evil4', 'a\\..\\b.txt']) { for (const type of ['mousePressed', 'mouseReleased']) await page.send('Input.dispatchMouseEvent', { type, x: 300, y: 300, button: 'left', clickCount: 1 }); await page.run(`{const a=document.createElement('a');a.href='/dl?n=${encodeURIComponent(name)}';document.body.append(a);a.click()};0`); await sleep(500); }
  await sleep(2500);
  // Without a click: a page may start one download, not flood the folder.
  await page.run(`{for(let i=0;i<12;i++)setTimeout(()=>{const a=document.createElement('a');a.href='/dl?n=flood'+i+'.txt';document.body.append(a);a.click()},i*120)};0`, false); await sleep(3500);
  const found = fs.readdirSync(home, { recursive: true, withFileTypes: true }).filter(e => e.isFile() && !e.parentPath.includes('.config') && !e.parentPath.includes('.cache') && !e.parentPath.includes('.local') && !e.parentPath.includes('.pki')).map(e => path.relative(home, path.join(e.parentPath, e.name)));
  const bad = found.filter(f => f !== 'secret.txt' && (!f.startsWith('Downloads/') || f.slice(10).includes('/') || path.basename(f).startsWith('.')));
  const flood = found.filter(f => f.includes('flood')).length; check('a page without a click cannot flood Downloads', flood <= 1, flood + ' files');
  check('downloads stay in Downloads under a plain name', !bad.length && found.length > 5, found.join(' | '));
} catch (error) { failures++; console.log('FAIL', error); }
try { process.kill(-child.pid, 'SIGKILL'); } catch {}
await sleep(300); fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); server.close(); process.exit(Math.min(failures, 100));
