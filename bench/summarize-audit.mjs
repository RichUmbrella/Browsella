// SPDX-License-Identifier: GPL-3.0-or-later
import { readFile, writeFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

const blocklist = (await readFile(new URL('../shell/service-hosts.txt', import.meta.url), 'utf8'))
  .split('\n').filter(line => line && !line.startsWith('#'));

function host(value) {
  try {
    const url = new URL(value.includes('://') ? value : `http://${value}`);
    const name = url.hostname.toLowerCase().replace(/\.$/, '');
    return name === '~notfound' ? null : name;
  } catch {
    return null;
  }
}

function blocklisted(host) {
  return blocklist.some(rule => rule.startsWith('*.') ? host.endsWith(rule.slice(1)) : host === rule);
}

export async function summarizeAudit(path, {idleSeconds, fixtureLoads}) {
  const log = JSON.parse(await readFile(path, 'utf8'));
  const types = Object.fromEntries(Object.entries(log.constants.logEventTypes).map(([k, v]) => [v, k]));
  const browsing = log.events.find(event => /^http:\/\/127\.0\.0\.1:\d+\/audit-fixture$/.test(event.params?.url ?? ''));
  if (!browsing) throw new Error('NetLog did not record the loopback browsing fixture');
  const start = Number(log.events[0].time);
  const phase = time => Number(time) >= Number(browsing.time) ? 'browsing' :
    Number(time) < start + 5000 ? 'startup' : 'idle';
  const makePhase = () => ({
    attempted: new Set(), sent: new Set(), blockedByResolver: new Set(),
    activeSockets: new Set(), failedSockets: new Map(),
  });
  const phases = Object.fromEntries(['startup', 'idle', 'browsing'].map(name => [name, makePhase()]));
  const urls = new Map();
  const socketAttempts = new Map();

  for (const event of log.events) {
    const type = types[event.type];
    const data = event.params ?? {};
    const window = phases[phase(event.time)];
    if (type === 'URL_REQUEST_START_JOB') {
      if (typeof data.url === 'string') {
        const name = host(data.url);
        if (name) {
          urls.set(event.source.id, name);
          window.attempted.add(name);
        }
      } else if (data.net_error === -105) {
        const name = urls.get(event.source.id);
        if (name) window.blockedByResolver.add(name);
      }
    } else if (type === 'HOST_RESOLVER_MANAGER_REQUEST' && typeof data.host === 'string') {
      const name = host(data.host);
      if (name) window.attempted.add(name);
    } else if (type === 'HTTP_TRANSACTION_SEND_REQUEST_HEADERS') {
      const name = urls.get(event.source.id);
      if (name) window.sent.add(name);
    } else if (type === 'TCP_CONNECT_ATTEMPT' || type === 'UDP_CONNECT') {
      const key = `${type}:${event.source.id}`;
      if (typeof data.address === 'string') {
        const address = data.address.startsWith('127.0.0.1:') ? '127.0.0.1:loopback' : data.address;
        socketAttempts.set(key, {address, window});
      } else if (event.phase === log.constants.logEventPhase.PHASE_END) {
        const socket = socketAttempts.get(key);
        if (!socket) continue;
        socketAttempts.delete(key);
        if (data.net_error) socket.window.failedSockets.set(socket.address, data.net_error);
        else socket.window.activeSockets.add(socket.address);
      }
    }
  }

  const results = Object.fromEntries(Object.entries(phases).map(([name, data]) => [name, {
    attemptedHosts: [...data.attempted].sort(),
    sentHttpHosts: [...data.sent].sort(),
    successfulSocketConnects: [...data.activeSockets].sort(),
    failedSocketConnects: Object.fromEntries(data.failedSockets),
    blocklistedAttempts: [...data.attempted].filter(blocklisted).sort(),
    blocklistedResolverRejections: [...data.blockedByResolver].filter(blocklisted).sort(),
    blocklistedContacts: [...data.sent].filter(blocklisted).sort(),
  }]));
  const passed = results.browsing.sentHttpHosts.includes('127.0.0.1') &&
    Object.values(results).every(window =>
      window.blocklistedContacts.length === 0 &&
      window.blocklistedAttempts.every(name => window.blocklistedResolverRejections.includes(name)) &&
      window.sentHttpHosts.every(name => name === '127.0.0.1') &&
      window.successfulSocketConnects.every(address => address === '127.0.0.1:loopback')
    );
  return {idleSeconds, fixtureLoads, source: 'CEF NetLog', passed, phases: results};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [, , raw, output, idle] = process.argv;
  if (!raw || !output || !idle) throw new Error('Usage: node bench/summarize-audit.mjs NETLOG OUTPUT IDLE_SECONDS');
  const result = await summarizeAudit(raw, {idleSeconds: Number(idle), fixtureLoads: 1});
  await writeFile(output, JSON.stringify(result, null, 2) + '\n');
  if (!result.passed) process.exitCode = 1;
}
