// SPDX-License-Identifier: GPL-3.0-or-later
import { useRef, useState } from 'react';
import { Glass } from 'glisse';
import { Home, Pin, VolumeX, X } from 'lucide-react';
import type { BrowserBridge, Tab, TabGroup } from './bridge';
import { useTabMotion } from './motion';

export const isStartUrl = (url: string) => url === 'about:blank' || url.replace(/\/+$/, '') === 'browsella://start';

export function tabLabel(tab: Tab) {
  if (isStartUrl(tab.url)) return 'Start Page';
  if (tab.url === 'https://fieldnotes.example/the-tidal-forest') return 'The tidal forest';
  if (tab.title) return tab.title;
  try { return new URL(tab.url).hostname || tab.url; }
  catch { return tab.url; }
}

function tabInitial(tab: Tab) {
  if (isStartUrl(tab.url)) return <Home aria-hidden="true" />;
  try { return new URL(tab.url).hostname.replace(/^www\./, '').charAt(0).toUpperCase() || null; } catch { return tabLabel(tab).charAt(0).toUpperCase(); }
}

export const groupLabel = (group: TabGroup) => group.name || 'Unnamed group';

/** The tabs, as a strip or (inSidebar) a column. */
export function TabStrip({inSidebar = false, tabs, allTabs, groups = [], activeId, splitId, native, bridge, navigate, openLink, pinTab, onMenu, closeMenu, onPreview}: {
  groups?: readonly TabGroup[];
  inSidebar?: boolean;
  /** Pinned tabs first; `allTabs` is the shell's own order, which moves use. */
  tabs: readonly Tab[]; allTabs: readonly Tab[];
  activeId: number; splitId?: number | null; native: boolean; bridge: BrowserBridge;
  navigate: (action: () => void) => void; openLink: (url: string) => void; pinTab: (tab: Tab) => void;
  onMenu: (tab: Tab, rect: DOMRect) => void; closeMenu: () => void;
  /** The pointer rests on `tab` (its hover card opens at `rect`), or left it. */
  onPreview?: (tab: Tab | null, rect?: DOMRect) => void;
}) {
  const dragTab = useRef<number | null>(null);
  const dragGroup = useRef<number | null>(null);
  const [dropTab, setDropTab] = useState<number | null>(null);
  const [dropGroup, setDropGroup] = useState<number | null>(null);
  const strip = useRef<HTMLElement>(null);
  useTabMotion(strip, `${activeId} ${tabs.map(tab => `${tab.id}:${tab.group ?? ''}:${tab.pinned ? 1 : 0}`).join()} ${groups.map(group => `${group.id}${group.collapsed ? '-' : '+'}`).join()}`);
  const close = (tab: Tab) => { if (tab.id === activeId) navigate(() => bridge.dispatch({type: 'close', id: tab.id})); else bridge.dispatch({type: 'close', id: tab.id}); };
  const groupOf = (tab: Tab) => tab.group == null ? undefined : groups.find(group => group.id === tab.group);
  const chip = (group: TabGroup, first: Tab) => {
    const members = tabs.filter(tab => tab.group === group.id);
    return <Glass className="tab-group" key={`group-${group.id}`} data-color={group.color}
      data-collapsed={group.collapsed ? 'true' : 'false'} data-drop={dropGroup === group.id ? 'true' : undefined}
      draggable={native}
      onDragStart={event => { dragGroup.current = group.id; event.dataTransfer.effectAllowed = 'move'; event.dataTransfer.setData('text/x-browsella-group', String(group.id)); }}
      onDragEnd={() => { dragGroup.current = null; setDropTab(null); }}
      onDragOver={event => {
        const from = allTabs.find(t => t.id === dragTab.current);
        if (!from || from.pinned || from.group === group.id) return;
        event.preventDefault(); event.dataTransfer.dropEffect = 'move'; setDropGroup(group.id);
      }}
      onDragLeave={() => setDropGroup(value => value === group.id ? null : value)}
      onDrop={event => {
        event.preventDefault(); setDropGroup(null);
        const id = dragTab.current; dragTab.current = null;
        if (id != null) bridge.dispatch({type: 'setGroup', id, group: group.id});
      }}
      onContextMenu={event => { event.preventDefault(); onMenu(first, event.currentTarget.getBoundingClientRect()); }}>
      <button type="button" aria-expanded={!group.collapsed}
        aria-label={`${groupLabel(group)}, ${members.length} ${members.length === 1 ? 'tab' : 'tabs'}`}
        title={`${groupLabel(group)} — ${group.collapsed ? 'expand' : 'collapse'} (right-click for group options)`}
        onClick={() => { closeMenu(); bridge.dispatch({type: 'updateGroup', group: group.id, collapsed: !group.collapsed}); }}>
        <span className="tab-group-dot" aria-hidden="true" />
        {group.name && <span className="tab-group-name">{group.name}</span>}
        {group.collapsed && <span className="tab-group-count" aria-hidden="true">{members.length}</span>}
      </button>
    </Glass>;
  };
  return <nav ref={strip} className={inSidebar ? 'vertical tabs' : 'tabs'} aria-label="Tabs"
    // A link dragged from a page opens in a new tab. The page chose what it holds: web addresses only.
    onDragOver={event => {
      if (event.defaultPrevented || !event.dataTransfer.types.includes('text/uri-list')) return;
      event.preventDefault(); event.dataTransfer.dropEffect = event.dataTransfer.effectAllowed === 'link' ? 'link' : 'copy';
    }}
    onDrop={event => {
      const url = event.dataTransfer.getData('text/uri-list').split(/\r?\n/).find(line => /^https?:\/\//i.test(line));
      if (url) { event.preventDefault(); openLink(url); }
    }}
    // The strip hides its scrollbar, so a vertical wheel scrolls it sideways.
    onWheel={inSidebar ? undefined : event => { if (!event.ctrlKey && !event.deltaX) event.currentTarget.scrollLeft += event.deltaY; }}
    // About to leave the tab on screen: its hover card picture is taken now, while it still draws.
    onPointerEnter={() => { if (native) bridge.dispatch({type: 'captureTab'}); }}
    onPointerLeave={() => onPreview?.(null)}
    onKeyDown={event => {
    // Arrow keys move between tabs (Up/Down in the sidebar, Left/Right in the strip).
    const step = ({ArrowDown: 1, ArrowUp: -1, ArrowRight: 1, ArrowLeft: -1} as Record<string, number>)[event.key];
    if (!step || (inSidebar ? event.key.startsWith('ArrowL') || event.key.startsWith('ArrowR') : event.key === 'ArrowUp' || event.key === 'ArrowDown')) return;
    const items = [...event.currentTarget.querySelectorAll<HTMLElement>('.tab > button:first-child, .tab-group > button')];
    const index = items.indexOf(document.activeElement as HTMLElement);
    if (index < 0) return;
    event.preventDefault();
    items[(index + step + items.length) % items.length]?.focus();
  }}>
    {tabs.flatMap((tab, index) => {
      const group = groupOf(tab);
      const opensGroup = group && (index === 0 || tabs[index - 1].group !== tab.group);
      // A collapsed group still shows its active tab.
      const hidden = group?.collapsed && tab.id !== activeId;
      return [opensGroup && chip(group, tab), !hidden &&
      <Glass className="tab" key={tab.id} data-group={group?.color} data-selected={tab.id === activeId} data-pinned={tab.pinned ? 'true' : 'false'}
        data-split={tab.id === splitId ? 'true' : 'false'} data-frozen={tab.frozen ? 'true' : undefined}
        data-drop={dropTab === tab.id ? 'true' : undefined}
        draggable={native && allTabs.length > 1}
        onPointerEnter={event => onPreview?.(tab, event.currentTarget.getBoundingClientRect())}
        // Keyboard users get the same card (only for focus they can see, not a click).
        onFocus={event => { if (event.currentTarget.matches(':focus-visible, :has(:focus-visible)')) onPreview?.(tab, event.currentTarget.getBoundingClientRect()); }}
        onBlur={() => onPreview?.(null)}
        onPointerDown={() => onPreview?.(null)}
        onDragStart={event => { dragTab.current = tab.id; event.dataTransfer.effectAllowed = 'move'; event.dataTransfer.setData('text/x-browsella-tab', String(tab.id)); }}
        onDragEnd={() => { dragTab.current = null; setDropTab(null); }}
        onDragOver={event => {
          if (dragGroup.current != null) {
            if (tab.pinned || tab.group === dragGroup.current) return;
            event.preventDefault(); event.dataTransfer.dropEffect = 'move'; setDropTab(tab.id); return;
          }
          // Reorder only among pinned or among unpinned tabs (pinned tabs stay first).
          const from = allTabs.find(t => t.id === dragTab.current);
          if (!from || from.id === tab.id || !!from.pinned !== !!tab.pinned) return;
          event.preventDefault(); event.dataTransfer.dropEffect = 'move'; setDropTab(tab.id);
        }}
        onDragLeave={() => setDropTab(value => value === tab.id ? null : value)}
        onDrop={event => {
          event.preventDefault(); setDropTab(null);
          const id = dragTab.current; dragTab.current = null;
          const to = allTabs.findIndex(t => t.id === tab.id);
          const movingGroup = dragGroup.current; dragGroup.current = null;
          if (movingGroup != null) { if (to >= 0) bridge.dispatch({type: 'moveGroup', group: movingGroup, to}); return; }
          if (id != null && id !== tab.id && to >= 0) bridge.dispatch({type: 'moveTab', id, to});
        }}
        onAuxClick={event => {
          if (event.button !== 1) return;
          event.preventDefault();
          if (!tab.pinned) close(tab); // pinned tabs close only from their menu
        }}
        onContextMenu={event => { event.preventDefault(); onMenu(tab, event.currentTarget.getBoundingClientRect()); }}>
        {/* No title in the app: Chromium draws tooltips as windows of their own; the hover card says it instead. */}
        <button aria-current={tab.id === activeId ? 'page' : undefined} aria-busy={tab.loading || undefined} data-tab-id={tab.id}
 title={native ? undefined : `${tabLabel(tab)} — ${tab.url}${tab.crashed ? ' — stopped working' : tab.failedUrl ? ' — failed to load' : ''}${tab.frozen ? ' — frozen to save resources' : ''}`}
          onClick={() => { closeMenu(); navigate(() => bridge.dispatch({type: 'activate', id: tab.id})); }}>
          {tab.loading ? <span className="tab-spinner" aria-hidden="true" />
            : tab.failedUrl || tab.crashed ? <span className="tab-failed" aria-hidden="true">!</span>
            : tab.favicon ? <img className="tab-favicon" src={tab.favicon} alt="" /> : <span className="tab-slot tab-letter" aria-hidden="true">{tabInitial(tab)}</span>}<span className="tab-label">{tabLabel(tab)}</span>
          {/* Read out the state the icon and hover card show. */}
          {(tab.crashed || tab.failedUrl || tab.frozen) && <span className="visually-hidden">{tab.crashed ? ', stopped working' : tab.failedUrl ? ', failed to load' : ', frozen'}</span>}
        </button>
        {tab.muted && <button type="button" className="tab-pin muted" aria-label={`Unmute ${tabLabel(tab)}`}
          title={`Unmute ${tabLabel(tab)}`} onClick={() => bridge.dispatch({type: 'setMuted', id: tab.id, muted: false})}>
          <VolumeX aria-hidden="true" />
        </button>}
        {tab.pinned && <button type="button" className="tab-pin pinned" aria-label={`Unpin ${tabLabel(tab)}`}
          title={`Unpin ${tabLabel(tab)}`}
          onClick={() => pinTab(tab)}>
          <Pin aria-hidden="true" />
        </button>}
        <button type="button" className="tab-close" aria-label={`Close ${tabLabel(tab)}`}
          title={`Close ${tabLabel(tab)}`} onClick={() => { closeMenu(); close(tab); }}>
          <X aria-hidden="true" />
        </button>
      </Glass>];
    })}
  </nav>;
}
