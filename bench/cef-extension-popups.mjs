// SPDX-License-Identifier: GPL-3.0-or-later
import { setTimeout as sleep } from 'node:timers/promises';
import { waitForTargets, withTarget } from './cdp.mjs';

const [chromePort, alloyPort, ubol, bitwarden, darkreader] = process.argv.slice(2);
if (!darkreader) throw new Error('Usage: node bench/cef-extension-popups.mjs CHROME_PORT ALLOY_PORT UBOL_ID BITWARDEN_ID DARK_READER_ID');

const fixtures = [
  ['uBlock Origin Lite', ubol, 'popup.html'],
  ['Bitwarden', bitwarden, 'popup/index.html'],
  ['Dark Reader', darkreader, 'ui/popup/index.html'],
];
const output = {};
for (const [style, port] of [['chrome', chromePort], ['alloy', alloyPort]]) {
  const page = (await waitForTargets(Number(port))).find(t => t.url === 'https://example.org/');
  if (!page) throw new Error(`Missing fixture target for ${style}`);
  const results = {};
  for (const [name, id, file] of fixtures) {
    await withTarget(page, call => call('Page.navigate', {url:`chrome-extension://${id}/${file}`}));
    let result;
    for (let i=0; i<12; i++) {
      await sleep(250);
      result = await withTarget(page, async call => {
        const response = await call('Runtime.evaluate', {awaitPromise:true,returnByValue:true,
          expression:`(async()=>({
            runtime:globalThis.chrome?.runtime?.id ?? null, title:document.title,
            body:document.body?.innerText.slice(0,220) ?? '',
            dnr: typeof globalThis.chrome?.declarativeNetRequest?.getEnabledRulesets === 'function'
              ? await chrome.declarativeNetRequest.getEnabledRulesets() : null
          }))()`});
        return response.result.value;
      }).catch(() => null);
      if (result?.runtime === id && result.body) break;
    }
    results[name] = result;
  }
  await withTarget(page, call => call('Page.navigate', {url:'https://example.org/'}));
  await sleep(1500);
  output[style] = {popupsAsPages: results,
    darkReaderInjection: await withTarget(page, async call =>
      (await call('Runtime.evaluate',{returnByValue:true,
        expression:'({markers:document.querySelectorAll(".darkreader,meta[name=darkreader]").length,title:document.title})'})).result.value)};
}
console.log(JSON.stringify(output,null,2));
