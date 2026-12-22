// SPDX-License-Identifier: GPL-3.0-or-later
// Finishes a new profile's welcome screen. It covers the page: until then every tab is hidden, and pages act as in the background.
// Also a command: node bench/skip-setup.mjs <debugging port>
export async function skipSetup(port) {
  for (let i = 0; i < 40; i++) {
    const ui = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json().catch(() => [])).find(t => /^browsella:\/\/chrome\/(index\.html)?$/.test(t.url));
    if (!ui) { await new Promise(r => setTimeout(r, 150)); continue; }
    const ws = new WebSocket(ui.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r);
    await new Promise(r => { ws.onmessage = r; ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: "localStorage.setItem('setup-done','1');location.reload()" } })); });
    ws.close(); await new Promise(r => setTimeout(r, 1500)); return;
  }
  throw new Error('the toolbar did not load');
}
if (process.argv[1]?.endsWith('skip-setup.mjs')) { await skipSetup(process.argv[2]); process.exit(); }
