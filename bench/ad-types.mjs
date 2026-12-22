// SPDX-License-Identifier: GPL-3.0-or-later
// One local page per kind of ad, in the real browser: node bench/ad-types.mjs <browsella binary>
// Throwaway profile, *.localhost addresses only. Needs an X display (xvfb-run). Exit code = failures.
import { spawn } from 'node:child_process';
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'; import http from 'node:http';
import { skipSetup } from './skip-setup.mjs';

const bin = process.argv[2];
if (!bin) { console.log('usage: node bench/ad-types.mjs <browsella binary>'); process.exit(2); }
const sleep = ms => new Promise(r => setTimeout(r, ms));
const hits = [];
const pages = {
  '/network': '<script src="//ads.localhost:PORT/ad.js"></script><script src="//cdn.localhost:PORT/ok.js"></script>',
  '/deny': '<script src="//other.localhost:PORT/deny.js"></script><script src="//cdn.localhost:PORT/ok.js"></script>',
  '/hidden': '<div class="ad-box">ad</div><div class="story"><p>Sponsored post</p></div><div class="story" id="real"><p>News</p></div>',
  '/inline': '<script>window.name;adQueue=[];document.adInline=1;ranInline=true</script><script>ranOther=true</script>',
  '/click': '<body><script>document.addEventListener("click",function popAd(){window.popped=true});document.addEventListener("click",()=>{window.clicked=true})</script>',
  '/removed': '<script>/*wall-check*/window.wall=true</script><script>window.fine=true</script>',
  '/policy': '<!doctype html><html><head></head><body><script src="//other.localhost:PORT/policy.js"></script><script>window.inlineOk=true</script>',
  '/standin': '<script src="//ads.localhost:PORT/ima.js"></script>',
  '/data': '<script>window.got=fetch("/ads.json").then(r=>r.text())</script>',
};
const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x'); hits.push(req.headers.host.split(':')[0] + url.pathname);
  res.setHeader('access-control-allow-origin', '*');
  if (url.pathname === '/to') { res.statusCode = 302; res.setHeader('location', url.searchParams.get('u')); return res.end(); }
  if (url.pathname.endsWith('.js')) { res.setHeader('content-type', 'text/javascript'); return res.end(`window[${JSON.stringify(url.pathname)}]=true`); }
  if (url.pathname.endsWith('.json')) return res.end('{"adPlacements":[1]}');
  res.setHeader('content-type', 'text/html'); res.end((pages[url.pathname] ?? '<title>plain</title>plain').replaceAll('PORT', port));
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port, site = `http://news.localhost:${port}`;

const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'browsella-ads-'));
// Trusted network rules, as uBlock Origin's lists have them, and page rules through the user's own filters.
fs.writeFileSync(path.join(profile, 'ublock-filters.txt'), ['! Title: test', '||ads.localhost^$script,redirect-rule=google-ima.js', '||ads.localhost^$script',
  '*$script,3p,denyallow=cdn.localhost,domain=news.localhost', '||scam.localhost^$doc', '||go.localhost^$doc,urlskip=?to', '||pop.localhost^$popup'].join('\n'));
fs.writeFileSync(path.join(profile, 'custom-filters.txt'), ['##.ad-box', 'news.localhost##.story:has-text(Sponsored)', 'news.localhost##+js(acs, document.adInline)',
  'news.localhost##+js(aeld, click, popAd)', 'news.localhost##+js(acs, adQueue, ranInline)', 'news.localhost##^script:has-text(wall-check)', "||policy.localhost^$csp=script-src 'unsafe-inline'"].join('\n'));
fs.writeFileSync(path.join(profile, 'filter-lists-checked'), '');  // no list updates during the test
fs.writeFileSync(path.join(profile, 'password-manager-off'), '');
const child = spawn(bin, ['--ozone-platform=x11', '--password-store=basic', `--user-data-dir=${profile}`, '--remote-debugging-port=0', `${site}/plain`], { stdio: 'ignore', detached: true });

