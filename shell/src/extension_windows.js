// SPDX-License-Identifier: GPL-3.0-or-later
// Runs before an extension's own worker, and in its pop-up cards.
// Chromium gives only the first tab a window (the others say -1, and are missing from lists) and knows nothing of the
// cards that stand in for pop-up windows: look-ups of both work here as extensions expect.
(() => {
  const {windows, tabs, action, runtime} = globalThis.chrome ?? {};
  if (!windows?.create || globalThis.__browsellaWindows) return;
  Object.defineProperty(globalThis, '__browsellaWindows', {value: true});
  // Browsella's copy carries a version of its own (see ready_worker).
  const {browsella_version: version, ...manifest} = runtime.getManifest();
  if (version) runtime.getManifest = () => ({...structuredClone(manifest), version});
  const CARD = -7, page = typeof document !== 'undefined';
  const ours = id => id === CARD || (page && id === -1);
  const channel = new BroadcastChannel('browsella-card');
  // Both styles: a callback as the last argument, or a promise.
  const both = run => (...args) => {
    const done = typeof args.at(-1) === 'function' ? args.pop() : null;
    const result = run(...args);
    if (!done) return result;
    result.then(done, error => { console.warn(error); done(); });
  };
  const get = windows.get.bind(windows), current = windows.getCurrent.bind(windows), create = windows.create.bind(windows),
    update = windows.update.bind(windows), remove = windows.remove.bind(windows);
  windows.get = (id, ...rest) => id === -1 || id === CARD ? current(...rest) : get(id, ...rest);
  windows.create = both(async (options = {}) => {
    const url = [options.url].flat()[0];
    // Browsella turns a pop-up window into a card. Wayland has no window role to tell one from a tab,
    // so open it at Browsella's marker address with the real one inside (never loaded).
    const marked = ['popup', 'panel'].includes(options.type) && url
      ? {...options, url: [`https://browsella.invalid/popup-window?u=${encodeURIComponent(new URL(url, runtime.getURL('')).href)}`, ...[options.url].flat().slice(1)]}
      : options;
    const made = await create(marked);
    if (!['popup', 'panel'].includes(options.type) || !url || !new URL(url, runtime.getURL('')).href.startsWith(runtime.getURL(''))) return made;
    return {...made, id: CARD, tabs: made.tabs?.map(tab => ({...tab, id: CARD, windowId: CARD}))};
  });
  windows.remove = both(async id => {
    if (!ours(id)) return remove(id);
    if (page) close(); else channel.postMessage('close');
  });
  windows.update = both(async (id, info) => {
    if (ours(id)) return {...await current(), id: CARD};
    if (!page) return update(id, info);
    // A card asks for "its" window and gets Browsella's: never resize that.
    const {left, top, width, height, state, ...rest} = info;
    return Object.keys(rest).length ? update(id, rest) : current();
  });
  if (tabs?.query) {
    const query = tabs.query.bind(tabs), removeTab = tabs.remove.bind(tabs), getTab = tabs.get.bind(tabs);
    // Chromium lists only the first tab, yet looks up any by id. Ids count up from the window's own and are
    // never used again: walk on from the highest one met. A tab whose address the extension may not see stays out.
    const met = new Set();
    let from = 0, reach = 512;
    // shortcut: a worker that starts after 512 tabs in a row were closed misses the later ones; ask the shell for the ids if that happens
    const others = async (home, own) => {
      const look = id => getTab(id).then(tab => tab, () => null);
      from ||= home;
      for (let end = Math.max(from + reach, own ?? 0); from < end;) {
        const found = (await Promise.all(Array.from({length: Math.min(64, end - from)}, (_, n) => look(from + n + 1)))).filter(Boolean);
        for (const tab of found) met.add(tab.id);
        const last = found.at(-1)?.id;
        if (last) end = Math.max(end, last + 64);
        from += 64;
      }
      reach = 64;
      from = Math.max(home, ...met); // the empty stretch after it may fill up
      const alive = await Promise.all([...met].map(async id => await look(id) ?? void met.delete(id)));
      return alive.filter(tab => tab?.windowId === -1 && tab.id !== own && /^(https?|file|chrome-extension):/.test(tab.url ?? ''));
    };
    const all = async () => {
      const [first, home, own, card] = await Promise.all([query({}), current(), page ? tabs.getCurrent().catch(() => null) : null, action?.getPopup?.({}).catch(() => '')]);
      const found = (await others(home.id, own?.id)).filter(tab => !card || tab.url.split(/[?#]/)[0] !== card.split(/[?#]/)[0]);
      if (!found.length) return first;
      // Shown last is the one on screen. The first tab, once closed, lives on as an empty page.
      const list = [...first, ...found], shown = Math.max(...list.map(tab => tab.lastAccessed ?? 0));
      return list.filter(tab => tab.url !== 'about:blank' || tab.lastAccessed === shown).map((tab, index) => {
        const active = tab.lastAccessed === shown;
        return tab.windowId === -1 || tab.windowId === home.id ? {...tab, windowId: home.id, index, active, highlighted: active, selected: active} : tab;
      });
    };
    const glob = (pattern, text) => new RegExp(`^${pattern.split('*').map(part => part.replace(/[.+?^${}()|[\]\\]/g, '\\$&')).join('.*')}$`).test(text);
    const address = (pattern, url) => {
      if (pattern === '<all_urls>') return /^(https?|file|ftp):/.test(url);
      const [, scheme, host, path] = /^([^:]+):\/\/([^/]*)(\/.*)$/.exec(pattern) ?? [];
      if (!scheme) return glob(pattern, url);
      let at; try { at = new URL(url); } catch { return false; }
      return (scheme === '*' ? /^https?:$/.test(at.protocol) : at.protocol === `${scheme}:`)
        && (host === '*' || (host.startsWith('*.') ? `.${at.hostname}`.endsWith(host.slice(1)) : host === at.host || host === at.hostname))
        && glob(path, at.pathname + at.search);
    };
    tabs.query = both(async (filter = {}) => {
      const {url, title, currentWindow, lastFocusedWindow, windowType, muted, ...same} = filter;
      const wanted = [url ?? []].flat();
      const found = (await all()).filter(tab => (!wanted.length || wanted.some(pattern => address(pattern, tab.url ?? '')))
        && (title === undefined || glob(title, tab.title ?? '')) && (muted === undefined || !!tab.mutedInfo?.muted === muted)
        && currentWindow !== false && lastFocusedWindow !== false && (windowType ?? 'normal') === 'normal'
        && Object.entries(same).every(([key, value]) => value == null || (key === 'windowId' && value < 0) || tab[key] === value));
      if (!wanted.some(pattern => pattern.startsWith('chrome-extension:')) && windowType !== 'popup') return found;
      const matches = at => !wanted.length || wanted.some(pattern => address(pattern, at));
      for (const at of await openCards()) if (matches(at)) found.push({id: CARD, windowId: CARD, index: 0, active: true, highlighted: true, pinned: false, incognito: false, url: at});
      return found;
    });
    tabs.get = both(async id => {
      const tab = await getTab(id);
      return tab.windowId === -1 ? (await all()).find(other => other.id === id) ?? tab : tab;
    });
    tabs.remove = both(async id => {
      const ids = [id].flat(), native = [];
      if (ids.some(ours)) { if (page) close(); else channel.postMessage('close'); }
      // Chromium cannot close a tab it gave no window, so the shell does at this address (never loaded).
      for (const one of ids.filter(one => !ours(one))) {
        if ((await getTab(one)).windowId === -1) await tabs.update(one, {url: 'https://browsella.invalid/close-tab'}); else native.push(one);
      }
      if (native.length) await removeTab(native);
    });
  }
  const openCards = () => page ? Promise.resolve([location.href]) : new Promise(resolve => {
    const urls = [];
    const hear = ({data}) => { if (data?.card) urls.push(data.card); };
    channel.addEventListener('message', hear);
    channel.postMessage('who');
    setTimeout(() => { channel.removeEventListener('message', hear); resolve(urls); }, 60);
  });
  if (page) channel.addEventListener('message', ({data}) => {
    if (data === 'close') close();
    if (data === 'who') channel.postMessage({card: location.href});
  });
  // Chromium cancels a download that belongs to no page, as every download of a worker does, and drops the name an
  // extension gives: the shell starts it from the tab on screen (this address never loads), and Chromium's own event brings its id.
  const {downloads} = globalThis.chrome;
  if (downloads?.download) {
    const native = downloads.download.bind(downloads);
    downloads.download = both(async (options = {}) => {
      const {url, filename = '', saveAs, method = 'GET', headers, body} = options;
      const wanted = new URL(url, runtime.getURL('')).href;
      if (!/^(https?|data|blob|chrome-extension):/.test(wanted)) throw new Error('Invalid URL');
      if (/^[/\\]|(^|[/\\])\.\.?([/\\]|$)/.test(filename)) throw new Error('Invalid filename');
      const at = `https://browsella.invalid/download?${new URLSearchParams({u: wanted, name: filename.split(/[/\\]/).at(-1), ask: saveAs ? 1 : ''})}`;
      // shortcut: a request with its own method or headers, or an address past Chromium's 2 MB limit, still fails as it did; needs a page of the extension's own
      if (method !== 'GET' || headers?.length || body || at.length > 2e6) return native(options);
      return new Promise((resolve, reject) => {
        const end = () => { downloads.onCreated.removeListener(hear); clearTimeout(late); };
        const hear = item => { if (item.url === wanted || item.finalUrl === wanted) { end(); resolve(item.id); } };
        const late = setTimeout(() => { end(); reject(new Error('NETWORK_FAILED')); }, 20000);
        downloads.onCreated.addListener(hear);
        create({type: 'popup', focused: false, url: at}).catch(error => { end(); reject(error); });
      });
    });
  }
  if (action?.openPopup) action.openPopup = both(async () => {
    const url = await action.getPopup({});
    if (!url) throw new Error('Extension does not have a popup on the active tab.');
    await create({type: 'popup', url});
  });
})();
