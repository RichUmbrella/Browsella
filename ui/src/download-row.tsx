// SPDX-License-Identifier: GPL-3.0-or-later
import { Button } from 'glisse';
import { Copy, FolderOpen } from 'lucide-react';
import type { BrowserBridge, BrowserState } from './bridge';

type Item = NonNullable<BrowserState['downloads']>[number];

export function dlStateLabel(state: string, percent: number) {
  if (state === 'downloading' && percent >= 0) return `${percent}%`;
  return state.charAt(0).toUpperCase() + state.slice(1);
}

/** What can be done with a download now; the card and the full page share it. */
export function DownloadActions({item, bridge, copy}: {item: Item; bridge: BrowserBridge; copy: (text: string) => void}) {
  return <>
    {(item.state === 'downloading' || item.state === 'pending' || item.state === 'paused') && <Button size="sm"
      onClick={() => bridge.dispatch({type: 'resolveDownload', id: item.id, allow: false})}>Cancel</Button>}
    {item.state === 'downloading' && <Button size="sm"
      onClick={() => bridge.dispatch({type: 'pauseDownload', id: item.id})}>Pause</Button>}
    {item.state === 'paused' && <Button size="sm"
      onClick={() => bridge.dispatch({type: 'resumeDownload', id: item.id})}>Resume</Button>}
    {(item.state === 'cancelled' || item.state === 'failed') && item.url && <Button size="sm"
      onClick={() => bridge.dispatch({type: 'retryDownload', url: item.url!})}>Retry</Button>}
    {item.state === 'complete' && item.hasPath && <>
      <Button size="sm" onClick={() => bridge.dispatch({type: 'openDownload', id: item.id})}>
        {item.isPdf ? 'Open PDF' : 'Open'}
      </Button>
      <button type="button" className="dl-copy" aria-label={`Show ${item.name} in folder`} title="Show in folder"
        onClick={() => bridge.dispatch({type: 'revealDownload', id: item.id})}><FolderOpen aria-hidden="true" /></button>
    </>}
    {item.url && <button type="button" className="dl-copy" aria-label={`Copy link for ${item.name}`} title="Copy link"
      onClick={() => copy(item.url!)}><Copy aria-hidden="true" /></button>}
  </>;
}
