// SPDX-License-Identifier: GPL-3.0-or-later
// Usage: node bench/webapp-matrix.js shell/src/page_traits.rs /tmp/matrix.json
//        BROWSELLA_MATRIX=/tmp/matrix.json cargo test matrix -- --ignored --nocapture
// Local web-app detection matrix: serves fixture sites on two origins, loads
// each in Chromium, runs Browsella's exact probe + Page.getAppManifest.
const http = require('http'); const fs = require('fs'); const path = require('path');
const { chromium } = require('playwright');
const src = fs.readFileSync(process.argv[2], 'utf8');
const PROBE = JSON.parse('"' + src.slice(src.indexOf('const PROBE: &str = "') + 21, src.indexOf('";\n', src.indexOf('const PROBE'))).replace(/\\\n/g, '') + '"');
const png = s => { const b = Buffer.alloc(33); b.write('\x89PNG\r\n\x1a\n', 0, 'latin1'); b.writeUInt32BE(13, 8); b.write('IHDR', 12); b.writeUInt32BE(s, 16); b.writeUInt32BE(s, 20); return b; };
const A = 'http://127.0.0.1:18081', B = 'http://127.0.0.1:18082';
const page = (head, body = '<p>hi</p>') => `<!doctype html><html><head><meta charset=utf-8>${head}</head><body>${body}</body></html>`;
const icons = (...l) => l.map(([s, sz, p, t]) => ({ src: s, sizes: sz, ...(p ? { purpose: p } : {}), ...(t ? { type: t } : {}) }));
const routes = {
  '/gh/': page('<title>GitHub</title><link rel=manifest href="/gh/manifest.json"><link rel=icon href="/fav.png">'),
  '/gh/RichUmbrella/Browsella/issues': page('<title>Issues</title><link rel=manifest href="/gh/manifest.json">'),
  '/gh/manifest.json': { name: 'GitHub', short_name: 'GitHub', start_url: '/gh/', scope: '/gh/', display: 'standalone', theme_color: '#1e2327', icons: icons(['/i/114.png', '114x114'], ['/i/192.png', '192x192'], ['/i/512.png', '512x512']) },
  '/mask/': page('<title>Maskable</title><link rel=manifest href="manifest.webmanifest">'),
  '/mask/manifest.webmanifest': { name: 'Mask App', start_url: '.', display: 'standalone', icons: icons(['/i/512.png', '512x512', 'maskable'], ['/i/192.png', '192x192', 'any']) },
  '/small/': page('<title>Small</title><link rel=manifest href="/small/m.json">'),
  '/small/m.json': { short_name: 'Small', start_url: '/small/', icons: icons(['/i/16.png', '16x16'], ['/i/32.png', '32x32']) },
  '/svg/': page('<title>SVG</title><link rel=manifest href="/svg/m.json">'),
  '/svg/m.json': { name: 'SVG App', start_url: '/svg/', icons: icons(['/i/logo.svg', 'any', null, 'image/svg+xml']) },
  '/apple/': page('<title>Apple Only</title><link rel=apple-touch-icon href="/i/180.png"><link rel=icon href="/fav.png"><meta name=theme-color content="#336699">'),
  '/bare/': page('<title></title>'),
  '/xorigin/': page('<title>CDN</title><link rel=manifest href="' + B + '/cdn/m.json">'),
  '/badjson/': page('<title>Bad JSON</title><link rel=manifest href="/badjson/m.json"><link rel=icon sizes=96x96 href="/i/96.png">'),
  '/badjson/m.json': '{"name": "oops",',
  '/redir/': page('<title>Redirect</title><link rel=manifest href="/redir/old.json">'),
  '/redir/real.json': { name: 'Redirected', start_url: '/redir/', icons: icons(['/i/192.png', '192x192']) },
  '/auth/': page('<title>Login wall</title><link rel=manifest href="/auth/m.json">'),
  '/missing/': page('<title>404 manifest</title><link rel=manifest href="/missing/nope.json"><link rel=apple-touch-icon href="/i/180.png">'),
  '/scoped/mail/': page('<title>Mail</title><link rel=manifest href="/scoped/m.json">'),
  '/scoped/m.json': { name: 'Mail', id: '/?app=mail', start_url: '/scoped/mail/?src=pwa', scope: '/scoped/', icons: icons(['/i/192.png', '192x192']), shortcuts: [{ name: 'Compose', url: '/scoped/mail/compose' }, { name: 'Elsewhere', url: B + '/' }] },
  '/scoped/cal/': page('<title>Calendar</title><link rel=manifest href="/scoped/c.json">'),
  '/scoped/c.json': { name: 'Calendar', id: '/?app=cal', start_url: '/scoped/cal/', scope: '/scoped/', icons: icons(['/i/192.png', '192x192']) },
  '/evilstart/': page('<title>Evil</title><link rel=manifest href="/evilstart/m.json">'),
  '/evilstart/m.json': { name: 'Evil Start', start_url: B + '/phish', icons: icons(['/i/192.png', '192x192']) },
  '/spa/': page('<title>SPA A</title><link rel=manifest href="/spa/a.json">', `<script>setTimeout(()=>{history.pushState({},'', '/spa/b');document.title='SPA B';document.querySelector('link[rel=manifest]').href='/spa/b.json';},300)</script>`),
  '/spa/a.json': { name: 'SPA A', start_url: '/spa/', icons: icons(['/i/192.png', '192x192']) },
  '/spa/b.json': { name: 'SPA B', start_url: '/spa/b', scope: '/spa/', icons: icons(['/i/512.png', '512x512']) },
  '/mono/': page('<title>Mono</title><link rel=manifest href="/mono/m.json">'),
  '/mono/m.json': { name: 'Mono', start_url: '/mono/', icons: icons(['/i/512.png', '512x512', 'monochrome']) },
};
const serve = (port, extra) => http.createServer((q, r) => {
  const u = q.url.split('?')[0];
  if (extra && extra[u]) { const v = extra[u]; r.writeHead(200, { 'content-type': 'application/manifest+json', 'access-control-allow-origin': '*' }); return r.end(JSON.stringify(v)); }
  if (u === '/redir/old.json') { r.writeHead(302, { location: '/redir/real.json' }); return r.end(); }
  if (u === '/auth/m.json') { r.writeHead(401); return r.end('login'); }
  const m = u.match(/^\/i\/(\d+)\.png$/); if (m) { r.writeHead(200, { 'content-type': 'image/png' }); return r.end(png(+m[1])); }
  if (u === '/fav.png') { r.writeHead(200, { 'content-type': 'image/png' }); return r.end(png(16)); }
  if (u === '/i/logo.svg') { r.writeHead(200, { 'content-type': 'image/svg+xml' }); return r.end('<svg xmlns="http://www.w3.org/2000/svg"/>'); }
  const v = routes[u]; if (v === undefined || port !== 18081) { r.writeHead(404); return r.end(); }
  const isHtml = typeof v === 'string' && v.startsWith('<!doctype');
  r.writeHead(200, { 'content-type': isHtml ? 'text/html' : 'application/manifest+json' });
  r.end(typeof v === 'string' ? v : JSON.stringify(v));
}).listen(port, '127.0.0.1');
const sA = serve(18081), sB = serve(18082, { '/cdn/m.json': { name: 'CDN Manifest', start_url: '/xorigin/', icons: icons(['icon.png', '192x192']) } });
(async () => {
  const browser = await chromium.launch({ args: ['--no-sandbox'] });
  const out = [];
  const sites = ['/gh/', '/gh/RichUmbrella/Browsella/issues', '/mask/', '/small/', '/svg/', '/apple/', '/bare/', '/xorigin/', '/badjson/', '/redir/', '/auth/', '/missing/', '/scoped/mail/', '/scoped/cal/', '/evilstart/', '/spa/', '/mono/'];
  for (const s of sites) {
    const p = await browser.newPage(); const cdp = await p.context().newCDPSession(p);
    await p.goto(A + s); if (s === '/spa/') await p.waitForURL('**/spa/b');
    const probe = await p.evaluate(PROBE);
    const m = await cdp.send('Page.getAppManifest').catch(e => ({ error: String(e) }));
    out.push({ site: s, document_url: p.url(), installable_link: probe[0], meta: probe[2], manifest: m.url ? { url: m.url, data: m.data || '', errors: m.errors } : null });
    await p.close();
  }
  await browser.close(); sA.close(); sB.close();
  fs.writeFileSync(process.argv[3], JSON.stringify(out, null, 1));
  console.log('sites', out.length);
})();
