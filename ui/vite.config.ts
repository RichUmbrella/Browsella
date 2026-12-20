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
