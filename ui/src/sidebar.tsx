// SPDX-License-Identifier: GPL-3.0-or-later
import type { ReactNode } from 'react';
import { PanelLeftClose, PanelLeftOpen, PanelRightClose, PanelRightOpen, Plus } from 'lucide-react';
import { uiZoom } from './glass-select';

/** The tab sidebar's frame. `onClosed` runs once the closing animation has played. */
export const SIDEBAR_MIN = 200, SIDEBAR_MAX = 330;

/** The tab sidebar's frame. `onClosed` runs once the closing animation has played.
 *  `rail` shows icons only; `onWidth` takes the width the edge handle is dragged to. */
export function Sidebar({opening, closing, onClosed, count, newTab, backdrop, children, label, rail, onRail, width, onWidth, right = false}: {
  opening: boolean; closing: boolean; onClosed: () => void; count: number; newTab: () => void; backdrop: ReactNode; children: ReactNode; label?: ReactNode;
  rail: boolean; onRail: (rail: boolean) => void; width: number; onWidth: (width: number) => void;
  /** On the window's right edge: the handle and the icons mirror. */
  right?: boolean;
}) {
  const clamp = (w: number) => Math.round(Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, w)));
  return <aside className={`sidebar${opening ? ' opening' : ''}${closing ? ' closing' : ''}${rail ? ' rail' : ''}`} aria-label="Sidebar"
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
    {label ?? <span className="sidebar-label" aria-hidden="true">Tabs</span>}
    <span className="sidebar-count" aria-hidden="true">{count}</span>
    <button type="button" className="sidebar-add sidebar-newtab" aria-label="New tab" title="New tab" onClick={newTab}><Plus aria-hidden="true" /></button>
  </div>
  {children}
  <button type="button" className="sidebar-rail-toggle" aria-pressed={rail} aria-label={rail ? 'Expand sidebar' : 'Collapse sidebar to icons'}
    title={rail ? 'Expand sidebar' : 'Collapse to icons'} onClick={() => onRail(!rail)}>
    {right ? (rail ? <PanelRightOpen aria-hidden="true" /> : <PanelRightClose aria-hidden="true" />)
      : rail ? <PanelLeftOpen aria-hidden="true" /> : <PanelLeftClose aria-hidden="true" />}
  </button>
  {!rail && <div className="sidebar-resize" role="separator" aria-orientation="vertical" aria-label="Sidebar width" tabIndex={0}
    aria-valuemin={SIDEBAR_MIN} aria-valuemax={SIDEBAR_MAX} aria-valuenow={width}
    onKeyDown={event => {
      // The arrow points where the edge moves: on the right side, left widens.
      const step = {ArrowLeft: right ? 8 : -8, ArrowRight: right ? -8 : 8}[event.key];
      if (step) { event.preventDefault(); onWidth(clamp(width + step)); }
    }}
    onPointerDown={event => {
      if (event.button !== 0) return;
      event.preventDefault();
      const handle = event.currentTarget;
      const box = handle.parentElement!.getBoundingClientRect();
      handle.setPointerCapture(event.pointerId);
      const move = (e: PointerEvent) => onWidth(clamp((right ? box.right - e.clientX : e.clientX - box.left) / uiZoom()));
      const up = () => { handle.removeEventListener('pointermove', move); handle.removeEventListener('pointerup', up); handle.removeEventListener('pointercancel', up); };
      handle.addEventListener('pointermove', move);
      handle.addEventListener('pointerup', up);
      handle.addEventListener('pointercancel', up);
    }} />}
</aside>;
}
