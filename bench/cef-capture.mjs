// SPDX-License-Identifier: GPL-3.0-or-later
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { waitForTargets, withTarget } from './cdp.mjs';

const [binary, destination] = process.argv.slice(2);
if (!binary || !destination) throw new Error('Usage: node bench/cef-capture.mjs BINARY OUTPUT_DIR');
await mkdir(destination, {recursive:true});
const server = createServer((req, res) => {
  res.setHeader('Content-Type', 'text/html');
  res.end(`<!doctype html><title>${req.url === '/start' ? 'Browser demo' : req.url === '/second' ? 'Search notes' : 'Reading list'}</title>
    <style>body{font:18px system-ui;background:#f4f6fa;color:#182133;margin:0}
    article{margin:12vh auto;max-width:550px;padding:26px}
    h1{font:54px Georgia,serif;margin:0 0 16px}p{line-height:1.6}</style>
    <article><h1>Browser demo</h1><p>A live Chromium page loaded from the local test server.</p></article>`);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const root = `http://127.0.0.1:${server.address().port}`;
const modes = [
  ['alloy', []],
  ['chrome-frameless', ['--browsella-style=chrome']],
  ['chrome-native-toolbar', ['--browsella-style=chrome','--browsella-decorated','--browsella-native-toolbar']],
];
const evidence = {};
try {
  for (const [name, options] of modes) {
    const profile = await mkdtemp(join(tmpdir(), 'browsella-capture-'));
    const child = spawn(resolve(binary), ['--ozone-platform=x11', `--user-data-dir=${profile}`,
      '--remote-debugging-port=0', ...options, `${root}/start`, `${root}/second`, `${root}/third`],
    {stdio:['ignore','ignore','inherit']});
    const exit = once(child, 'exit');
    try {
      let port;
      for (let attempt=0; attempt<100 && !port; attempt++) {
        port = Number((await readFile(join(profile, 'DevToolsActivePort'), 'utf8').catch(() => '')).split('\n')[0]);
        if (!port) await sleep(100);
      }
      assert(port, 'Missing browser debugger port');
      const targets = await waitForTargets(port);
      const chrome = targets.find(t => t.url === 'browsella://chrome/');
      await sleep(600);
      const [id] = execFileSync('wmctrl', ['-lp'], {encoding:'utf8'}).split('\n')
        .map(line => line.trim().split(/\s+/)).find(fields => Number(fields[2]) === child.pid);
      execFileSync('wmctrl', ['-ia', id]);
      execFileSync('wmctrl', ['-ir', id, '-e', '0,80,80,1090,750']);
      await sleep(600);
      const react = await withTarget(chrome, async call => {
        return (await call('Runtime.evaluate', {returnByValue:true, expression:`(() => {
          const nav = document.querySelector('[aria-label="Tabs"]');
          const controls = document.querySelector('[aria-label="Window controls"]');
          const strip = document.querySelector('.tab-row');
          const close = document.querySelector('[aria-label="Close window"]');
          const tabs = [...document.querySelectorAll('.tab')].map(tab => tab.getBoundingClientRect().width);
          return {tabCount: tabs.length, tabWidths: tabs, hasHorizontalOverflow: nav.scrollWidth > nav.clientWidth,
            controlsSameRow: controls ? Math.abs(controls.getBoundingClientRect().y - strip.getBoundingClientRect().y) < 7 : null,
            shallowClose: close ? close.getBoundingClientRect().height < 33 : null};
        })()`})).result.value;
      });
      assert.equal(react.tabCount, 3);
      assert(react.tabWidths.every(width => width >= 40), 'Tabs must have visible width');
      assert.equal(react.hasHorizontalOverflow, false);
      if (!options.includes('--browsella-decorated')) {
        assert.equal(react.controlsSameRow, true);
        assert.equal(react.shallowClose, true);
      }
      const page = targets.find(t => t.url === `${root}/start`);
      const content = await withTarget(page, async call =>
        (await call('Runtime.evaluate',{returnByValue:true, expression: '({height:innerHeight,title:document.title})'})).result.value);
      assert(content.height > 300);
      const frameHints = execFileSync('xprop', ['-id', id, '_NET_FRAME_EXTENTS', '_MOTIF_WM_HINTS'], {encoding:'utf8'}).trim();
      execFileSync('import', ['-frame', '-window', id, join(destination, name + '.png')]);
      evidence[name] = {options, ...react, content, frameHints};
      if (!options.includes('--browsella-decorated')) {
        await withTarget(chrome, call => call('Runtime.evaluate', {expression: 'document.querySelector("[aria-label=\\"Close window\\"]").click()'}));
      } else {
        execFileSync('wmctrl', ['-ic', id]);
      }
      const [status] = await Promise.race([exit, sleep(4500).then(() => [-1])]);
      assert.equal(status, 0, 'Window close did not shut down cleanly');
    } finally {
      if (child.exitCode === null && child.signalCode === null) {
        child.kill();
        await exit;
      }
      await rm(profile, {recursive:true, force:true, maxRetries:3});
    }
  }
} finally {
  server.close();
}
await writeFile(join(destination,'window-layout.json'), JSON.stringify(evidence,null,2)+'\n');
