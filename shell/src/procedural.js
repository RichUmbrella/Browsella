// Applies adblock-rust's procedural and action filters (uBO `:has-text`, `:upward`, `:style`, `:remove()`, ...).
// P: [{selector:[{type,arg}], action?:{type,arg}}]; s: the page's hiding stylesheet, for filters plain CSS can do.
(P, s) => {
  if (!P.length) return;
  const text = arg => {
    const m = /^\/(.*)\/([imsu]*)$/s.exec(arg);
    if (m) { try { const r = new RegExp(m[1], m[2]); return v => r.test(v); } catch (e) { return () => false; } }
    return v => v.includes(arg);
  };
  // `name: value` (matches-css) or `name="value"` (matches-attr); either side may be a /regex/.
  const pair = (arg, sep) => {
    const at = arg.indexOf(sep);
    if (at < 0) return [text(arg.trim()), () => true];
    const unquote = v => v.trim().replace(/^"(.*)"$/s, '$1');
    return [text(unquote(arg.slice(0, at))), text(unquote(arg.slice(at + 1)))];
  };
  const kids = (el, sel) => { try { return [...el.querySelectorAll(':scope ' + sel)]; } catch (e) { return []; } };
  const op = ({ type, arg }) => {
    switch (type) {
      case 'css-selector': {
        const sel = arg.trimStart(), lead = sel[0];
        if (lead === '+' || lead === '~') {
          const rest = sel.slice(1).trim();
          return els => els.flatMap(el => {
            const out = [];
            for (let n = el.nextElementSibling; n; n = lead === '+' ? null : n.nextElementSibling) { try { if (n.matches(rest)) out.push(n); } catch (e) {} }
            return out;
          });
        }
        if (lead === '>' || arg[0] === ' ') return els => els.flatMap(el => kids(el, sel));
        return els => els.filter(el => { try { return el.matches(arg); } catch (e) { return false; } });
      }
      case 'has-text': { const t = text(arg); return els => els.filter(el => t(el.textContent)); }
      case 'min-text-length': { const n = +arg; return els => els.filter(el => el.textContent.length >= n); }
      case 'matches-path': { const t = text(arg); return els => t(location.pathname + location.search) ? els : []; }
      case 'matches-attr': {
        const [name, value] = pair(arg, '=');
        return els => els.filter(el => [...el.attributes].some(a => name(a.name) && value(a.value)));
      }
      case 'matches-css': case 'matches-css-before': case 'matches-css-after': {
        const [name, value] = pair(arg, ':'), pseudo = type === 'matches-css' ? null : '::' + type.slice(12);
        return els => els.filter(el => { const cs = getComputedStyle(el, pseudo); for (const p of cs) if (name(p) && value(cs.getPropertyValue(p))) return true; return false; });
      }
      case 'upward': {
        const n = +arg;
        if (n >= 1) return els => els.map(el => { for (let i = 0; i < n && el; i++) el = el.parentElement; return el; }).filter(Boolean);
        return els => els.map(el => { try { return el.parentElement && el.parentElement.closest(arg); } catch (e) { return null; } }).filter(Boolean);
      }
      case 'xpath': return els => els.flatMap(el => {
        const out = [];
        try { const r = document.evaluate(arg, el, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null); for (let i = 0; i < r.snapshotLength; i++) if (r.snapshotItem(i).nodeType === 1) out.push(r.snapshotItem(i)); } catch (e) {}
        return out;
      });
    }
    return () => [];
  };
  const style = decls => decls.split(';').map(d => { const at = d.indexOf(':'); return at < 0 ? null : [d.slice(0, at).trim(), d.slice(at + 1).replace(/!\s*important\s*$/, '').trim()]; }).filter(d => d && d[0]);
  // adblock-rust (built without its CSS parser) hands procedural selectors over whole: split
  // `div:has-text(x) > a:upward(2)` into css-selector and operator steps at the top level.
  const NAMES = { 'has-text': 1, '-abp-contains': 'has-text', 'contains': 'has-text', 'upward': 1, 'xpath': 1, 'min-text-length': 1,
    'matches-css': 1, 'matches-css-before': 1, 'matches-css-after': 1, 'matches-attr': 1, 'matches-path': 1, 'watch-attr': 1 };
  const split = sel => {
    const out = [];
    let css = '', depth = 0, quote = '';
    for (let i = 0; i < sel.length; i++) {
      const c = sel[i];
      if (c === '\\') { css += c + (sel[++i] ?? ''); continue; }
      if (quote) { if (c === quote) quote = ''; css += c; continue; }
      if (c === '"' || c === "'") quote = c;
      else if (c === '(' || c === '[') depth++;
      else if (c === ')' || c === ']') depth--;
      else if (c === ':' && depth === 0) {
        const m = /^:([-a-z]+)\(/.exec(sel.slice(i));
        const name = m && NAMES[m[1]] && (NAMES[m[1]] === 1 ? m[1] : NAMES[m[1]]);
        if (name) {
          let j = i + m[0].length, d = 1;
          for (; j < sel.length && d; j++) { if (sel[j] === '\\') j++; else if (sel[j] === '(') d++; else if (sel[j] === ')') d--; }
          if (css) out.push({ type: 'css-selector', arg: css });
          if (name !== 'watch-attr') out.push({ type: name, arg: sel.slice(i + m[0].length, j - 1) });
          css = ''; i = j - 1; continue;
        }
      }
      css += c;
    }
    if (css) out.push({ type: 'css-selector', arg: css });
    return out;
  };
  const rules = [];
  for (const f of P) {
    const ops = (f.selector || []).flatMap(o => o.type === 'css-selector' ? split(o.arg) : [o]), action = f.action || { type: 'hide' };
    if (!ops.length) continue;
    // A plain selector with a style needs no script: it goes in the stylesheet and applies before the first paint.
    if (ops.length === 1 && ops[0].type === 'css-selector' && action.type === 'style') {
      try { s.insertRule(`${ops[0].arg}{${style(action.arg).map(([p, v]) => `${p}:${v}!important`).join(';')}}`, s.cssRules.length); continue; } catch (e) {}
    }
    // `:matches-path()` first (uBO allows it) starts from the whole document.
    const start = ops[0].type === 'css-selector' ? ops.shift().arg : ':root';
    const css = ops.findIndex(o => o.type === 'css-selector');
    if (start === ':root' && css >= 0 && !/^[\s>+~]/.test(ops[css].arg)) ops[css] = { type: 'css-selector', arg: ' ' + ops[css].arg };
    rules.push({ start, steps: ops.map(op), action });
  }
  if (!rules.length) return;
  const done = new WeakMap();
  const apply = (el, a) => {
    const seen = done.get(el) || new Set();
    // Attributes and classes can come back; hiding and styles stay put.
    if ((a.type === 'hide' || a.type === 'style') && seen.has(a)) return;
    seen.add(a); done.set(el, seen);
    switch (a.type) {
      case 'hide': el.style.setProperty('display', 'none', 'important'); break;
      case 'style': for (const [p, v] of style(a.arg)) el.style.setProperty(p, v, 'important'); break;
      case 'remove': el.remove(); break;
      case 'remove-attr': el.removeAttribute(a.arg); break;
      case 'remove-class': for (const c of a.arg.split('|')) el.classList.remove(c.trim()); break;
    }
  };
  const run = () => {
    for (const r of rules) {
      let els;
      try { els = [...document.querySelectorAll(r.start)]; } catch (e) { continue; }
      for (const step of r.steps) { if (!els.length) break; els = step(els); }
      for (const el of new Set(els)) apply(el, r.action);
    }
  };
  // Runs at most once a frame while the page changes; time spent is capped so a busy page stays smooth.
  let queued = false, spent = 0;
  const later = () => { if (queued) return; queued = true; (spent > 50 ? setTimeout : requestAnimationFrame)(() => { queued = false; const t = performance.now(); run(); spent = spent * 0.9 + (performance.now() - t); }, 200); };
  new MutationObserver(later).observe(document, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['class', 'id'] });
  document.addEventListener('DOMContentLoaded', run);
  later();
}
