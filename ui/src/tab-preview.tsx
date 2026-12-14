// SPDX-License-Identifier: GPL-3.0-or-later
// The card shown while the pointer rests on a tab: full title, site, state and
// a picture taken the last time the tab was on screen.
import { useEffect, useState } from 'react';
import { Glass } from 'glisse';
import type { BrowserBridge, Tab } from './bridge';
import { tabLabel } from './tab-strip';

export const PREVIEW_DELAY_MS = 450;

function site(url: string) {
  try {
    const parsed = new URL(url);
    return parsed.protocol === 'file:' ? 'Local file' : parsed.host || url;
  } catch { return url; }
}

export function TabPreviewCard({tab, active, bridge, surface, style, noPicture = false}: {
  tab: Tab; active: boolean; bridge: BrowserBridge; surface: boolean; style?: React.CSSProperties;
  /** Performance-saving mode: no picture, not even one taken before it was turned on. */
  noPicture?: boolean;
}) {
  const [picture, setPicture] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    setPicture(null);
    // The tab on screen needs no picture of itself.
    if (!active && !noPicture) void bridge.tabPreview(tab.id).then(image => { if (live) setPicture(image); });
    return () => { live = false; };
  }, [bridge, tab.id, active, noPicture]);
  const state = tab.crashed ? 'Stopped working' : tab.failedUrl ? 'Failed to load'
    : tab.frozen ? 'Frozen to save resources' : tab.loading ? 'Loading…' : null;
  return <Glass className={`tab-preview${surface ? ' chrome-popover' : ''}`} variant="regular" role="tooltip" style={style}>
    <strong className="tab-preview-title">{tabLabel(tab)}</strong>
    <span className="tab-preview-site">{site(tab.url)}{state && <> · {state}</>}</span>
    {picture && <img className="tab-preview-picture" src={picture} alt="" />}
  </Glass>;
}
