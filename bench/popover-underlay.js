// SPDX-License-Identifier: GPL-3.0-or-later
// Usage: (cd ui && npm run build) && node bench/popover-underlay.js ui/dist/assets/style-*.css
// Popover underlay before/after: reproduces the shell's corner pipeline in
// the real built CSS. "before" = old script (crops + flat in --under, under
// the whole card); "after" = new script (--under-crops masked, --under flat).
const { chromium } = require('playwright'); const fs = require('fs'); const path = require('path');
const css = fs.readFileSync(process.argv[2], 'utf8');
(async () => {
  const b = await chromium.launch({ args: ['--no-sandbox'] });
  const results = [];
  for (const theme of ['light', 'night']) for (const pageKind of ['photo', 'white']) for (const kind of ['bookmarks', 'more']) for (const mode of ['before', 'after']) {
    const p = await b.newPage({ viewport: { width: 350, height: 300 }, deviceScaleFactor: 2 });
    const cls = kind === 'more' ? 'chrome-popover more-popover lg-glass' : 'chrome-popover lg-glass';
    await p.setContent(`<!doctype html><html data-surface="popover" data-theme="${theme}"><head><style>${css}</style>
      <style>.chrome-popover{position:fixed;inset:0;width:100vw!important;height:100vh;max-height:none!important}</style></head>
      <body data-theme="${theme}"><div class="browser native"><div class="chrome"><div class="${cls}" data-rim><p style="margin:40px">Bookmarks<br>Example item<br>Another item</p></div></div></div></body></html>`);
    await p.evaluate(({ mode, pageKind }) => {
      const crop = (pos) => { const c = document.createElement('canvas'); c.width = c.height = 48; const g = c.getContext('2d');
        if (pageKind === 'white') { g.fillStyle = '#fff'; g.fillRect(0, 0, 48, 48); }
        else { for (let i = 0; i < 48; i += 6) for (let j = 0; j < 48; j += 6) { g.fillStyle = `hsl(${(i * 7 + j * 13) % 360} 90% 50%)`; g.fillRect(i, j, 6, 6); } }
        return `url(${c.toDataURL()}) ${pos} / 24px 24px no-repeat fixed`; };
      const crops = ['left top', 'right top', 'left bottom', 'right bottom'].map(crop).join(',');
      const flat = document.documentElement.dataset.theme === 'night' ? '#444d59' : '#f6f8fc';
      const s = document.documentElement.style;
      if (mode === 'before') s.setProperty('--under', crops + ',' + flat);
      else { s.setProperty('--under-crops', crops); s.setProperty('--under', flat); }
    }, { mode, pageKind });
    await p.waitForTimeout(100);
    const file = path.join(process.cwd(), `${theme}-${pageKind}-${kind}-${mode}.png`);
    const buf = await p.screenshot({ path: file });
    // Sample: a point inside the card but inside the 24px crop square
    // (corner region), vs the card interior far from corners.
    const px = await p.evaluate(async (src) => {
      const img = new Image(); img.src = src; await img.decode();
      const c = document.createElement('canvas'); c.width = img.width; c.height = img.height; const g = c.getContext('2d'); g.drawImage(img, 0, 0);
      const at = (x, y) => Array.from(g.getImageData(x * 2, y * 2, 1, 1).data.slice(0, 3));
      return { cornerInside: at(20, 22), edgeInside: at(22, 6), interior: at(175, 200), outsideArc: at(1, 1), br: at(328, 278) };
    }, 'data:image/png;base64,' + buf.toString('base64'));
    const d = (a, c) => Math.max(...a.map((v, i) => Math.abs(v - c[i])));
    results.push({ theme, pageKind, kind, mode, cornerVsInterior: Math.max(d(px.cornerInside, px.interior), d(px.edgeInside, px.interior), d(px.br, px.interior)), ...px });
    await p.close();
  }
  await b.close();
  for (const r of results) console.log(`${r.theme.padEnd(5)} ${r.pageKind.padEnd(5)} ${r.kind.padEnd(9)} ${r.mode.padEnd(6)} max corner-vs-interior diff=${String(r.cornerVsInterior).padStart(3)}  outsideArc=${r.outsideArc}`);
})();
