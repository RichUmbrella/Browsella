// SPDX-License-Identifier: GPL-3.0-or-later
// Runs before an extension's own worker, and in its pop-up cards.
// Chromium gives only the first tab a window (the others say -1) and knows nothing of the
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
    const query = tabs.query.bind(tabs), removeTab = tabs.remove.bind(tabs);
    tabs.query = both(async (filter = {}) => {
      const found = await query(filter);
      const wanted = [filter.url ?? []].flat();
      if (!wanted.some(pattern => pattern.startsWith('chrome-extension:')) && filter.windowType !== 'popup') return found;
      const matches = url => !wanted.length || wanted.some(pattern =>
        new RegExp(`^${pattern.split('*').map(part => part.replace(/[.+?^${}()|[\]\\]/g, '\\$&')).join('.*')}$`).test(url));
      for (const url of await openCards()) if (matches(url)) found.push({id: CARD, windowId: CARD, index: 0, active: true, highlighted: true, pinned: false, incognito: false, url});
      return found;
    });
    tabs.remove = both(async id => {
      if (![id].flat().some(ours)) return removeTab(id);
      if (page) close(); else channel.postMessage('close');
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
  if (action?.openPopup) action.openPopup = both(async () => {
    const url = await action.getPopup({});
    if (!url) throw new Error('Extension does not have a popup on the active tab.');
    await create({type: 'popup', url});
  });
})();
