// SPDX-License-Identifier: GPL-3.0-or-later
import { GROUP_COLORS, type Bookmark, type BrowserBridge, type BrowserState, type TabGroup, type Workspace } from './bridge';

const articleUrl = 'https://fieldnotes.example/the-tidal-forest';
const article = `<html lang="en"><head><title>The tidal forest</title></head><body><article>
<h1>The tidal forest</h1><p class="byline">Maya Chen</p>
<p>At low tide, a narrow path crosses the eelgrass meadow. On winter mornings the water is clear enough to follow the marks left by crabs as they slip back into the channels.</p>
<p>These shallow forests slow waves, shelter young fish, and hold carbon in roots threaded through the mud. Each incoming tide reshapes the quiet network of channels along the shore.</p>
<h2>Below the surface</h2><p>Biologists return at the same hour each month, measuring the height of the grasses and noting the animals that live among them. Over years, those observations reveal changes that are impossible to see from a single walk along the beach.</p>
<p>Restoring a meadow begins with protecting the existing plants. Then, where the water and sediment are suitable, volunteers plant seeds gathered from nearby beds and monitor the new shoots through their first winter.</p>
</article></body></html>`;

export function createMockBridge(): BrowserBridge {
  let nextId = 3;
  let activeId = 2;
  let tabs = [
    {id: 1, entries: ['browsella://start'], index: 0, pinned: false, muted: false, group: null as number | null},
    {id: 2, entries: [articleUrl], index: 0, pinned: false, muted: false, group: null as number | null},
  ];
  let groups: TabGroup[] = [];
  // ?spaces starts with a second workspace (local tests only).
  const workspaces: Workspace[] = typeof location !== 'undefined' && new URLSearchParams(location.search).has('spaces') ? [{id: 1, name: 'Work'}] : [];
  const inSpace = new Map<number, number>();
  const spaceOf = (id: number) => inSpace.get(id) ?? 0;
  // A made-up login so Settings → Passwords has something to show in local tests.
  let logins = [{origin: 'https://fieldnotes.example', username: 'reader@fieldnotes.example', password: 'tide-pool-42'},
    {origin: 'https://fieldnotes.example', username: 'guest', password: 'low-water-7'}];
  let neverSave: string[] = [];
  // Like the shell: empty groups go, a group's tabs stay together after its first tab.
  const tidy = () => {
    groups = groups.filter(g => tabs.some(t => t.group === g.id));
    const order: typeof tabs = [];
    for (const tab of tabs) if (!order.includes(tab)) order.push(...(tab.group == null ? [tab] : tabs.filter(t => t.group === tab.group)));
    tabs = order;
  };
  let closedTabs: string[] = [];
  let performanceSaver = typeof location !== 'undefined' && new URLSearchParams(location.search).has('saver'); // ?saver: local tests only
  let passwordManagerOff = false;
  let bookmarks: Bookmark[] = [];
  let fillOffer = typeof location !== 'undefined' && new URLSearchParams(location.search).has('fillask');
  let askParam = typeof location !== 'undefined' ? new URLSearchParams(location.search).get('ask') : null;
  // Site permission decisions per origin, as the shell keeps them.
  const sitePermissions = new Map<string, Record<string, 'allow' | 'deny'>>(
    typeof location !== 'undefined' && new URLSearchParams(location.search).has('perms') ? [['https://one.example', {clipboard: 'allow'}]] : []); // ?perms: local tests only
  const origin = (url: string) => { try { return new URL(url).origin; } catch { return ''; } };
  const listeners = new Set<() => void>();
  const active = () => tabs.find(tab => tab.id === activeId)!;
  const currentUrl = () => active().entries[active().index];
  const snapshot = (): BrowserState => ({
    tabs: tabs.map(tab => ({id: tab.id, url: tab.entries[tab.index], pinned: tab.pinned, muted: tab.muted, group: tab.group, workspace: spaceOf(tab.id)})),
    workspaces, workspace: spaceOf(activeId),
    groups: groups.map(g => ({...g})),
    passwords: logins.map(({origin, username}) => ({origin, username})),
    neverSave: [...neverSave],
    passwordStore: 'keyring',
    activeId,
    downloadsDir,
    performanceSaver,
    passwordManagerOff,
    sitePermissions: {...sitePermissions.get(origin(currentUrl()))},
    bookmarks: [...bookmarks],
    canReopenClosed: closedTabs.length > 0,
    canGoBack: active().index > 0,
    canGoForward: active().index < active().entries.length - 1,
    readable: currentUrl() === articleUrl,
    // Preview of an installed app window: ?app=Name (local tests only).
    appName: typeof location !== 'undefined' ? new URLSearchParams(location.search).get('app') : null,
    // ?fillask: the fill offer for the saved logins (local tests only; the pop-up layer draws it).
    ask: fillOffer ? {id: 1, type: 'fillPassword', site: 'fieldnotes.example', usernames: logins.map(l => l.username)}
      // ?ask=external: that card, for tests.
      : askParam === 'external' ? {id: 1, type: 'external', site: 'fieldnotes.example', scheme: 'mailto', app: 'Mail'}
      : askParam === 'savepassword' ? {id: 1, type: 'savePassword', site: 'accounts.a-rather-long-name.fieldnotes.example', username: 'a.very.long.username.indeed@fieldnotes.example', stored: 'keyring'}
      : askParam === 'signin' ? {id: 1, type: 'signIn', site: 'intranet.example', realm: 'Staff area', proxy: false}
      : askParam === 'crashed' ? {id: 1, type: 'crashed'} : undefined,
    // ?ask=permission: a camera request waiting in the toolbar.
    permission: askParam === 'permission' ? {id: 'p1', origin: 'https://one.example', kind: 'camera'} : null,
  });
  let downloadsDir: string | null = null;
  let state = snapshot();

  return {
    snapshot: () => state,
    subscribe(notify) {
      listeners.add(notify);
      return () => listeners.delete(notify);
    },
    dispatch(command) {
      const tab = active();
      switch (command.type) {
        case 'answer':
          if (askParam && command.id === 1) { document.documentElement.dataset.answered = command.ok ? (askParam === 'signin' ? `${command.text}:${command.secret}` : `open ${command.item}`) : 'cancel'; askParam = null; }
          if (fillOffer && command.id === 1) {
            // What was chosen, for tests: a username, or "not now".
            document.documentElement.dataset.filled = command.ok && command.item > 0 ? logins[command.item - 1]?.username ?? '' : 'not now';
            fillOffer = false;
          }
          break;
        case 'resolvePermission': if (askParam === 'permission') askParam = null; break;
        case 'setPasswordManager': passwordManagerOff = !command.enabled; break;
        case 'setPerformanceSaver': performanceSaver = command.enabled; break;
        case 'setSitePermission': {
          const site = {...sitePermissions.get(origin(currentUrl()))};
          if (command.decision) site[command.kind] = command.decision; else delete site[command.kind];
          sitePermissions.set(origin(currentUrl()), site);
          break;
        }
        case 'newTab':
          activeId = nextId++;
          tabs.push({id: activeId, entries: ['browsella://start'], index: 0, pinned: false, muted: false, group: null});
          break;
        case 'activate':
          if (tabs.some(item => item.id === command.id)) activeId = command.id;
          break;
        case 'close': {
          const index = tabs.findIndex(item => item.id === command.id);
          if (index === -1) return;
          const closing = tabs[index];
          const url = closing.entries[closing.index];
          if (url && !url.startsWith('browsella://') && url !== 'about:blank') closedTabs.push(url);
          tabs = tabs.filter(item => item.id !== command.id);
          if (tabs.length === 0) {
            tabs.push({id: nextId++, entries: ['browsella://start'], index: 0, pinned: false, muted: false, group: null});
          }
          if (activeId === command.id) activeId = tabs[Math.min(index, tabs.length - 1)].id;
          tidy();
          break;
        }
        case 'reopenClosedTab': {
          const url = closedTabs.pop();
          if (!url) return;
          const id = nextId++;
          const index = tabs.findIndex(item => item.id === activeId);
          tabs.splice(index + 1, 0, {id, entries: [url], index: 0, pinned: false, muted: false, group: null});
          activeId = id;
          break;
        }
        case 'duplicateTab': {
          const index = tabs.findIndex(item => item.id === command.id);
          if (index === -1) return;
          const src = tabs[index];
          const id = nextId++;
          tabs.splice(index + 1, 0, {id, entries: [src.entries[src.index]], index: 0, pinned: false, muted: false, group: null});
          activeId = id;
          break;
        }
        case 'closeOthers': {
          const kept = tabs.find(item => item.id === command.id);
          if (!kept) return;
          for (const item of tabs) {
            if (item.id === command.id) continue;
            const url = item.entries[item.index];
            if (url && !url.startsWith('browsella://') && url !== 'about:blank') closedTabs.push(url);
          }
          tabs = [kept];
          activeId = kept.id;
          break;
        }
        case 'setMuted': {
          const target = tabs.find(item => item.id === command.id);
          if (target) target.muted = command.muted;
          break;
        }
        case 'navigate': {
          const input = command.input.trim();
          if (!input) return;
          tab.entries = [...tab.entries.slice(0, tab.index + 1), input];
          tab.index++;
          break;
        }
        case 'back':
          tab.index = Math.max(0, tab.index - 1);
          break;
        case 'forward':
          tab.index = Math.min(tab.entries.length - 1, tab.index + 1);
          break;
        case 'newTabAt': {
          const id = nextId++;
          const index = tabs.findIndex(item => item.id === activeId);
          tabs.splice(index + 1, 0, {id, entries: ['browsella://start'], index: 0, pinned: false, muted: false, group: null});
          activeId = id;
          break;
        }
        case 'closeLeft': {
          const index = tabs.findIndex(item => item.id === activeId);
          if (index <= 0) return;
          tabs = tabs.slice(index);
          activeId = tabs[0].id;
          break;
        }
        case 'cycle': {
          const n = tabs.length;
          if (n < 2) return;
          const index = tabs.findIndex(item => item.id === activeId);
          const next = command.direction === 'next' ? (index + 1) % n : (index + n - 1) % n;
          activeId = tabs[next].id;
          break;
        }
        case 'reload':
          break;
        case 'pin': {
          const tab = tabs.find(item => item.id === command.id);
          if (tab) { tab.pinned = command.pinned; if (tab.pinned) tab.group = null; }
          tidy();
          break;
        }
        case 'editPassword': {
          const login = logins.find(l => l.origin === command.origin && l.username === command.username);
          if (!login) return;
          // Like the shell: never two logins with one username on a site.
          if (command.newUsername !== undefined && command.newUsername !== login.username
            && logins.some(l => l.origin === login.origin && l.username === command.newUsername)) return;
          if (command.newUsername !== undefined) login.username = command.newUsername;
          if (command.password) login.password = command.password;
          break;
        }
        case 'addPassword': {
          // Like the shell: an https site, a password, and one login per username on a site.
          let origin = '';
          try { const url = new URL(command.site.includes('://') ? command.site.trim() : `https://${command.site.trim()}`); if (url.protocol === 'https:') origin = url.origin; } catch { /* not a site */ }
          if (!origin || !command.password || logins.some(l => l.origin === origin && l.username === command.username)) return;
          logins.push({origin, username: command.username, password: command.password});
          break;
        }
        case 'deletePassword':
          logins = logins.filter(l => !(l.origin === command.origin && l.username === command.username));
          break;
        case 'clearCopiedPassword':
          void navigator.clipboard.readText().then(copied => setTimeout(async () => {
            if (await navigator.clipboard.readText() === copied) await navigator.clipboard.writeText(' ');
          }, 30_000));
          break;
        case 'forgetNeverSave':
          neverSave = neverSave.filter(o => o !== command.origin);
          break;
        case 'closeActive':
          if (!tab.pinned) { this.dispatch({type: 'close', id: tab.id}); return; }
          activeId = tabs.find(item => !item.pinned)?.id ?? activeId;
          break;
        case 'newGroup': {
          const target = tabs.find(item => item.id === command.id);
          if (!target || target.pinned) return;
          const id = Math.max(0, ...groups.map(g => g.id)) + 1;
          groups.push({id, name: '', color: GROUP_COLORS.find(c => !groups.some(g => g.color === c)) ?? 'grey', collapsed: false});
          target.group = id;
          tidy();
          break;
        }
        case 'setGroup': {
          const target = tabs.find(item => item.id === command.id);
          if (target && !target.pinned) target.group = groups.some(g => g.id === command.group) ? command.group! : null;
          tidy();
          break;
        }
        case 'updateGroup': {
          const group = groups.find(g => g.id === command.group);
          if (!group) return;
          if (command.name !== undefined) group.name = command.name.trim().slice(0, 40);
          if (command.color) group.color = command.color;
          if (command.collapsed !== undefined) group.collapsed = command.collapsed;
          break;
        }
        case 'ungroup':
          tabs.forEach(item => { if (item.group === command.group) item.group = null; });
          tidy();
          break;
        case 'closeGroup':
          for (const item of tabs.filter(t => t.group === command.group)) this.dispatch({type: 'close', id: item.id});
          return;
        case 'switchWorkspace': {
          const target = tabs.find(t => spaceOf(t.id) === command.id);
          if (target) { activeId = target.id; break; }
          activeId = nextId++;
          tabs.push({id: activeId, entries: ['browsella://start'], index: 0, pinned: false, muted: false, group: null});
          inSpace.set(activeId, command.id);
          break;
        }
        case 'moveToWorkspace':
          inSpace.set(command.tab, command.workspace);
          break;
        case 'setDownloadsDir':
          downloadsDir = command.dir.trim() || null;
          break;
        case 'toggleBookmark': {
          const url = command.url.trim();
          if (!url || url.startsWith('browsella://') || url === 'about:blank') return;
          const idx = bookmarks.findIndex(b => b.url === url);
          if (idx >= 0) bookmarks.splice(idx, 1);
          else bookmarks.push({ url, title: command.title?.trim() || url });
          break;
        }
        case 'editBookmark': {
          const bookmark = bookmarks.find(b => b.url === command.url);
          if (!bookmark) return;
          if (command.title?.trim()) bookmark.title = command.title.trim();
          if (command.folder !== undefined) bookmark.folder = command.folder.trim() || undefined;
          break;
        }
        case 'moveBookmark': {
          const at = bookmarks.findIndex(b => b.url === command.url);
          if (at < 0) return;
          const same = (b: Bookmark) => (b.folder ?? '') === (bookmarks[at].folder ?? '');
          const before = bookmarks.slice(0, at).map(same);
          const to = command.by < 0 ? before.lastIndexOf(true) : bookmarks.findIndex((b, i) => i > at && same(b));
          if (to >= 0) [bookmarks[at], bookmarks[to]] = [bookmarks[to], bookmarks[at]];
          break;
        }
        case 'removeBookmark': {
          const url = command.url.trim();
          bookmarks = bookmarks.filter(b => b.url !== url);
          break;
        }
      }
      state = snapshot();
      listeners.forEach(notify => notify());
    },
    async articleSource() {
      return currentUrl() === articleUrl ? article : null;
    },
    async tabPreview() { return null; },
    async performance() {
      return {processes: [{pid: 1, kind: 'Browser', pssKib: 182_000, rssKib: 240_000, cpu: 1.5}, {pid: 2, kind: 'Pages', pssKib: 96_000, rssKib: 150_000, cpu: 0.4},
        {pid: 3, kind: 'Graphics', pssKib: 64_000, rssKib: 120_000, cpu: 2.1}],
        tabs: state.tabs.map((t, i) => ({id: t.id, frozen: false, jsHeapBytes: (i + 3) * 1_500_000}))};
    },
    async revealPassword(origin, username) {
      return logins.find(l => l.origin === origin && l.username === username)?.password ?? null;
    },
  };
}
