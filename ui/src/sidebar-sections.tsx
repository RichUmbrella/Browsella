// SPDX-License-Identifier: GPL-3.0-or-later
// What the sidebar shows under its tabs: the parts the user picked, in their order.
import { useState, type ReactNode } from 'react';
import { ChevronDown, ChevronRight, ChevronUp, Puzzle } from 'lucide-react';
import type { BrowserBridge, BrowserState } from './bridge';
import { dlStateLabel } from './download-row';

export const SIDEBAR_SECTIONS = {bookmarks: 'Bookmarks', history: 'Recent history', downloads: 'Downloads', extensions: 'Extensions'} as const;
export type SidebarSection = keyof typeof SIDEBAR_SECTIONS;
const ALL = Object.keys(SIDEBAR_SECTIONS) as SidebarSection[];

const stored = (key: string): SidebarSection[] => {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? '[]');
    return Array.isArray(value) ? ALL.filter(id => value.includes(id)).sort((a, b) => value.indexOf(a) - value.indexOf(b)) : [];
  } catch { return []; }
};
const store = (key: string, list: SidebarSection[]) => { localStorage.setItem(key, JSON.stringify(list)); return list; };

/** The chosen sections, in order, and how to change them. */
export function useSidebarSections() {
  const [sections, set] = useState(() => stored('sidebar-sections'));
  return [sections, (next: SidebarSection[]) => set(store('sidebar-sections', next))] as const;
}

/** Settings: which sections show, and in what order. */
export function SidebarSectionsSetting({sections, onChange}: {sections: SidebarSection[]; onChange: (next: SidebarSection[]) => void}) {
  const move = (at: number, by: number) => {
    const next = [...sections];
    next.splice(at + by, 0, ...next.splice(at, 1));
    onChange(next);
  };
  return <fieldset className="toolbar-extras" aria-label="Sidebar contents">
    <legend>Sidebar contents</legend>
    {[...sections, ...ALL.filter(id => !sections.includes(id))].map(id => {
      const at = sections.indexOf(id), name = SIDEBAR_SECTIONS[id];
      return <div key={id} className="setting">
        <span>{name}</span>
        <span className="actions">
          {at >= 0 && <>
            <button type="button" className="dl-copy" aria-label={`Move ${name} up`} title="Move up" disabled={at === 0} onClick={() => move(at, -1)}><ChevronUp aria-hidden="true" /></button>
            <button type="button" className="dl-copy" aria-label={`Move ${name} down`} title="Move down" disabled={at === sections.length - 1} onClick={() => move(at, 1)}><ChevronDown aria-hidden="true" /></button>
          </>}
          <input type="checkbox" aria-label={`Show ${name} in the sidebar`} checked={at >= 0}
            onChange={event => onChange(event.target.checked ? [...sections, id] : sections.filter(s => s !== id))} />
        </span>
      </div>;
    })}
    <p className="settings-note">Shown under the tabs in the sidebar, in this order. Hidden while the sidebar is collapsed to icons.</p>
  </fieldset>;
}

export function SidebarSections({sections, browser, bridge, open, openAll}: {
  sections: SidebarSection[]; browser: BrowserState; bridge: BrowserBridge;
  open: (url: string) => void; openAll: (page: SidebarSection) => void;
}) {
  const [folded, setFolded] = useState(() => stored('sidebar-folded'));
  const row = (key: string | number, title: string, hint: string, onClick: () => void, icon?: ReactNode) =>
    <li key={key}><button type="button" title={hint} onClick={onClick}>{icon}<span>{title}</span></button></li>;
  const rows: Record<SidebarSection, () => ReactNode[]> = {
    bookmarks: () => (browser.bookmarks ?? []).slice(0, 10).map(b => row(b.url, b.title || b.url, b.url, () => open(b.url))),
    history: () => (browser.history ?? []).slice(0, 10).map(v => row(v.url, v.title || v.url, v.url, () => open(v.url))),
    downloads: () => (browser.downloads ?? []).slice(0, 5).map(d => row(d.id, d.name, dlStateLabel(d),
      () => d.state === 'complete' && d.hasPath ? bridge.dispatch({type: 'openDownload', id: d.id}) : openAll('downloads'))),
    extensions: () => (browser.extensions ?? []).filter(e => e.enabled && e.loaded && (e.popup || e.options)).map(e =>
      <li key={e.dir}><button type="button" title={e.name} onPointerEnter={() => { if (e.popup) bridge.dispatch({type: 'warmExtensionPopup', dir: e.dir}); }} onClick={event => {
        const rect = event.currentTarget.getBoundingClientRect();
        bridge.dispatch(e.popup ? {type: 'openExtensionPopup', dir: e.dir, x: Math.round(rect.left + rect.width / 2)} : {type: 'openExtensionOptions', dir: e.dir});
      }}>{e.icon ? <img src={e.icon} alt="" /> : <Puzzle aria-hidden="true" />}<span>{e.name}</span></button></li>),
  };
  return <div className="sidebar-sections">
    {sections.map(id => {
      const closed = folded.includes(id), items = closed ? [] : rows[id]();
      return <section key={id} aria-label={SIDEBAR_SECTIONS[id]}>
        <div className="sidebar-section-head">
          <button type="button" aria-expanded={!closed}
            onClick={() => setFolded(store('sidebar-folded', closed ? folded.filter(s => s !== id) : [...folded, id]))}>
            {closed ? <ChevronRight aria-hidden="true" /> : <ChevronDown aria-hidden="true" />}{SIDEBAR_SECTIONS[id]}
          </button>
          <button type="button" aria-label={`Show all: ${SIDEBAR_SECTIONS[id]}`} onClick={() => openAll(id)}>All</button>
        </div>
        {!closed && (items.length ? <ul>{items}</ul> : <p>Nothing here yet</p>)}
      </section>;
    })}
  </div>;
}
