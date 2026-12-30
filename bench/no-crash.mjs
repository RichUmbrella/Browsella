// SPDX-License-Identifier: GPL-3.0-or-later
// Web features that make Chromium open its own dialog must never take the browser down:
// node bench/no-crash.mjs <browsella binary> [wayland] [first|second] [name filter]. *.localhost only, throwaway profile. Exit code = failures.
import { spawn } from 'node:child_process';
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'; import http from 'node:http';
import { skipSetup } from './skip-setup.mjs';
const [bin, ...rest] = process.argv.slice(2);
if (!bin) { console.log('usage: node bench/no-crash.mjs <browsella binary> [wayland] [first|second] [1/4 (a part of the checks)] [filter]'); process.exit(2); }
const wayland = rest.includes('wayland'), tabs = ['first', 'second'].filter(t => rest.includes(t)), part = rest.find(a => /^\d+\/\d+$/.test(a))?.split('/').map(Number), filter = rest.find(a => !['wayland', 'first', 'second'].includes(a) && !/^\d+\/\d+$/.test(a));
const sleep = ms => new Promise(r => setTimeout(r, ms));

// A site and a sign-in provider ("Sign in with Google" style, FedCM).
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const server = http.createServer((req, res) => {
  const port = server.address().port, idp = `http://idp.localhost:${port}`, url = req.url.split('?')[0];
  const json = body => { res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(body)); };
  res.setHeader('access-control-allow-origin', req.headers.origin || '*'); res.setHeader('access-control-allow-credentials', 'true');
  if (url === '/.well-known/web-identity') return json({ provider_urls: [`${idp}/fedcm.json`] });
  if (url === '/fedcm.json') return json({ accounts_endpoint: '/accounts', client_metadata_endpoint: '/client', id_assertion_endpoint: '/token', login_url: '/login', branding: { icons: [{ url: `${idp}/i.png`, size: 32 }] } });
  if (url === '/accounts') return json({ accounts: [{ id: '1', name: 'Test Person', given_name: 'Test', email: 'test@example.com', picture: `${idp}/i.png` }] });
  if (url === '/client') return json({});
  if (url === '/token') return json({ token: 't' });
  if (url === '/i.png') { res.setHeader('content-type', 'image/png'); return res.end(png); }
  if (url === '/login') res.setHeader('set-login', 'logged-in');
  if (url === '/auth') { res.statusCode = 401; res.setHeader('www-authenticate', 'Basic realm="x"'); }
  if (url === '/manifest.json') return json({ name: 'x', start_url: '/', display: 'standalone' });
  res.setHeader('content-type', 'text/html');
  res.end(`<title>probe</title><link rel=manifest href=/manifest.json><body><input id=i><input type=file id=f><input type=color id=c><input type=date id=d><input type=datetime-local id=dt><select id=s><option>1<option>2</select><video id=v muted></video><p>page`);
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port, idp = `http://idp.localhost:${port}`, site = `http://site.localhost:${port}`;

const probes = {
  'google-style sign-in': { login: true, js: `navigator.credentials.get({identity:{providers:[{configURL:'${idp}/fedcm.json',clientId:'x',nonce:'n'}]}})`, wait: 2500 },
  'google-style sign-in, button': { login: true, js: `navigator.credentials.get({identity:{mode:'active',providers:[{configURL:'${idp}/fedcm.json',clientId:'x',nonce:'n'}]}})`, wait: 2500 },
  'pop-up window': { js: `open('/pop','w','width=500,height=600')`, wait: 1500 },
  'pop-up closed at once': { js: `open('/pop','w2','width=500,height=600').close()` },
  'pop-up closes itself later': { js: `const w=open('/pop','w3','width=500,height=600');setTimeout(()=>w.close(),700)`, wait: 1500 },
  'pop-up outlives its page': { js: `open('/pop','w4','width=500,height=600');setTimeout(()=>location.reload(),500)`, wait: 1500 },
  'pop-up from a pop-up': { js: `const w=open('/pop','w5','width=500,height=600');setTimeout(()=>w.eval("open('/pop','w6','width=300,height=300')"),700)`, wait: 1600 },
  'blank pop-up written to': { js: `const w=open('','w7','width=500,height=600');w.document.write('<h1>x');w.document.close()`, wait: 1200 },
  'new tab': { js: `open('/pop','_blank')` },
  'new tab closes itself': { js: `const w=open('/pop','_blank');setTimeout(()=>w.close(),700)`, wait: 1800 },
  'page closes its own tab': { js: `window.close()` },
  'passkey sign-in': { js: `navigator.credentials.get({publicKey:{challenge:new Uint8Array(16),rpId:'site.localhost',timeout:5000}})`, wait: 1800 },
  'passkey in the address field': { js: `navigator.credentials.get({mediation:'conditional',publicKey:{challenge:new Uint8Array(16),rpId:'site.localhost'}})` },
  'passkey made': { js: `navigator.credentials.create({publicKey:{challenge:new Uint8Array(16),rp:{name:'x',id:'site.localhost'},user:{id:new Uint8Array(8),name:'a',displayName:'a'},pubKeyCredParams:[{type:'public-key',alg:-7}],timeout:5000}})`, wait: 1800 },
  'password saved by script': { js: `navigator.credentials.store(new PasswordCredential({id:'a',password:'b'}))` },
  'password asked by script': { js: `navigator.credentials.get({password:true})` },
  'digital id': { js: `navigator.credentials.get({digital:{requests:[{protocol:'openid4vp-v1-unsigned',data:{}}]}})` },
  'one-time code': { js: `navigator.credentials.get({otp:{transport:['sms']}})` },
  'payment': { js: `new PaymentRequest([{supportedMethods:'https://google.com/pay',data:{}}],{total:{label:'x',amount:{currency:'USD',value:'1'}}}).show()` },
  'secure payment': { js: `new PaymentRequest([{supportedMethods:'secure-payment-confirmation',data:{credentialIds:[new Uint8Array(8)],challenge:new Uint8Array(8),instrument:{displayName:'x',icon:'${site}/i.png'},rpId:'site.localhost',payeeOrigin:'https://a.example'}}],{total:{label:'x',amount:{currency:'USD',value:'1'}}}).show()` },
  'bluetooth': { js: `navigator.bluetooth.requestDevice({acceptAllDevices:true})` },
  'usb': { js: `navigator.usb.requestDevice({filters:[]})` },
  'serial port': { js: `navigator.serial.requestPort()` },
  'hid': { js: `navigator.hid.requestDevice({filters:[]})` },
  'midi': { js: `navigator.requestMIDIAccess({sysex:true})` },
  'share': { js: `navigator.share({title:'x',url:'${site}'})` },
  'open file': { js: `showOpenFilePicker()` },
  'save file': { js: `showSaveFilePicker()` },
  'open folder': { js: `showDirectoryPicker()` },
  'file field': { js: `f.click()` },
  'colour field': { js: `c.showPicker()` },
  'date field': { js: `d.showPicker()` },
  'date and time field': { js: `dt.showPicker()` },
  'list field': { js: `s.showPicker()` },
  'eye dropper': { js: `new EyeDropper().open()` },
  'notifications': { js: `Notification.requestPermission()` },
  'location': { js: `navigator.geolocation.getCurrentPosition(()=>{})` },
  'camera': { js: `navigator.mediaDevices.getUserMedia({video:true,audio:true})` },
  'screen sharing': { js: `navigator.mediaDevices.getDisplayMedia({video:true})` },
  'clipboard read': { js: `navigator.clipboard.read()` },
  'local fonts': { js: `queryLocalFonts()` },
  'screens': { js: `getScreenDetails()` },
  'idle detector': { js: `IdleDetector.requestPermission()` },
  'storage access': { js: `document.requestStorageAccess()` },
  'storage access for': { js: `document.requestStorageAccessFor('${idp}')` },
  'keep storage': { js: `navigator.storage.persist()` },
  'web app install': { js: `navigator.install&&navigator.install()` },
  'protocol handler': { js: `navigator.registerProtocolHandler('web+x','/h?q=%s')` },
  'outside app link': { js: `location.href='mailto:a@example.com'` },
  'unknown app link': { js: `location.href='zoommtg://x'` },
  'document in picture': { js: `documentPictureInPicture.requestWindow({width:300,height:200})`, wait: 1500 },
  'video in picture': { js: `(async()=>{const k=document.createElement('canvas');k.getContext('2d').fillRect(0,0,9,9);v.srcObject=k.captureStream(5);await v.play();await v.requestPictureInPicture()})()`, wait: 1500 },
  'full screen': { js: `document.documentElement.requestFullscreen().then(()=>setTimeout(()=>document.exitFullscreen(),500))`, wait: 1300 },
  'mouse lock': { js: `document.body.requestPointerLock().then(()=>setTimeout(()=>document.exitPointerLock(),300))` },
  'keyboard lock': { js: `navigator.keyboard.lock()` },
  'print': { js: `print()`, wait: 1800 },
  'alert': { js: `setTimeout(()=>alert('x'))` },
  'prompt': { js: `setTimeout(()=>prompt('x'))` },
  'leave page': { js: `onbeforeunload=e=>{e.preventDefault();return 'x'};setTimeout(()=>location.reload())` },
  'site login': { js: `location.href='/auth'` },
  'speech input': { js: `new webkitSpeechRecognition().start()` },
  'speech output': { js: `speechSynthesis.speak(new SpeechSynthesisUtterance('x'))` },
  'virtual reality': { js: `navigator.xr.requestSession('immersive-vr')` },
  'on-device model': { js: `LanguageModel.create()` },
  'shared worker and cache': { js: `caches.open('x').then(c=>c.add('/pop'))` },
  'download': { js: `const a=document.createElement('a');a.href='data:text/plain,x';a.download='x.txt';a.click()` },
  'page crash': { crash: true, js: `0` },
};

let child, socket, id, waiting, profile, dead;
const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
  const n = ++id; waiting.set(n, resolve);
  setTimeout(() => { if (waiting.delete(n)) reject(new Error('no answer: ' + method)); }, 6000);
  try { socket.send(JSON.stringify({ id: n, method, params, sessionId })); } catch (e) { reject(e); }
});
async function start() {
  profile = fs.mkdtempSync(path.join(os.tmpdir(), 'browsella-crash-'));
  for (const file of ['filter-lists-checked', 'password-manager-off']) fs.writeFileSync(path.join(profile, file), '');
  // Its own home, so the download check does not save into the real Downloads folder.
  const home = path.join(profile, 'home'); fs.mkdirSync(path.join(home, 'Downloads'), { recursive: true });
  const env = { ...process.env, HOME: home, XDG_CONFIG_HOME: path.join(home, '.config') };
  dead = false; id = 0; waiting = new Map();
  child = spawn(bin, [`--ozone-platform=${wayland ? 'wayland' : 'x11'}`, '--password-store=basic', `--user-data-dir=${profile}`, '--remote-debugging-port=0', `${site}/first`, `${site}/second`], { stdio: 'ignore', detached: true, env });
  child.on('exit', (code, signal) => { dead = `BROWSER DIED (${signal ?? 'exit ' + code})`; });
  for (let n = 0; n < 100; n++) {
    try {
      const [p, ws] = fs.readFileSync(path.join(profile, 'DevToolsActivePort'), 'utf8').trim().split('\n');
      socket = new WebSocket(`ws://127.0.0.1:${p}${ws}`); await new Promise((r, x) => { socket.onopen = r; socket.onerror = x; });
      socket.onmessage = e => { const m = JSON.parse(e.data); if (waiting.has(m.id)) { waiting.get(m.id)(m.result ?? m.error); waiting.delete(m.id); } };
      const pages = (await send('Target.getTargets')).targetInfos.filter(t => t.url.startsWith(site));
      if (pages.length >= 2) { await sleep(700); await skipSetup(p); return; }
      socket.close();
    } catch {}
    await sleep(150);
  }
  throw new Error('the browser did not start');
}
async function stop() {
  try { process.kill(-child.pid, 'SIGKILL'); } catch {}
  await sleep(200); fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
async function run(where, probe) {
  // Pages left by the last probe go; the two tabs start over.
  const targets = (await send('Target.getTargets')).targetInfos.filter(t => t.type === 'page' && !t.url.startsWith('browsella:'));
  const target = targets.find(t => t.url.startsWith(`${site}/${where}`)) ?? targets.find(t => t.url.startsWith(site));
  if (!target) throw new Error('its tab is gone');
  for (const t of targets) if (!/\/(first|second)/.test(t.url) && t !== target) await send('Target.closeTarget', { targetId: t.targetId }).catch(() => {});
  const { sessionId } = await send('Target.attachToTarget', { targetId: target.targetId, flatten: true });
  await send('Target.activateTarget', { targetId: target.targetId }).catch(() => {});
  if (probe.login) { await send('Page.navigate', { url: `${idp}/login` }, sessionId); await sleep(500); }
  await send('Page.navigate', { url: `${site}/${where}` }, sessionId); await sleep(450);
  if (probe.crash) { send('Page.crash', {}, sessionId).catch(() => {}); await sleep(1500); }
  else {
    const r = await send('Runtime.evaluate', { expression: `{const go=async()=>{${probe.js}};go().catch(()=>{})};0`, userGesture: true }, sessionId).catch(e => ({ timeout: e.message }));
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text + ' ' + (r.exceptionDetails.exception?.description ?? '').split('\n')[0]);
    await sleep(probe.wait ?? 700);
  }
  if (dead) throw new Error(dead);
  await send('Browser.getVersion').catch(() => { throw new Error(dead || 'BROWSER HUNG'); });
  // Dialogs would hold the next probe up.
  await send('Page.handleJavaScriptDialog', { accept: true }, sessionId).catch(() => {});
  await send('Target.detachFromTarget', { sessionId }).catch(() => {});
}
let failures = 0, count = 0;
await start();
for (const where of tabs.length ? tabs : ['first', 'second']) for (const [index, [name, probe]] of Object.entries(probes).entries()) {
  if (part && index % part[1] !== part[0] - 1) continue;
  if (filter && !new RegExp(filter).test(name)) continue;
  count++;
  try { await run(where, probe); }
  catch (error) {
    const died = dead || /DIED|HUNG/.test(error.message);
    if (died) failures++;
    console.log(`${died ? 'FAIL' : 'note'} ${where} tab, ${name}: ${dead || error.message}`);
    await stop(); await start();
  }
}
console.log(`${count - failures}/${count} survived`);
await stop(); server.close(); process.exit(Math.min(failures, 100));
