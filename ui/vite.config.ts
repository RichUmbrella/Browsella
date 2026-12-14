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