let failures = 0;
const check = (name, ok, detail = '') => { if (!ok) failures++; console.log(`${ok ? 'PASS' : 'FAIL'} ${name}${ok ? '' : '  ' + detail}`); };
try {
  let debug;
  for (let i = 0; i < 80 && !debug; i++) { await sleep(250); try { debug = fs.readFileSync(path.join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0]; } catch {} }
  const targets = async () => (await (await fetch(`http://127.0.0.1:${debug}/json/list`)).json()).filter(t => t.type === 'page');
  const call = async (target, method, params) => {
    const ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r);
    const out = await new Promise(r => { ws.onmessage = m => { const d = JSON.parse(m.data); if (d.id === 1) r(d.result); }; ws.send(JSON.stringify({ id: 1, method, params })); });
    ws.close(); return out;
  };
  const tab = async () => (await targets()).find(t => !t.url.startsWith('browsella://'));
  const run = async (expression, userGesture = false) => (await call(await tab(), 'Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true, userGesture }))?.result?.value;
  for (let i = 0; i < 40 && !(await tab()); i++) await sleep(250);
  await sleep(1500); await skipSetup(debug);
  const open = async address => { hits.length = 0; await call(await tab(), 'Page.navigate', { url: address.startsWith('http') ? address : site + address }); await sleep(900); };

  await open('/network'); check('ad script blocked, content script kept', !hits.includes('ads.localhost/ad.js') && hits.includes('cdn.localhost/ok.js'), hits.join());
  await open('/deny'); check('denyallow: only the named hosts load', !hits.includes('other.localhost/deny.js') && hits.includes('cdn.localhost/ok.js'), hits.join());
  await open('/hidden'); const shown = await run("[...document.querySelectorAll('div')].map(d=>d.offsetHeight>0).join()"); check('ad boxes and sponsored posts hidden, news kept', shown === 'false,false,true', shown);
  await open('/inline'); const inline = await run("[!!window.ranInline,!!window.ranOther].join()"); check('inline ad script stopped (acs)', inline === 'false,true', inline);
  await open('/click'); await run('document.body.click()', true); const click = await run("[!!window.popped,!!window.clicked].join()"); check('click hijack stopped (aeld)', click === 'false,true', click);
  await open('/removed'); const wall = await run("[!!window.wall,!!window.fine].join()"); check('ad-block wall script removed', wall === 'false,true', wall);
  await open(`http://policy.localhost:${port}/policy`); const policy = await run("[!!window['/policy.js'],!!window.inlineOk].join()"); check('page policy applied (csp)', policy === 'false,true', policy);
  await open('/standin'); const ima = await run('typeof window.google?.ima?.AdsLoader'); check('blocked ad library gets a harmless stand-in', ima === 'function' && !hits.includes('ads.localhost/ima.js'), ima);
  await open(`http://go.localhost:${port}/out?to=${encodeURIComponent(site + '/plain')}`); const at = await run('location.href'); check('redirecting page skipped', at === `${site}/plain` && !hits.includes('go.localhost/out'), at);
  await open(`http://scam.localhost:${port}/`); const scam = await run('document.title'); check('scam page blocked with a warning', scam === 'Page blocked' && !hits.some(h => h.startsWith('scam.')), scam + ' ' + hits.join());
  // A same-site pop-up opens in its opener's process, before it can run scripts.
  await open('/plain'); await run("window.open('/hidden','x','width=420,height=320');1", true); await sleep(1200);
  const pop = (await targets()).find(t => t.url === `${site}/hidden`);
  const popped = pop && (await call(pop, 'Runtime.evaluate', { expression: "[...document.querySelectorAll('.story')].map(d=>d.offsetHeight>0).join()", returnByValue: true }))?.result?.value;
  check('ads hidden in a same-site pop-up window', popped === 'false,true', popped); if (pop) await call(pop, 'Runtime.evaluate', { expression: 'window.close()' }); await sleep(400);
  await open(`http://scam.localhost:${port}/`); const contrast = await run("getComputedStyle(document.body).color!==getComputedStyle(document.documentElement).backgroundColor&&getComputedStyle(document.documentElement).backgroundColor!=='rgba(0, 0, 0, 0)'"); check('warning page is readable', contrast === true, contrast);
  const scamUrl = `http://scam.localhost:${port}/`, enc = encodeURIComponent;
  await open(`/to?u=${enc(scamUrl)}`); const led = await run('document.title'); check('scam page blocked behind a server redirect', led === 'Page blocked' && !hits.some(h => h.startsWith('scam.')), led + ' ' + hits.join());
  await open(`http://go.localhost:${port}/out?to=${enc(scamUrl)}`); const chain = await run('document.title'); check('scam page blocked behind a skipped page', chain === 'Page blocked' && !hits.some(h => h.startsWith('scam.')), chain + ' ' + hits.join());
  await open(`/to?u=${enc(`http://go.localhost:${port}/out?to=${enc(site + '/plain')}`)}`); const via = await run('location.href'); check('redirecting page skipped behind a server redirect', via === `${site}/plain` && !hits.includes('go.localhost/out'), via + ' ' + hits.join());
  await open('/plain'); const before = (await targets()).length; await run(`window.open('http://pop.localhost:${port}/')`, true); await sleep(900); check('pop-up blocked', (await targets()).length === before && !hits.some(h => h.startsWith('pop.')), hits.join());
} catch (error) { failures++; console.log('FAIL', error); }
try { process.kill(-child.pid); } catch {}
await sleep(500); fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5 }); server.close();
process.exit(failures);
