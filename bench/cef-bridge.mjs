// SPDX-License-Identifier: GPL-3.0-or-later
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { waitForTargets, withTarget } from './cdp.mjs';

const [binary, ...style] = process.argv.slice(2);
if (!binary) throw new Error('Usage: node bench/cef-bridge.mjs BINARY [--browsella-style=chrome]');
const profile = await mkdtemp(join(tmpdir(), 'browsella-bridge-'));
const portFile = join(profile, 'DevToolsActivePort');
await writeFile(join(profile,'network-filters.txt'), 'ads-fixture.js$script\n');
let adHits = 0;
const server = createServer((req, res) => {
  if (req.url === '/ads-fixture.js') {
    adHits++;
    res.writeHead(200, {'Content-Type': 'text/javascript', 'Cache-Control': 'no-store'});
    res.end('globalThis.adFixtureLoaded = true');
    return;
  }
  if (req.url === '/download') {
    res.writeHead(200, {'Content-Type': 'application/octet-stream', 'Content-Disposition': 'attachment; filename="fixture.txt"'});
    res.end('download fixture');
    return;
  }
  res.writeHead(200, {'Content-Type': 'text/html'});
  res.end(`<!doctype html><title>Bridge fixture</title><main>umbrella test umbrella
    <button onclick="Notification.requestPermission().then(value=>document.body.dataset.permission=value)">Request notifications</button>
    <a href="/download" download>Download fixture</a>
    <article><h1>Coastal field notes</h1>
    <p>Observers returned to the edge of the marsh at sunrise and recorded the water level, weather, and tracks left by the shorebirds overnight.</p>
    <p>They followed the same route each morning and marked changes in the vegetation. Several new shoots appeared along the path after the first spring tides.</p>
    <p>The measurements were logged locally so the researchers could compare the wet and dry parts of the season without disturbing the adjacent nests.</p></article>
    </main><script>globalThis.originalPageScript=true</script><script src="/ads-fixture.js"></script>`);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const root = `http://127.0.0.1:${server.address().port}`;

async function until(callback, description) {
  // Bound the whole wait, not just the attempt count. A crashed shell makes
  // every CDP call burn its 10s timeout, so 85 retries could hide a failure
  // for many minutes instead of reporting it.
  const deadline = Date.now() + 30000;
  for (let attempt = 0; attempt < 85 && Date.now() < deadline; attempt++) {
    if (run && (run.child.exitCode !== null || run.child.signalCode !== null)) {
      throw new Error(`Browsella exited before ${description}`);
    }
    const value = await callback().catch(() => null);
    if (value) return value;
    await sleep(100);
  }
  throw new Error(`Timed out waiting for ${description}`);
}
async function start() {
  await rm(portFile, {force:true});
  const child = spawn(resolve(binary), ['--ozone-platform=x11', `--user-data-dir=${profile}`,
    '--remote-debugging-port=0', ...style], {stdio:['ignore','ignore','inherit']});
  const exit = once(child, 'exit');
  try {
    const port = await until(async () => Number((await readFile(portFile,'utf8')).split('\n')[0]), 'CDP port');
    const targets = await waitForTargets(port);
    return {child, exit, port, chrome:targets.find(t=>t.url==='browsella://chrome/')};
  } catch (error) {
    child.kill();
    await exit;
    throw error;
  }
}
function evaluate(target, expression) {
  return withTarget(target, async call => {
    const value = await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
    assert(!value.exceptionDetails, JSON.stringify(value.exceptionDetails));
    return value.result.value;
  });
}
function command(run, payload) {
  return evaluate(run.chrome, `new Promise((resolve,reject) => cefQuery({
    request: ${JSON.stringify(JSON.stringify(payload))},
    onSuccess: value => resolve(JSON.parse(value)), onFailure: (_, error) => reject(Error(error)),
  }))`);
}
async function close(run) {
  await command(run,{type:'closeWindow'}).catch(()=>{});
  const result = await Promise.race([run.exit, sleep(5000).then(()=>[-1])]);
  if (result[0] !== 0 && run.child.exitCode === null && run.child.signalCode === null) {
    run.child.kill();
    await run.exit;
  }
  assert.equal(result[0],0,`CEF did not close cleanly (${result[1]})`);
}
async function click(target, selector) {
  return withTarget(target, async call => {
    const {result} = await call('Runtime.evaluate', {returnByValue:true,
      expression:`(() => { const r=document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return {x:r.x+r.width/2,y:r.y+r.height/2}; })()`});
    assert(result.value);
    await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',clickCount:1,...result.value});
    await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',clickCount:1,...result.value});
  });
}
let run;
try {
  run = await start();
  // The large lists come separately from the state.
  const status = async () => ({...await command(run,{type:'lists'}), ...await command(run,{type:'state'})});
  const initial = await until(status,'initial bridge');
  assert(initial.tabs.length === 1 && (initial.tabs[0].url || '').startsWith('browsella://start'),
    'default launch tab starts at the native Start Page');
  await until(async () => (await fetch(`http://127.0.0.1:${run.port}/json/list`).then(r=>r.json()))
    .some(t=>(t.url || '').startsWith('browsella://start')), 'Start Page tab loads in the window');
  await assert.rejects(() => command(run,{type:'setZoom',percent:900}));
  await assert.rejects(() => command(run,{type:'newTab',unexpected:true}));
  await command(run,{type:'navigate',input:`${root}/first`});
  const first = await until(async () => (await status()).tabs.find(t=>t.url===`${root}/first`),'first navigation');
  await command(run,{type:'navigate',input:`${root}/second`});
  await until(async () => (await status()).canGoBack, 'back history');
  await command(run,{type:'back'});
  await until(async () => (await status()).canGoForward, 'forward history');
  await command(run,{type:'forward'});
  const page = await until(async () => (await fetch(`http://127.0.0.1:${run.port}/json/list`).then(r=>r.json()))
     .find(t=>t.url===`${root}/second` && t.title==='Bridge fixture'), 'second page');
  assert.equal(await evaluate(page,'typeof cefQuery'),'undefined');
  assert.equal(adHits, 0, 'Blocked scripts must never reach the fixture server');
  assert((await status()).blockedRequests > 0);
  await command(run,{type:'setBlocking',enabled:false});
  await command(run,{type:'reload'});
  await until(async () => (await evaluate(page,'globalThis.adFixtureLoaded === true')) && adHits > 0,
    'script reaches the local server with native blocking disabled');
  await command(run,{type:'setBlocking',enabled:true});
  await command(run,{type:'setZoom',percent:130});
  await until(async () => (await status()).zoomPercent === 130,'native zoom');
  await command(run,{type:'find',text:'umbrella',direction:'initial'});
  await until(async () => (await status()).findMatches?.[0] === 2,'two native CEF matches');
  await command(run,{type:'stopFind'});
  await command(run,{type:'openReader'});
  const reader = await until(async () => (await fetch(`http://127.0.0.1:${run.port}/json/list`).then(r=>r.json()))
    .find(t=>t.url==='browsella://reader/'),'Reader origin');
  await until(()=>evaluate(reader,"document.querySelector('main article h1')?.textContent === 'Coastal field notes'"),
    'sanitized article in Reader');
  assert.equal(await evaluate(reader,'typeof cefQuery'), 'undefined');
  assert.equal(await evaluate(reader,'typeof originalPageScript'), 'undefined');
  // Appearance set on the Reader origin survives a reload.
  await evaluate(reader, `document.querySelector('button[aria-label="Reader appearance"]').click()`);
  await until(async () => await evaluate(reader, "document.querySelector('.reader-settings') !== null"),
    'Reader appearance settings panel');
  // Reader inherits the app theme; there is no reader-local theme picker.
  await command(run,{type:'setTheme',theme:'night'});
  await evaluate(run.chrome, `localStorage.setItem('theme','night')`);
  await until(async () => await evaluate(reader, "document.querySelector('main')?.className.includes('night') === true"),
    'night theme applied');
  await evaluate(reader, 'window.location.reload()');
  await until(async () => {
    const targets = await fetch(`http://127.0.0.1:${run.port}/json/list`).then(r=>r.json());
    const target = targets.find(t=>t.url==='browsella://reader/');
    if (!target) return null;
    return evaluate(target, "document.querySelector('main')?.className.includes('night') === true");
  }, 'night theme survives a Reader reload');
  await command(run,{type:'openReader'});
  await until(async () => !(await fetch(`http://127.0.0.1:${run.port}/json/list`).then(r=>r.json()))
    .some(t=>t.url==='browsella://reader/'),'Reader closes when toggled');
  await click(page,'button');
  const permission = await until(async () => (await status()).permission,'site permission');
  assert.equal(permission.origin, root);
  assert.equal(permission.kind, 'notifications');
  await assert.rejects(() => command(run,{type:'resolvePermission',id:'987654321',allow:true}));
  await command(run,{type:'resolvePermission',id:permission.id,allow:false});
  assert.equal(await until(()=>evaluate(page,'document.body.dataset.permission'),'permission denial'),'denied');
  await click(page,'a');
  const download = await until(async () => (await status()).downloads.find(d=>d.state==='pending'),'download confirmation');
  assert.equal(download.name,'fixture.txt');
  await command(run,{type:'resolveDownload',id:download.id,allow:false});
  assert.equal((await status()).downloads.find(d=>d.id===download.id).state,'cancelled');
  // A default downloads directory receives the file without a save dialog,
  // and a collision gets a numeric suffix instead of overwrite.
  const downloadsDir = join(profile, 'downloads');
  await command(run,{type:'setDownloadsDir',dir:downloadsDir});
  assert.equal((await status()).downloadsDir, downloadsDir);
  await click(page,'a');
  const confirmed = await until(async () => (await status()).downloads.find(d=>d.state==='pending'),'download confirmation with default directory');
  await command(run,{type:'resolveDownload',id:confirmed.id,allow:true});
  const saved = await until(async () => {
    const content = await readFile(join(downloadsDir, 'fixture.txt')).catch(() => null);
    return content;
  }, 'confirmed download lands in the default directory');
  assert.equal(saved.toString('utf8'), 'download fixture');
  assert(await until(async () => (await status()).downloads.find(d=>d.id===confirmed.id)?.state === 'complete',
    'confirmed download reaches complete'), 'confirmed download reaches complete');
  await click(page,'a');
  const second = await until(async () => (await status()).downloads.find(d=>d.state==='pending'),'second download confirmation');
  await command(run,{type:'resolveDownload',id:second.id,allow:true});
  const collision = await until(async () => {
    const content = await readFile(join(downloadsDir, 'fixture (1).txt')).catch(() => null);
    return content;
  }, 'collision download lands with a numeric suffix');
  assert.equal(collision.toString('utf8'), 'download fixture');
  await command(run,{type:'newTab'});
  await command(run,{type:'navigate',input:`${root}/third`});
  const third = await until(async ()=>(await status()).tabs.find(t=>t.url===`${root}/third`),'third page in new tab');
  await command(run,{type:'close',id:third.id});
  assert((await status()).canReopenClosed, 'closed web tab is available in this session');
  await command(run,{type:'reopenClosedTab'});
  await until(async () => {
    const state = await status();
    return state.tabs.find(t=>t.id===state.activeId && t.id!==third.id && t.url===`${root}/third`);
  }, 'reopened web tab becomes active');
  await command(run,{type:'toggleBookmark',url:`${root}/third`,title:'Fixture bookmark'});
  const unpacked = join(profile, 'fixture-extension');
  await mkdir(unpacked);
  await writeFile(join(unpacked,'manifest.json'), JSON.stringify({manifest_version:3,
    name:'Bridge persistence fixture',version:'1.0'}));
  const added = await command(run,{type:'addExtension',dir:unpacked});
  const fixtureExtension = added.extensions.find(e=>e.name==='Bridge persistence fixture');
  assert(fixtureExtension?.enabled, 'unpacked extension is registered and enabled');
  await command(run,{type:'activate',id:first.id});
  const beforeClose = await command(run,{type:'pin',id:first.id,pinned:true});
  assert(beforeClose.tabs.find(t=>t.id===first.id)?.pinned, 'the window has a pinned tab before closing');
  await until(async () => (await status()).history?.some(visit=>visit.url===`${root}/third`),'local history');
  const historyBefore = (await status()).history;
  await close(run);
  run = null;
  run = await start();
  const restored = await until(async () => {
    const state=await status();
    return state.tabs.length===1 && (state.tabs[0].url||'').startsWith('browsella://start') ? state : null;
  }, 'fresh Start page after restart');
  assert(!restored.tabs[0].pinned, 'pinned tabs must not persist across restart');
  assert(!restored.canReopenClosed, 'closed tabs must not persist across restart');
  assert.deepEqual(restored.bookmarks, [{url:`${root}/third`,title:'Fixture bookmark'}]);
  assert.equal(restored.downloadsDir, downloadsDir);
  assert(restored.extensions.some(e=>e.dir===fixtureExtension.dir && e.name===fixtureExtension.name && e.enabled),
    'the fixture extension registration survives restart');
  const persisted = JSON.parse(await readFile(join(profile,'browsella-session.json'),'utf8'));
  for (const key of ['tabs', 'active', 'pinned_tabs']) assert(!Object.hasOwn(persisted, key), key);
  assert(restored.history.some(visit=>visit.url===`${root}/third`));
  assert.deepEqual(restored.history.map(visit=>visit.url), historyBefore.map(visit=>visit.url),
    'relaunch must not re-record or reorder history at startup');
  // The Reader appearance set before the restart must survive the app restart.
  // Reader needs a web page, and a restart now opens only the Start page.
  await command(run,{type:'navigate',input:`${root}/third`});
  await until(async ()=>(await status()).tabs.some(t=>t.url===`${root}/third` && !t.loading),'web page for Reader');
  await command(run,{type:'openReader'});
  await until(async () => {
    const targets = await fetch(`http://127.0.0.1:${run.port}/json/list`).then(r=>r.json());
    const target = targets.find(t=>t.url==='browsella://reader/');
    if (!target) return null;
    return evaluate(target, "document.querySelector('main')?.className.includes('night') === true");
  }, 'restored Reader keeps the night appearance');
  await command(run,{type:'openReader'});
  await until(async () => {
    const targets = await fetch(`http://127.0.0.1:${run.port}/json/list`).then(r=>r.json());
    return !targets.some(t=>t.url==='browsella://reader/');
  }, 'Reader closes when toggled after restart');
  await command(run,{type:'navigate',input:'http://127.0.0.1:1/dead'});
  const deadTab = await until(async () => (await status()).tabs.find(tab => tab.url === 'http://127.0.0.1:1/dead' && tab.failed),
    'dead tab reporting a load failure');
  assert(!(await status()).history.some(visit=>visit.url==='http://127.0.0.1:1/dead'),
    'failed navigation must not be recorded in history');
  await command(run,{type:'navigate',input:`${root}/fourth`});
  await until(async () => (await status()).tabs.some(tab => tab.url === `${root}/fourth` && !tab.failed),'fourth tab recovers from the dead navigation');
  // The omnibox must resolve the bang to a Wikipedia search before navigating.
  // Type it for real: the field is a controlled React input, so assigning
  // .value and dispatching submit is ignored (the old form of this check).
  await click(run.chrome,'input[aria-label="Smart Search"]');
  // Earlier bridge steps can leave the field focused (a click then places
  // the caret, as in Chrome): replace the shown URL like a user would.
  await evaluate(run.chrome, `document.querySelector('input[aria-label="Smart Search"]').select()`);
  await withTarget(run.chrome, async call => {
    await call('Input.insertText', {text: '!wikipedia test'});
    for (const type of ['rawKeyDown', 'char', 'keyUp'])
      await call('Input.dispatchKeyEvent', {type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, ...(type === 'char' ? {text: '\r'} : {})});
  });
  await until(async () => (await status()).tabs.some(tab => (tab.url || '').startsWith('https://en.wikipedia.org/')),
    'bang input resolves to a Wikipedia search');
  await until(async () => (await status()).history.some(visit => (visit.url || '').startsWith('https://en.wikipedia.org/')),
    'resolved bang visit is recorded in history');
  // Closing and reopening starts fresh on Start page, then navigation/recovery still works.
  await command(run,{type:'newTab'});
  await command(run,{type:'navigate',input:'http://127.0.0.1:1/dead'});
  await until(async () => (await status()).tabs.find(t => t.url === 'http://127.0.0.1:1/dead' && t.failed),
    'dead tab fails before commit');
  await close(run);
  run = null;
  run = await start();
  await until(async () => {
    const s = await status();
    return s.tabs.length === 1 && (s.tabs[0].url || '').startsWith('browsella://start');
  }, 'fresh Start page after second restart');
  await command(run,{type:'navigate',input:'http://127.0.0.1:1/dead'});
  await until(async () => (await status()).tabs.find(t => t.url === 'http://127.0.0.1:1/dead' && t.failed),
    'dead tab fails on first load');
  await command(run,{type:'navigate',input:`${root}/fifth`});
  await until(async () => (await status()).tabs.some(t => t.url === `${root}/fifth` && !t.failed),
    'failed tab recovers');
  await until(async () => (await status()).history.some(visit => visit.url === `${root}/fifth`),
    'visit after a first-load failure is recorded');
  assert(!(await status()).history.some(visit => visit.url === 'http://127.0.0.1:1/dead'),
    'failed navigation must not be recorded in history');
  // Open a second tab so newTabAt/cycle/closeLeft have >= 2 tabs.
  await command(run,{type:'newTab'});
  await command(run,{type:'navigate',input:`${root}/second`});
  await until(async () => (await status()).tabs.some(t => t.url === `${root}/second`), 'second tab loaded');
  // Tabs open beside the active tab, cycle with Tab/Shift+Tab, and close left of the active tab.
  const tabsBefore = (await status()).tabs;
  assert(tabsBefore.length >= 2, 'need at least two tabs for newTabAt/cycle/closeLeft');
  const anchorId = tabsBefore[1].id;
  await command(run,{type:'activate',id:anchorId});
  const countBefore = (await status()).tabs.length;
  await command(run,{type:'newTabAt'});
  const afterNew = await status();
  assert(afterNew.tabs.length === countBefore + 1, 'newTabAt adds exactly one tab');
  assert(afterNew.tabs.findIndex(t => t.id === afterNew.activeId) === tabsBefore.findIndex(t => t.id === anchorId) + 1,
    'new tab is inserted beside the active tab');
  await command(run,{type:'pin',id:afterNew.activeId,pinned:true});
  assert((await status()).tabs.find(t => t.id === afterNew.activeId).pinned === true,
    'pin sets pinned in the state JSON');
  await command(run,{type:'pin',id:afterNew.activeId,pinned:false});
  assert((await status()).tabs.find(t => t.id === afterNew.activeId).pinned === false,
    'unpin clears pinned in the state JSON');
  await command(run,{type:'close',id:afterNew.activeId});
  const currentActive = (await status()).activeId;
  await command(run,{type:'cycle',direction:'next'});
  const nextActive = (await status()).activeId;
  assert(nextActive !== currentActive, 'cycle next moves the active tab');
  await command(run,{type:'cycle',direction:'prev'});
  assert((await status()).activeId === currentActive, 'cycle prev returns to the active tab');
  const anchorIndex = tabsBefore.findIndex(t => t.id === currentActive);
  await command(run,{type:'closeLeft'});
  const afterCloseLeft = await status();
  assert(afterCloseLeft.tabs.length === tabsBefore.length - anchorIndex, 'closeLeft removes exactly the tabs left of the active tab');
  assert(!afterCloseLeft.tabs.some(t => t.id === tabsBefore[0].id), 'the tab left of the active tab is gone');
  await command(run,{type:'clearHistory'});
  assert.equal((await status()).history.length,0);
  const current = await status();
  const remaining = current.tabs.length;
  await command(run,{type:'close',id:current.activeId});
  await until(async () => (await status()).tabs.length === Math.max(1, remaining - 1),'tab close');
  console.log(JSON.stringify({style,history:true,zoom:true,find:true,permissionDenial:true,
    downloadCancellation:true,freshStartRelaunches:2,reopenClosedTab:true,profilePersistence:true,
    unprivilegedContent:true,nativeBlocking:true,isolatedReader:true,
    cycle:true,newTabAt:true,closeLeft:true,pinned:true,startPage:true}));
} finally {
  if (run) await close(run);
  server.close();
  await rm(profile,{recursive:true,force:true,maxRetries:3});
}
