// SPDX-License-Identifier: GPL-3.0-or-later
import type { ReactNode } from 'react';
import { Plus } from 'lucide-react';

/** The tab sidebar's frame. `onClosed` runs once the closing animation has played. */
export function Sidebar({opening, closing, onClosed, count, newTab, backdrop, children}: {
  opening: boolean; closing: boolean; onClosed: () => void; count: number; newTab: () => void; backdrop: ReactNode; children: ReactNode;
}) {
  return <aside className={`sidebar${opening ? ' opening' : ''}${closing ? ' closing' : ''}`} aria-label="Sidebar"
  onAnimationEnd={event => {
    if (event.target !== event.currentTarget) return;
    // Defer unmount by one frame so the final animation frame presents
    // first (synchronous unmount in the handler flashed at the end).
    if (closing) requestAnimationFrame(() => {
      if (!document.querySelector('.sidebar.closing')) return;
      onClosed();
    });
  }}>
  {backdrop}
  <div className="sidebar-head">
    <span className="sidebar-label" aria-hidden="true">Tabs</span>
    <span className="sidebar-count" aria-hidden="true">{count}</span>
    <button type="button" className="sidebar-add sidebar-newtab" aria-label="New tab" title="New tab" onClick={newTab}><Plus aria-hidden="true" /></button>
  </div>
  {children}
</aside>;
}
