// SPDX-License-Identifier: GPL-3.0-or-later
import { Button } from 'glisse';
import { Copy, FolderOpen } from 'lucide-react';
import type { BrowserBridge, BrowserState } from './bridge';

type Item = NonNullable<BrowserState['downloads']>[number];

const size = (bytes: number) => bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : bytes >= 1e6 ? `${(bytes / 1e6).toFixed(1)} MB` : bytes >= 1e3 ? `${Math.round(bytes / 1e3)} KB` : `${bytes} B`;
const duration = (seconds: number) => seconds >= 3570 ? `${Math.floor(Math.round(seconds / 60) / 60)} h ${Math.round(seconds / 60) % 60} min` : seconds >= 60 ? `${Math.round(seconds / 60)} min` : `${Math.max(1, Math.round(seconds))} s`;

/** One line about a download: progress, speed and time left while it runs, why it failed after. */
export function dlStateLabel(item: Pick<Item, 'state' | 'percent' | 'received' | 'total' | 'speed' | 'reason'>) {
  const {state, percent, received = 0, total = 0, speed = 0} = item;
  if (state === 'downloading') {
    const parts = [percent >= 0 ? `${percent}%` : 'Downloading'];
    if (received > 0) parts.push(total > 0 ? `${size(received)} of ${size(total)}` : size(received));
    if (speed > 0) parts.push(`${size(speed)}/s`);
    if (speed > 0 && total > received) parts.push(`${duration((total - received) / speed)} left`);
    return parts.join(' · ');
  }
  if (state === 'failed') return item.reason ? `Failed — ${item.reason}` : 'Failed';
  if (state === 'complete' && total > 0) return `Complete · ${size(total)}`;
  if (state === 'paused' && total > 0) return `Paused · ${size(received)} of ${size(total)}`;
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
