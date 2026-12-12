// SPDX-License-Identifier: GPL-3.0-or-later
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, readFile, readdir, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { performance } from 'node:perf_hooks';

const binary = process.argv[2];
if (!binary) throw new Error('Usage: node bench/baseline.mjs /absolute/path/to/browser');
const server = createServer((req, res) => {
  res.setHeader('Content-Type', 'text/html; charset=utf-8');
  res.end('<!doctype html><title>Bench fixture</title><main><h1>Bench fixture</h1><p>Local document</p></main>');
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const url = `http://127.0.0.1:${server.address().port}`;

async function pss(root) {
  const descendants = new Set([root]);
  const ancestry = await Promise.all((await readdir('/proc')).filter(name => /^\d+$/.test(name)).map(async pid => {
    const status = await readFile(`/proc/${pid}/status`, 'utf8').catch(() => '');
    return [Number(pid), Number(status.match(/^PPid:\s+(\d+)/m)?.[1])];
  }));
  let previousSize;
  do {
    previousSize = descendants.size;
    for (const [pid, parent] of ancestry) if (descendants.has(parent)) descendants.add(pid);
  } while (previousSize !== descendants.size);
  const sizes = await Promise.all([...descendants].map(async pid => {
    try {
      const stats = await readFile(`/proc/${pid}/smaps_rollup`, 'utf8');
      return Number(stats.match(/^Pss:\s+(\d+)/m)[1]);
    } catch (error) {
      if (pid !== root && ['ENOENT', 'ESRCH'].includes(error.code)) return 0;
      throw error;
    }
  }));
  return sizes.reduce((a, b) => a + b, 0);
}

async function measure(count) {
  const profile = await mkdtemp(join(tmpdir(), 'browsella-bench-'));
  const args = ['--ozone-platform=x11', '--no-first-run', '--no-default-browser-check',
    '--remote-debugging-port=0', `--user-data-dir=${profile}`,
    ...Array.from({length: count}, (_, i) => `${url}/${i}`)];
  const start = performance.now();
  const child = spawn(binary, args, {stdio: ['ignore', 'ignore', 'inherit']});
  try {
    while (performance.now() - start < 20_000) {
      if (child.exitCode !== null) throw new Error(`Browser exited with status ${child.exitCode}`);
      const data = await readFile(join(profile, 'DevToolsActivePort'), 'utf8').catch(() => '');
      const port = Number(data.split('\n')[0]);
      if (port) {
        const pages = await fetch(`http://127.0.0.1:${port}/json/list`, {signal: AbortSignal.timeout(1000)})
          .then(response => response.json()).catch(() => []);
        const ready = pages.filter(page => page.type === 'page' && page.title === 'Bench fixture' && page.url.startsWith(url));
        if (ready.length === count) {
          const targetsReadyMs = Math.round(performance.now() - start);
          await sleep(700);
          return {targetsReadyMs, pssKiB: await pss(child.pid)};
        }
      }
      await sleep(25);
    }
    throw new Error(`Timed out waiting for ${count} fixture tabs`);
  } finally {
    if (child.exitCode === null && child.pid) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
    await rm(profile, {force: true, recursive: true, maxRetries: 3});
  }
}

try {
  for (const count of [1, 10, 30]) {
    const runs = [];
    for (let i = 0; i < 10; i++) runs.push(await measure(count));
    console.log(JSON.stringify({tabs: count, runs}));
  }
} finally {
  server.close();
}
