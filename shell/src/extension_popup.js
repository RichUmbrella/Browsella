// SPDX-License-Identifier: GPL-3.0-or-later
// Runs in the extension popup's main frame only. Keep the sampled corner
// backdrop on html and clip the card on body, including while scrolling.
(() => {
  const root = document.documentElement;
  const body = document.body;
  if (!body) return;
  const preferred = __PREFERRED_WIDTH__;
  const style = document.createElement('style');
  style.textContent = `
    html { overflow: hidden !important; background: transparent !important; }
    body {
      margin: 0 !important;
      box-sizing: border-box !important;
      min-height: 0 !important;
      max-height: var(--browsella-height, 100vh) !important;
      overflow-x: hidden !important;
      overflow-y: auto !important;
      scrollbar-width: thin;
      border-radius: 16px !important;
      clip-path: inset(0 round 16px) !important;
      background: linear-gradient(color-mix(in srgb, var(--accent) 30%, transparent) 0 0), var(--browsella-under, transparent) !important;
      box-shadow: inset 0 1px 0 #ffffff33, inset 0 -1px 0 #00000030,
        0 2px 6px #00000033, 0 8px 20px #00000038,
        0 4px 18px color-mix(in srgb,var(--accent) 22%,transparent) !important;
    }
    body[data-browsella-fit] { min-width: var(--browsella-width) !important; }
    ::-webkit-scrollbar:horizontal { height: 0 !important; }
  `;
  (document.head || root).appendChild(style);

  let last = '', growing;
  function measure() {
    if (!innerWidth || !innerHeight) return;
    // Probe at a stable width, independent of a previous narrow window or
    // zoom. A responsive page can wrap normally. Fixed panels may need more.
    const original = root.style.cssText;
    body.removeAttribute('data-browsella-fit');
    body.style.setProperty('zoom', '1', 'important');
    body.style.setProperty('--browsella-height', 'none');
    root.style.setProperty('width', preferred + 'px', 'important');
    // Without a doctype the body fills the window, so it would report the window's own height for ever.
    const quirks = document.compatMode === 'BackCompat', ownHeight = body.style.height;
    if (quirks) body.style.height = 'fit-content';
    const rect = body.getBoundingClientRect();
    const width = Math.max(rect.width, body.scrollWidth + body.offsetWidth - body.clientWidth);
    const height = Math.max(rect.height, body.scrollHeight);
    root.style.cssText = original;
    if (quirks) body.style.height = ownHeight;

    // Let the extension reflow at the real width first. Scale only when the
    // body or a fixed child still overflows, allowing for a vertical gutter.
    body.style.setProperty('--browsella-height', '100vh');
    const available = Math.min(innerWidth, root.clientWidth);
    const gutter = body.offsetWidth - body.clientWidth;
    const needed = Math.max(body.offsetWidth, body.scrollWidth + gutter);
    // A fixed-width body can be narrower than its own controls.
    if (needed > body.offsetWidth) {
      body.style.setProperty('--browsella-width', needed + 'px');
      body.setAttribute('data-browsella-fit', '');
    }
    const scale = needed > available ? (available - 1) / needed : 1;
    if (scale > 0 && scale < 1) {
      body.style.setProperty('zoom', String(scale), 'important');
      body.style.setProperty('--browsella-height', innerHeight / scale + 'px');
    }

    const size = Math.ceil(width) + 'x' + (Math.ceil(height / 2) * 2);
    if (size !== last) {
      last = size;
      // No scrollbar for the moment before the view grows to fit.
      body.style.setProperty('overflow-y', 'hidden', 'important');
      clearTimeout(growing);
      growing = setTimeout(() => body.style.removeProperty('overflow-y'), 200);
      console.log(__REPORT_PREFIX__ + size);
    }
  }
  measure();
  addEventListener('resize', measure);
  addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      window.close();
    }
  }, true);
  const observer = new ResizeObserver(measure);
  observer.observe(root);
  observer.observe(body);
  let scheduled = false;
  new MutationObserver(() => {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => { scheduled = false; measure(); });
  }).observe(body, {childList: true, subtree: true});
  // Extension SPAs often mount their content after the first load event.
  for (const delay of [350, 900, 1800]) setTimeout(measure, delay);
})();
