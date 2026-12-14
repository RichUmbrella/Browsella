// SPDX-License-Identifier: GPL-3.0-or-later
import type { BrowserBridge, BrowserState, PerformanceReading } from './bridge';

declare global {
  interface Window {
    cefQuery?: (options: {
      request: string;
      onSuccess: (response: string) => void;
      onFailure: (code: number, error: string) => void;
    }) => void;
  }
}

function query(payload: object): Promise<string> {
  return new Promise((resolve, reject) => window.cefQuery!({
    request: JSON.stringify(payload),
    onSuccess: resolve,
    onFailure: (_, error) => reject(new Error(error)),
  }));
}

export function createCefBridge(): BrowserBridge {
  let state: BrowserState = {
    tabs: [{id: 0, url: 'about:blank'}], activeId: 0, canGoBack: false, canGoForward: false, readable: false,
  };
  let last = '';
  let lists: {rev?: string} = {}; // the large parts, fetched only when the shell's `rev` changes
  const listeners = new Set<() => void>();
  let queue = Promise.resolve();
  const submit = (command: object) => {
    let payload = command;
    if ('type' in command && command.type === 'resize') {
      const resize = command as { type: 'resize'; height: number; overlayHeight?: number; sidebarWidth?: number; sidebarRight?: boolean; sidebarSliding?: boolean };
      payload = {
        type: 'resize',
        height: resize.height,
        ...(resize.overlayHeight === undefined ? {} : { overlay_height: resize.overlayHeight }),
        ...(resize.sidebarWidth === undefined ? {} : { sidebar_width: resize.sidebarWidth }),
        ...(resize.sidebarRight === undefined ? {} : { sidebar_right: resize.sidebarRight }),
        ...(resize.sidebarSliding ? { sidebar_sliding: true } : {}),
      };
    }
    queue = queue.then(async () => {
      const result = await query(payload);
      if (result === '{}') return; // shell Resize fast-path: no state change
      if (result === last) return;
      last = result;
      const parsed = JSON.parse(result) as BrowserState & {passwords?: BrowserState['passwords']; rev?: string};
      if (parsed.rev !== undefined && parsed.rev !== lists.rev) lists = JSON.parse(await query({type: 'lists'}));
      // Full-state replies carry tabs (and would drop the on-demand
      // passwords list); partial replies (getPasswords) merge into it.
      const kept = {passwords: parsed.passwords ?? state.passwords, neverSave: parsed.neverSave ?? state.neverSave, passwordStore: parsed.passwordStore ?? state.passwordStore, passwordStoreBusy: parsed.passwordStoreBusy ?? state.passwordStoreBusy};
      state = Array.isArray(parsed.tabs) ? {...lists, ...parsed, ...kept} : {...state, ...kept};
      listeners.forEach(notify => notify());
    }).catch((error: unknown) => console.warn('Browsella bridge', error));
    return queue;
  };
  // The shell announces changes; this is only a safety net, and a closed menu
  // layer (empty hash) does without it.
  async function refresh() {
    if (document.documentElement.dataset.surface !== 'popover' || location.hash.length > 1 || !last) await submit({type: 'state'});
    if (listeners.size > 0) setTimeout(refresh, 2000);
  }

  globalThis.addEventListener?.('browsella-state', () => void submit({type: 'state'}));

  // App.fit owns layout measurement (including Find, Sidebar, suggestions,
  // tab-menu, and `overlayHeight`); duplicate observers would overwrite it.
  // The popover surface is separately size-to-content.
  return {
    snapshot: () => state,
    subscribe(notify) {
      listeners.add(notify);
      if (listeners.size === 1) void refresh();
      return () => { listeners.delete(notify); };
    },
    dispatch(command) { void submit(command); },
    async articleSource() { return null; },
    async revealPassword(origin, username) {
      try { return (JSON.parse(await query({type: 'revealPassword', origin, username})) as {revealed?: {password: string}}).revealed?.password ?? null; }
      catch { return null; }
    },
    async performance() {
      try { return (JSON.parse(await query({type: 'getPerformance'})) as {performance?: PerformanceReading}).performance ?? null; }
      catch { return null; }
    },
    async tabPreview(id) {
      try { return (JSON.parse(await query({type: 'tabPreview', id})) as {image?: string | null}).image ?? null; }
      catch { return null; }
    },
  };
}
