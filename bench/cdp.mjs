// SPDX-License-Identifier: GPL-3.0-or-later
import { once } from 'node:events';
import { setTimeout as sleep } from 'node:timers/promises';

export async function waitForTargets(port) {
  for (let attempt = 0; attempt < 100; attempt++) {
    const targets = await fetch(`http://127.0.0.1:${port}/json/list`).then(r => r.json()).catch(() => []);
    if (targets.some(target => target.url === 'browsella://chrome/')) return targets;
    await sleep(100);
  }
  throw new Error('CEF targets did not start');
}

export async function withTarget(target, work) {
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  // A target that accepts the TCP connection but never completes the
  // handshake must not stall the caller forever.
  await Promise.race([
    once(socket, 'open'),
    sleep(5000).then(() => { throw new Error(`CDP socket did not open: ${target.url}`); }),
  ]).catch(error => { socket.close(); throw error; });
  let id = 0;
  const call = (method, params = {}) => new Promise((resolve, reject) => {
    const current = ++id;
    const timer = setTimeout(() => { cleanup(); reject(new Error(`CDP timeout: ${method}`)); }, 10000);
    function cleanup() {
      clearTimeout(timer);
      socket.removeEventListener('message', receive);
    }
    function receive(event) {
      const reply = JSON.parse(event.data);
      if (reply.id !== current) return;
      cleanup();
      if (reply.error) reject(new Error(reply.error.message));
      else resolve(reply.result);
    }
    socket.addEventListener('message', receive);
    socket.send(JSON.stringify({id: current, method, params}));
  });
  try { return await work(call); }
  finally { socket.close(); }
}
