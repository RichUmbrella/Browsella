// SPDX-License-Identifier: GPL-3.0-or-later
import { useRef, useState } from 'react';
import { Glass } from 'glisse';
import { Home, Pin, VolumeX, X } from 'lucide-react';
import type { BrowserBridge, Tab } from './bridge';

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

/** The tabs, as a strip or (inSidebar) a column. */
export function TabStrip({inSidebar = false, tabs, allTabs, activeId, splitId, native, bridge, navigate, pinTab, onMenu, closeMenu}: {
  inSidebar?: boolean;
  /** Pinned tabs first; `allTabs` is the shell's own order, which moves use. */
  tabs: readonly Tab[]; allTabs: readonly Tab[];
  activeId: number; splitId?: number | null; native: boolean; bridge: BrowserBridge;
  navigate: (action: () => void) => void; pinTab: (tab: Tab) => void;
  onMenu: (tab: Tab, rect: DOMRect) => void; closeMenu: () => void;
}) {
  const dragTab = useRef<number | null>(null);
  const [dropTab, setDropTab] = useState<number | null>(null);
  return <nav className={inSidebar ? 'vertical tabs' : 'tabs'} aria-label="Tabs"
    // The strip hides its scrollbar, so a vertical wheel scrolls it sideways.
    onWheel={inSidebar ? undefined : event => { if (!event.ctrlKey && !event.deltaX) event.currentTarget.scrollLeft += event.deltaY; }}
    onKeyDown={event => {
    // Arrow keys move between tabs (Up/Down in the sidebar, Left/Right in the strip).
    const step = ({ArrowDown: 1, ArrowUp: -1, ArrowRight: 1, ArrowLeft: -1} as Record<string, number>)[event.key];
    if (!step || (inSidebar ? event.key.startsWith('ArrowL') || event.key.startsWith('ArrowR') : event.key === 'ArrowUp' || event.key === 'ArrowDown')) return;
    const items = [...event.currentTarget.querySelectorAll<HTMLElement>('.tab > button:first-child')];
    const index = items.indexOf(document.activeElement as HTMLElement);
    if (index < 0) return;
    event.preventDefault();
    items[(index + step + items.length) % items.length]?.focus();
  }}>
    {tabs.map(tab =>
      <Glass className="tab" key={tab.id} data-selected={tab.id === activeId} data-pinned={tab.pinned ? 'true' : 'false'}
        data-split={tab.id === splitId ? 'true' : 'false'} data-frozen={tab.frozen ? 'true' : undefined}
        data-drop={dropTab === tab.id ? 'true' : undefined}
        draggable={native && allTabs.length > 1}
        onDragStart={event => { dragTab.current = tab.id; event.dataTransfer.effectAllowed = 'move'; event.dataTransfer.setData('text/x-browsella-tab', String(tab.id)); }}
        onDragEnd={() => { dragTab.current = null; setDropTab(null); }}
        onDragOver={event => {
          // Reorder only within the same group (pinned tabs stay first).
          const from = allTabs.find(t => t.id === dragTab.current);
          if (!from || from.id === tab.id || !!from.pinned !== !!tab.pinned) return;
          event.preventDefault(); event.dataTransfer.dropEffect = 'move'; setDropTab(tab.id);
        }}
        onDragLeave={() => setDropTab(value => value === tab.id ? null : value)}
        onDrop={event => {
          event.preventDefault(); setDropTab(null);
          const id = dragTab.current; dragTab.current = null;
          const to = allTabs.findIndex(t => t.id === tab.id);
          if (id != null && id !== tab.id && to >= 0) bridge.dispatch({type: 'moveTab', id, to});
        }}
        onAuxClick={event => {
          if (event.button !== 1) return;
          event.preventDefault();
          if (tab.id === activeId) navigate(() => bridge.dispatch({type: 'close', id: tab.id})); else bridge.dispatch({type: 'close', id: tab.id});
        }}
        onContextMenu={event => { event.preventDefault(); onMenu(tab, event.currentTarget.getBoundingClientRect()); }}>
        <button aria-current={tab.id === activeId ? 'page' : undefined} data-tab-id={tab.id} title={`${tabLabel(tab)} — ${tab.url}${tab.crashed ? ' — stopped working' : tab.failedUrl ? ' — failed to load' : ''}${tab.frozen ? ' — frozen to save resources' : ''}`}
          onClick={() => { closeMenu(); navigate(() => bridge.dispatch({type: 'activate', id: tab.id})); }}>
          {tab.loading ? <span className="tab-spinner" aria-hidden="true" />
            : tab.failedUrl || tab.crashed ? <span className="tab-failed" aria-hidden="true">!</span>
            : tab.favicon ? <img className="tab-favicon" src={tab.favicon} alt="" /> : <span className="tab-slot tab-letter" aria-hidden="true">{tabInitial(tab)}</span>}<span className="tab-label">{tabLabel(tab)}</span>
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
          title={`Close ${tabLabel(tab)}`} onClick={() => { closeMenu(); if (tab.id === activeId) navigate(() => bridge.dispatch({type: 'close', id: tab.id})); else bridge.dispatch({type: 'close', id: tab.id}); }}>
          <X aria-hidden="true" />
        </button>
      </Glass>
    )}
  </nav>;
}
