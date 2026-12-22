// SPDX-License-Identifier: GPL-3.0-or-later
// Every way a page can load something from a blocked host, in the real browser:
// node bench/ad-escapes.mjs <browsella binary>. Throwaway profile, *.localhost only. Needs an X display (xvfb-run).
// `*$ping,third-party` in the lists blocks beacons and pings to every host, so those two are always "unproven".
// Each way runs twice: against a blocked host (nothing may arrive) and an allowed one (it must, or the test proves nothing).
import { spawn } from 'node:child_process';
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'; import http from 'node:http';
import { skipSetup } from './skip-setup.mjs';

const bin = process.argv[2];
if (!bin) { console.log('usage: node bench/ad-escapes.mjs <browsella binary>'); process.exit(2); }
const sleep = ms => new Promise(r => setTimeout(r, ms));
const add = (tag, attrs) => `{const e=document.createElement('${tag}');Object.assign(e,${attrs});document.body.append(e)}`;
const blob = (code, kind = 'text/javascript') => `URL.createObjectURL(new Blob([${JSON.stringify(code)}.replaceAll('URL',U)],{type:'${kind}'}))`;
// U is the address on the host under test.
const ways = {
  'script': add('script', '{src:U}'), 'module script': add('script', "{type:'module',src:U}"), 'import()': 'import(U).catch(()=>{})',
  'image': 'new Image().src=U', 'srcset': add('img', '{srcset:U}'), 'svg image': `document.body.insertAdjacentHTML('beforeend','<svg><image href="'+U+'"/></svg>')`,
  'stylesheet': add('link', "{rel:'stylesheet',href:U}"), 'css image': `{const e=document.createElement('p');e.textContent='x';e.style.background='url('+U+')';document.body.append(e)}`, 'css import': add('style', "{textContent:'@import url('+U+')'}"),
  'font': `new FontFace('x','url('+U+')').load().catch(()=>{})`, 'video': add('video', '{src:U}'), 'audio': 'new Audio(U).load()', 'poster': add('video', '{poster:U}'),
  'track': `{document.body.insertAdjacentHTML('beforeend','<video crossorigin><track default src="'+U+'"></video>');document.querySelectorAll('track').forEach(t=>t.track.mode='showing')}`,
  'frame': add('iframe', '{src:U}'), 'object': add('object', '{data:U}'), 'embed': add('embed', '{src:U}'),
  'fetch': 'fetch(U).catch(()=>{})', 'fetch keepalive': "fetch(U,{keepalive:true,method:'POST',mode:'no-cors'}).catch(()=>{})", 'xhr': "{const x=new XMLHttpRequest();x.open('GET',U);x.send()}",
  'beacon': "navigator.sendBeacon(U,'x')", 'event stream': 'new EventSource(U)', 'websocket': "new WebSocket(U.replace('http','ws'))",
  'ping link': "{const a=document.createElement('a');a.href='#x';a.ping=U;document.body.append(a);a.click()}",
  'preload': add('link', "{rel:'preload',as:'script',href:U}"), 'prefetch': add('link', "{rel:'prefetch',href:U}"), 'module preload': add('link', "{rel:'modulepreload',href:U}"),
  'prerender': add('script', "{type:'speculationrules',textContent:JSON.stringify({prefetch:[{source:'list',urls:[U],eagerness:'immediate'}]})}"),
  'worker fetch': `new Worker(${blob("fetch('URL').catch(()=>{})")})`, 'worker import': `new Worker(${blob("importScripts('URL')")})`, 'worker websocket': `new Worker(${blob("new WebSocket('URL'.replace('http','ws'))")})`,
  'shared worker fetch': `new SharedWorker(${blob("fetch('URL').catch(()=>{})")})`,
  'service worker fetch': "navigator.serviceWorker.register('/sw.js?u='+encodeURIComponent(U))", 'worklet': "new AudioContext().audioWorklet.addModule(U).catch(()=>{})",
  'empty frame': "{const f=document.createElement('iframe');document.body.append(f);f.contentWindow.fetch(U).catch(()=>{})}",
  'srcdoc frame': add('iframe', `{srcdoc:'<img src="'+U+'">'}`), 'data frame': add('iframe', `{src:'data:text/html,<img src="'+U+'">'}`), 'blob frame': add('iframe', `{src:${blob('<img src="URL">', 'text/html')}}`),
  'sandboxed frame': `{const f=document.createElement('iframe');f.sandbox='allow-scripts';f.srcdoc='<img src="'+U+'">';document.body.append(f)}`,
  'redirect, image': "new Image().src='/to?u='+encodeURIComponent(U)", 'redirect, script': add('script', "{src:'/to?u='+encodeURIComponent(U)}"), 'redirect, frame': add('iframe', "{src:'/to?u='+encodeURIComponent(U)}"), 'redirect, fetch': "fetch('/to?u='+encodeURIComponent(U)).catch(()=>{})",
  'form in a frame': `{document.body.insertAdjacentHTML('beforeend','<iframe name=ff></iframe><form target=ff method=post action="'+U+'"></form>');document.forms[document.forms.length-1].submit()}`,
};
const hits = new Set();
const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x'), host = req.headers.host.split(':')[0];
  if (host === 'ads.localhost' || host === 'good.localhost') hits.add(host + url.pathname);
  res.setHeader('access-control-allow-origin', '*');
  if (url.pathname === '/to') { res.statusCode = 302; res.setHeader('location', url.searchParams.get('u')); return res.end(); }
  if (url.pathname === '/sw.js') { res.setHeader('content-type', 'text/javascript'); return res.end(`fetch(${JSON.stringify(url.searchParams.get('u'))}).catch(()=>{})`); }
  if (host === 'site.localhost') res.setHeader('content-type', 'text/html');
  else res.setHeader('content-type', 'text/javascript');
  res.end(host === 'site.localhost' ? '<title>x</title><body>' : '0');
});
server.on('upgrade', (req, socket) => { const host = req.headers.host.split(':')[0]; hits.add(host + new URL(req.url, 'http://x').pathname); socket.destroy(); });
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port, site = `http://site.localhost:${port}`;
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'browsella-escapes-'));
fs.writeFileSync(path.join(profile, 'custom-filters.txt'), '||ads.localhost^\n');
for (const file of ['filter-lists-checked', 'password-manager-off']) fs.writeFileSync(path.join(profile, file), '');
const child = spawn(bin, ['--ozone-platform=x11', '--password-store=basic', `--user-data-dir=${profile}`, '--remote-debugging-port=0', `${site}/first`, `${site}/second`], { stdio: 'ignore', detached: true });
let failures = 0;
try {
  let debug, targets = [];
  for (let i = 0; i < 80 && targets.length < 2; i++) {
    await sleep(250);
    try { debug ||= fs.readFileSync(path.join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0];
      targets = (await (await fetch(`http://127.0.0.1:${debug}/json/list`)).json()).filter(t => t.type === 'page' && t.url.startsWith(site)); } catch {}
  }
  await sleep(1200); await skipSetup(debug);
  // One tab each for the first (Chrome-style) and a later (Alloy) kind of tab.
  await Promise.all(targets.map(async target => {
    const where = target.url.slice(site.length + 1), ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r);
    let n = 0; const waiting = new Map(); ws.onmessage = m => { const d = JSON.parse(m.data); waiting.get(d.id)?.(d.result); };
    const send = (method, params) => new Promise(r => { waiting.set(++n, r); ws.send(JSON.stringify({ id: n, method, params })); setTimeout(() => r(null), 4000); });
    let i = 0;
    for (const [name, js] of Object.entries(ways)) {
      const tag = `/${where}${i++}`;
      await send('Page.navigate', { url: `${site}/${where}?${i}` }); await sleep(250);
      for (const host of ['ads', 'good']) await send('Runtime.evaluate', { expression: `{const U='http://${host}.localhost:${port}${tag}';${js}};0`, userGesture: true });
      await sleep(name.includes('service') ? 1200 : 500);
      const escaped = hits.has('ads.localhost' + tag), works = hits.has('good.localhost' + tag);
      if (escaped) failures++;
      if (escaped || !works) console.log(`${escaped ? 'ESCAPED' : 'unproven'} ${where} tab, ${name}`);
    }
    ws.close();
  }));
  await sleep(500);
} catch (error) { failures++; console.log('FAIL', error); }
console.log(`${Object.keys(ways).length} ways, ${failures} escaped`);
try { process.kill(-child.pid, 'SIGKILL'); } catch {}
await sleep(300); fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); server.close(); process.exit(Math.min(failures, 100));
