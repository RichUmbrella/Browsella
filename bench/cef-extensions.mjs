// SPDX-License-Identifier: GPL-3.0-or-later
import { setTimeout as sleep } from 'node:timers/promises';
import { waitForTargets, withTarget } from './cdp.mjs';

const [chromePort, alloyPort, storePort] = process.argv.slice(2).map(Number);
if (!chromePort || !alloyPort || !storePort) throw new Error('Usage: node bench/cef-extensions.mjs CHROME_CDP_PORT ALLOY_CDP_PORT CLEAN_CHROME_CDP_PORT');

async function evaluate(target, expression) {
  return withTarget(target, async call => {
    const result = await call('Runtime.evaluate', {expression, awaitPromise:true, returnByValue:true});
    if (result.exceptionDetails) return {error: result.exceptionDetails.exception?.description ?? result.exceptionDetails.text};
    return result.result.value;
  });
}
async function navigate(target, url) {
  return withTarget(target, call => call('Page.navigate', {url}));
}
async function list(port) {
  return fetch(`http://127.0.0.1:${port}/json/list`).then(r => r.json());
}
async function unpacked(port) {
  let targets = await waitForTargets(port);
  let workers = [];
  for (let attempt = 0; attempt < 20; attempt++) {
    targets = await list(port);
    workers = targets.filter(t => t.type === 'service_worker' && t.url.startsWith('chrome-extension:'));
    if (workers.length >= 3) break;
    await sleep(250);
  }
  const results = [];
  for (const worker of workers) {
    const value = await evaluate(worker, `(async () => {
      const manifest = chrome.runtime.getManifest();
      const rulesets = chrome.declarativeNetRequest?.getEnabledRulesets;
      return {name: manifest.name, version: manifest.version, manifest: manifest.manifest_version,
        id: chrome.runtime.id, popup: manifest.action?.default_popup ?? null,
        runtime: typeof chrome.runtime.getManifest,
        activeRulesets: rulesets ? await chrome.declarativeNetRequest.getEnabledRulesets() : []};
    })()`).catch(error => ({error:error.message}));
    results.push(value);
  }
  const page = targets.find(t => t.url === 'https://example.org/');
  let content;
  if (page) {
    await sleep(1500);
    content = await evaluate(page, `({title:document.title, viewport:[innerWidth,innerHeight],
      darkReaderStyles:document.querySelectorAll('.darkreader').length, privilegedBridge:typeof cefQuery})`);
  }
  let passwordUi;
  const password = results.find(item => item.popup === 'popup/index.html');
  if (page && password) {
    const popup = `chrome-extension://${password.id}/${password.popup}`;
    const nav = await navigate(page, popup).catch(error => ({error:error.message}));
    await sleep(1800);
    passwordUi = {nav, ...(await evaluate(page, `({url:location.href,title:document.title,
      hasLogin:/log in|create account|email address/i.test(document.body?.innerText ?? '')})`).catch(error => ({error:error.message})))};
    await navigate(page, 'https://example.org/').catch(() => {});
  }
  return {workers:results, content, passwordUi};
}
const result = {unpacked: {chrome: await unpacked(chromePort), alloy: await unpacked(alloyPort)}, webStore: {}};
const clean = (await waitForTargets(storePort)).find(t => t.url === 'https://example.org/');
if (!clean) throw new Error('Clean Chrome-style test tab is missing');
const store = [
  ['uBlock Origin Lite', 'ublock-origin-lite/ddkjiahejlhfcafbddmgiahcphecmpfh'],
  ['Bitwarden', 'bitwarden-password-manager/nngceckbapebfimnlniiiahkandclblb'],
  ['Dark Reader', 'dark-reader/eimadpbcbfnmbkopoojfekhnkhdbieeh'],
];
for (const [name, path] of store) {
  const url = `https://chromewebstore.google.com/detail/${path}`;
  const nav = await navigate(clean, url).catch(error => ({error:error.message}));
  const probe = `(() => {
    const buttons = [...document.querySelectorAll('button,[role="button"]')];
    const add = buttons.find(button => /^add to chrome$/i.test((button.innerText || button.getAttribute('aria-label') || '').trim()));
    return {title:document.title, url:location.href, requiresChrome: /Switch to Chrome to install/i.test(document.body?.innerText ?? ''),
      addLabel: add?.innerText ?? null, enabled: add ? !add.disabled && add.getAttribute('aria-disabled') !== 'true' : false,
      storeApi: typeof globalThis.chrome?.webstorePrivate, readyState: document.readyState};
  })()`;
  let before;
  for (let attempt=0; attempt<25; attempt++) {
    await sleep(400);
    before = await evaluate(clean, probe).catch(error => ({error:error.message}));
    if (before.readyState === 'complete' && before.url?.startsWith('https://chromewebstore.google.com/')) break;
  }
  let after;
  if (before?.enabled) {
    await evaluate(clean, `[...document.querySelectorAll('button,[role="button"]')].find(button =>
      /^add to chrome$/i.test((button.innerText || button.getAttribute('aria-label') || '').trim()))?.click()`);
    await sleep(3000);
    after = await evaluate(clean, probe).catch(error => ({error:error.message}));
  }
  result.webStore[name] = {nav, before, after,
    extensionWorkers: (await list(storePort)).filter(t=>t.type === 'service_worker' && t.url.startsWith('chrome-extension:')).map(t=>t.url)};
}
console.log(JSON.stringify(result, null, 2));
