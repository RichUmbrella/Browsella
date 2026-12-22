import { defineConfig } from 'vite';

export default defineConfig({
  build: {
    // Browsella ships one pinned Chromium (CEF 156): keep the standard
    // `backdrop-filter` instead of letting the CSS minifier emit only the
    // -webkit- prefix, which this Chromium does not support.
    cssTarget: 'chrome120',
    rollupOptions: { input: { index: 'index.html', reader: 'reader.html', popup: 'popup.html' } },
  },
  preview: {
    headers: {
      'Content-Security-Policy': [
        "default-src 'none'",
        "script-src 'self'",
        "style-src 'self'",
        "img-src 'self' data:",
        "connect-src 'self'",
        "base-uri 'none'",
        "frame-ancestors 'none'",
        "form-action 'none'",
        "require-trusted-types-for 'script'",
        "trusted-types dompurify",
      ].join('; '),
    },
  },
  plugins: [{
    // Glisse refits every glass element (rim drawing, backdrop lens) after every render of it. The toolbar
    // re-renders on each shell state update, several per tab action, so all its buttons refit mid-animation.
    // Refit only when the element's own attributes changed; size changes have their own ResizeObserver.
    // Selection lenses follow their children, so they keep refitting every render.
    // shortcut: build-time patch of glisse 1.0.2's dist; drop it if glisse stops refitting per render.
    name: 'browsella-glisse-refit',
    transform(code, id) {
      if (!id.includes('/node_modules/glisse/dist/index.js')) return null;
      const effect = 'useEffect(() => refit.current?.());';
      if (code.split(effect).length !== 2) throw new Error('glisse changed: revisit browsella-glisse-refit');
      return code.replace(effect, `const refitFor = useRef(null);
	useEffect(() => {
		const element = ref.current;
		if (element && !selection) {
			let key = "";
			for (const a of element.attributes) if (a.name !== "style" && a.name !== "data-rim") key += a.name + "=" + a.value + ";";
			if (key === refitFor.current) return;
			refitFor.current = key;
		}
		refit.current?.();
	});`);
    },
  }, {
    // Glisse measures every lens on every frame for as long as one exists: the toolbar never rested (2-3 % of a
    // core at 60 Hz, more on a faster monitor). Once nothing has happened for half a second and no animation
    // runs, wait for the next change; the slow timer catches what gives no sign (a picture finishing).
    name: 'browsella-glisse-rest',
    transform(code, id) {
      if (!id.includes('/node_modules/glisse/dist/index.js')) return null;
      // "ticking = lenses.size ? requestAnimationFrame(tick) : 0;" and the one that runs while nothing was painted.
      const loops = code.split(/(?<=\.size \? )requestAnimationFrame(?=\([\w$]+\) : 0;)|(?<=else ticking\$1 = )requestAnimationFrame(?=\(tick\$1\);)/);
      if (loops.length !== 6) throw new Error('glisse changed: revisit browsella-glisse-rest');
      code = loops.join('nextLook');
      return code + `
let lastChange = 0, slowLook = 0;
const resting = new Set();
function look() {
	clearTimeout(slowLook);
	slowLook = 0;
	for (const tick of resting) requestAnimationFrame(tick);
	resting.clear();
}
function changed() {
	lastChange = performance.now();
	if (resting.size) look();
}
if (typeof document !== "undefined") {
	for (const sign of ["pointermove", "pointerdown", "pointerup", "pointerout", "wheel", "scroll", "keydown", "input", "focusin", "focusout", "transitionrun", "animationstart", "load", "visibilitychange"])
		document.addEventListener(sign, changed, { capture: true, passive: true });
	addEventListener("resize", changed);
	new MutationObserver(changed).observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
}
function nextLook(tick) {
	if (performance.now() - lastChange < 500 || document.getAnimations().some((a) => a.playState === "running")) return requestAnimationFrame(tick);
	resting.add(tick);
	slowLook ||= setTimeout(look, 1000);
	return -2;
}
`;
    },
  }, {
    name: 'browsella-bundled-glisse',
    apply: 'build',
    transformIndexHtml: {
      order: 'post',
      handler(html) {
        // Glisse skips runtime style injection if this element already exists.
        // Vite bundles glisse/styles.css into the entry stylesheet.
        const stylesheet = '<link rel="stylesheet"';
        if (!html.includes(stylesheet)) throw new Error('Missing bundled Glisse stylesheet');
        return html.replace(stylesheet, '<link id="glisse-styles" rel="stylesheet"');
      },
    },
  }],
});
