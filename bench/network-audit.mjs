// SPDX-License-Identifier: GPL-3.0-or-later
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { waitForTargets, withTarget } from './cdp.mjs';
import { summarizeAudit } from './summarize-audit.mjs';

const [program, output, idleArgument = '600'] = process.argv.slice(2);
if (!program || !output) throw new Error('Usage: node bench/network-audit.mjs BINARY OUTPUT_JSON [IDLE_SECONDS]');
const idleSeconds = Number(idleArgument);
if (!Number.isSafeInteger(idleSeconds) || idleSeconds < 1) throw new Error('Invalid idle interval');
const profile = await mkdtemp(join(tmpdir(), 'browsella-audit-'));
const raw = join(profile, 'netlog.json');
let served = 0;
const server = createServer((req, res) => {
  if (req.url === '/audit-fixture') served++;
  res.setHeader('Content-Type', 'text/html');
  res.end('<!doctype html><title>Browsella audit fixture</title>');
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const url = `http://127.0.0.1:${server.address().port}/audit-fixture`;
const debug = createServer();
debug.listen(0, '127.0.0.1');
await once(debug, 'listening');
const port = debug.address().port;
await new Promise(resolve => debug.close(resolve));

const args = ['--ozone-platform=x11', `--user-data-dir=${profile}`, `--remote-debugging-port=${port}`,
  `--log-net-log=${raw}`];
const child = spawn(resolve(program), args, {stdio: ['ignore', 'ignore', 'inherit']});
const exit = once(child, 'exit');
try {
  const targets = await waitForTargets(port);
  const page = targets.find(target => target.url === 'about:blank');
  if (!page) throw new Error('Missing initial content tab');
  console.log(`CEF started. Idle for ${idleSeconds}s. Raw NetLog at ${raw}`);
  await sleep(5000);
  await sleep(idleSeconds * 1000);
  await withTarget(page, call => call('Page.navigate', {url}));
  await sleep(5000);
  if (!served) throw new Error('Local browsing fixture was not loaded');
  const window = execFileSync('wmctrl', ['-lp'], {encoding: 'utf8'}).split('\n')
    .map(line => line.trim().split(/\s+/)).find(fields => Number(fields[2]) === child.pid);
  if (!window) throw new Error('Missing X11 window for graceful NetLog shutdown');
  execFileSync('wmctrl', ['-ic', window[0]]);
  const [code] = await Promise.race([exit, sleep(10000).then(() => [-1])]);
  if (code !== 0) throw new Error(`CEF exit status ${code}; NetLog may be incomplete`);
} finally {
  if (child.exitCode === null) child.kill();
  server.close();
}

const result = await summarizeAudit(raw, {idleSeconds, fixtureLoads: served});
await writeFile(output, JSON.stringify(result, null, 2) + '\n');
if (!result.passed) process.exitCode = 1;
