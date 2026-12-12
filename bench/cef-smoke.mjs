// SPDX-License-Identifier: GPL-3.0-or-later
import assert from 'node:assert/strict';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { waitForTargets, withTarget } from './cdp.mjs';

const [binary, ...style] = process.argv.slice(2);
if (!binary) throw new Error('Usage: node bench/cef-smoke.mjs BINARY [--browsella-style=chrome --browsella-frameless]');
const profile = await mkdtemp(join(tmpdir(), 'browsella-smoke-'));
const server = createServer((_, res) => {
  res.setHeader('Content-Type', 'text/html');
  res.end('<!doctype html><title>CEF smoke fixture</title><h1>Real content tab</h1>');
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const url = `http://127.0.0.1:${server.address().port}/`;
const args = ['--ozone-platform=x11', `--user-data-dir=${profile}`, '--remote-debugging-port=0', ...style];
const child = spawn(resolve(binary), args, {stdio: ['ignore', 'ignore', 'inherit']});
const exit = once(child, 'exit');
let windowPid = child.pid;
try {
  let port;
  for (let attempt = 0; attempt < 100 && !port; attempt++) {
    const data = await readFile(join(profile, 'DevToolsActivePort'), 'utf8').catch(() => '');
    port = Number(data.split('\n')[0]);
    if (!port) await sleep(100);
  }
  const targets = await waitForTargets(port);
  const chrome = targets.find(target => target.url === 'browsella://chrome/');
  const blank = targets.find(target => target.url === 'about:blank');
  assert(blank, 'Initial page target is missing');
  await withTarget(chrome, async call => {
    async function value(expression, awaitPromise = false) {
      const result = await call('Runtime.evaluate', {expression, awaitPromise, returnByValue:true});
      assert(!result.exceptionDetails, JSON.stringify(result.exceptionDetails));
      return result.result.value;
    }
    for (let attempt = 0; attempt < 40; attempt++) {
      if (await value("Boolean(document.querySelector('input[aria-label=\"Smart Search\"]'))")) break;
      await sleep(125);
    }
    const rejected = await value(`new Promise(resolve => cefQuery({
      request: JSON.stringify({type:'navigate',input:'file:///etc/passwd'}),
      onSuccess: () => resolve(false), onFailure: () => resolve(true),
    }))`, true);
    assert.equal(rejected, true, 'Non-web schemes must be rejected by the native bridge');
    await value(`(() => {
      const input = document.querySelector('input[aria-label="Smart Search"]');
      input.value = ${JSON.stringify(url)};
      input.form.requestSubmit();
    })()`);
  });

  let result;
  for (let attempt = 0; attempt < 30; attempt++) {
    result = await withTarget(blank, async call => (await call('Runtime.evaluate', {
      expression: `({title:document.title, viewport:[innerWidth,innerHeight], bridge:typeof cefQuery})`, returnByValue:true,
    })).result.value).catch(() => null);
    if (result?.title === 'CEF smoke fixture' && result.viewport[1] > 0) break;
    await sleep(150);
  }
  assert.equal(result?.title, 'CEF smoke fixture');
  assert(result.viewport.every(length => length > 0));
  assert.equal(result.bridge, 'undefined');

  const version = await fetch(`http://127.0.0.1:${port}/json/version`).then(r => r.json());
  const processes = (await withTarget(version, call => call('SystemInfo.getProcessInfo'))).processInfo;
  windowPid = processes.find(proc => proc.type === 'browser')?.id ?? child.pid;
  const renderers = await Promise.all(processes.filter(proc => proc.type === 'renderer').map(async ({id}) => {
    const status = await readFile(`/proc/${id}/status`, 'utf8');
    return {seccomp: Number(status.match(/^Seccomp:\s+(\d+)/m)?.[1]),
      noNewPrivs: Number(status.match(/^NoNewPrivs:\s+(\d+)/m)?.[1])};
  }));
  assert(renderers.length >= 2, 'Expected renderer processes for chrome and content');
  assert(renderers.every(renderer => renderer.seccomp === 2 && renderer.noNewPrivs === 1));
  console.log(JSON.stringify({style, ...result, rejectedNonWebNavigation: true, renderers}));
} finally {
  const windows = execFileSync('wmctrl', ['-lp'], {encoding:'utf8'}).split('\n')
    .map(line => line.trim().split(/\s+/)).filter(fields => Number(fields[2]) === windowPid);
  for (const [id] of windows) execFileSync('wmctrl', ['-ic', id]);
  const stopped = await Promise.race([exit.then(() => true), sleep(2500).then(() => false)]);
  if (!stopped) {
    child.kill();
    await exit;
  }
  server.close();
  await rm(profile, {recursive:true, force:true, maxRetries:3});
}
