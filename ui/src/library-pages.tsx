// SPDX-License-Identifier: GPL-3.0-or-later
import { useState } from 'react';
import { Button } from 'glisse';
import { ChevronDown, ChevronUp, Download, Folder, X } from 'lucide-react';
import type { BrowserBridge, BrowserState } from './bridge';
import { DownloadActions, dlStateLabel } from './download-row';

/** The full History, Downloads and Bookmarks pages. Give it `key={page}`: each page starts clean. */
export function LibraryPage({page, browser, bridge, open, copy, confirmAction, armedDelete, armDelete, isBookmarked, onToggleBookmark}: {
  page: 'history' | 'downloads' | 'bookmarks'; browser: BrowserState; bridge: BrowserBridge;
  open: (url: string) => void; copy: (text: string) => void;
  confirmAction: (key: string, label: string, action: () => void, confirmLabel?: string) => {children: string; destructive: boolean; style: {minWidth: number}; onClick: () => void};
  armedDelete: string | null; armDelete: (key: string, action: () => void) => void;
  isBookmarked: boolean; onToggleBookmark?: () => void;
}) {
  const [search, setSearch] = useState('');
  const [selectedHistory, setSelectedHistory] = useState<string[]>([]);
  const [editingBookmark, setEditingBookmark] = useState<string | null>(null);
  const [bookmarkDraft, setBookmarkDraft] = useState('');
  const [folderDraft, setFolderDraft] = useState('');
  if (page === 'history') {
    const query = search.trim().toLowerCase();
    const visits = (browser.history ?? []).filter(visit =>
      !query || visit.url.toLowerCase().includes(query) || (visit.title ?? '').toLowerCase().includes(query));
    const dayLabel = (at?: number) => {
      if (!at) return 'Older';
      const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
      const date = new Date(at * 1000);
      if (sameDay(date, new Date())) return 'Today';
      if (sameDay(date, new Date(Date.now() - 86400000))) return 'Yesterday';
      return date.toLocaleDateString(undefined, {weekday: 'long', month: 'long', day: 'numeric'});
    };
    const groups: {label: string; items: typeof visits}[] = [];
    for (const visit of visits) {
      const label = dayLabel(visit.at);
      const group = groups.find(g => g.label === label);
      if (group) group.items.push(visit); else groups.push({label, items: [visit]});
    }
    const toggleSelected = (url: string, checked: boolean) =>
      setSelectedHistory(selected => checked ? [...selected, url] : selected.filter(u => u !== url));
    return <>
      <div className="page-toolbar">
        <input className="page-search" aria-label="Search history" placeholder="Search history"
          value={search} onChange={event => { setSearch(event.target.value); setSelectedHistory([]); }}
          onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setSearch(''); setSelectedHistory([]); event.currentTarget.blur(); } }} />
        <Button size="sm" disabled={!browser.history?.length}
          {...confirmAction('history-clear-all', 'Clear all', () => { bridge.dispatch({type: 'clearHistory'}); setSelectedHistory([]); })} />
      </div>
      {visits.length === 0 ? <p className="page-empty">{browser.history?.length ? 'No matches.' : 'No browsing history yet.'}</p>
        : groups.map(group => <div key={group.label}>
          <h2 className="page-group-title">{group.label}</h2>
          {group.items.map(visit => <div key={visit.url} className="page-row" data-selected={selectedHistory.includes(visit.url) || undefined}>
            <input type="checkbox" aria-label={`Select ${visit.title || visit.url}`} checked={selectedHistory.includes(visit.url)}
              onChange={event => toggleSelected(visit.url, event.target.checked)} />
            <button type="button" className="page-row-main" title={visit.url}
              onClick={() => { open(visit.url); }}>
              <span className="page-row-title">{visit.title || visit.url}</span>
              <span className="page-row-url rtl">{visit.url}</span>
            </button>
            <span className="page-count" title={(visit.count ?? 1) > 1 ? `Visited ${visit.count} times` : undefined}>{(visit.count ?? 1) > 1 ? `${visit.count}×` : ''}</span>
            <button type="button" className={armedDelete === `hist:${visit.url}` ? 'dl-copy armed' : 'dl-copy'}
              aria-label={armedDelete === `hist:${visit.url}` ? `Click again to delete ${visit.title || visit.url}` : `Delete ${visit.title || visit.url} from history`}
              title={armedDelete === `hist:${visit.url}` ? 'Click again to delete' : 'Delete'}
              onClick={() => armDelete(`hist:${visit.url}`, () => { bridge.dispatch({type: 'deleteHistory', urls: [visit.url]}); toggleSelected(visit.url, false); })}><X aria-hidden="true" /></button>
          </div>)}
        </div>)}
      {selectedHistory.length > 0 && <div className="page-footer-bar" role="status">
        <span>{selectedHistory.length} selected</span>
        <Button size="sm" {...confirmAction('history-delete-selected', 'Delete selected', () => {
          bridge.dispatch({type: 'deleteHistory', urls: selectedHistory});
          setSelectedHistory([]);
        }, `Delete ${selectedHistory.length}?`)} />
        <Button size="sm" onClick={() => setSelectedHistory([])}>Cancel</Button>
      </div>}
    </>;
  }
  if (page === 'downloads') {
    return <>
      <div className="page-toolbar">
        <span className="page-toolbar-note">{browser.downloads?.length ? `${browser.downloads.length} download${browser.downloads.length === 1 ? '' : 's'}` : ''}</span>
        <Button size="sm" disabled={!browser.downloads?.length}
          {...confirmAction('downloads-clear-all', 'Clear all', () => bridge.dispatch({type: 'clearDownloads'}))} />
      </div>
      {!browser.downloads?.length ? <p className="page-empty downloads-empty"><Download size={28} className="page-empty-icon" aria-hidden="true" />No downloads yet — files you download will appear here.</p>
        : browser.downloads.map(item => <div key={item.id} className="page-row">
          <span className="page-row-main" title={item.url ?? item.name}>
            <span className="page-row-title">{item.name}</span>
            <span className={`dl-progress${item.state === 'downloading' ? '' : ' hidden-slot'}`} role="progressbar" aria-label={`Downloading ${item.name}`}
              aria-hidden={item.state !== 'downloading' ? true : undefined}
              aria-valuenow={item.state === 'downloading' && item.percent >= 0 ? item.percent : undefined} aria-valuemin={0} aria-valuemax={100}>
              <span className={`dl-progress-fill${item.state === 'downloading' && item.percent < 0 ? ' indeterminate' : ''}`}
                style={{width: item.state === 'downloading' && item.percent >= 0 ? `${item.percent}%` : '40%'}} />
            </span>
            <span className="page-row-url dl-url-line">
              <span className={`dl-state${item.state === 'failed' ? ' dl-state-failed' : ''}${item.state === 'cancelled' ? ' dl-state-cancelled' : ''}`}>{dlStateLabel(item)}</span>
              <span className="dl-url-suffix">{item.url ? ` · ${item.url}` : ''}</span>
            </span>
          </span>
          <span className="page-row-actions">
            <DownloadActions item={item} bridge={bridge} copy={copy} />
          </span>
        </div>)}
    </>;
  }
  // bookmarks
  const query = search.trim().toLowerCase();
  const bookmarks = (browser.bookmarks ?? []).filter(item =>
    !query || item.url.toLowerCase().includes(query) || item.title.toLowerCase().includes(query)
    || (item.folder ?? '').toLowerCase().includes(query));
  // Unfiled first, then folders in the order their first bookmark was saved.
  const folders = [...new Set(['', ...bookmarks.map(item => item.folder ?? '')])];
  return <>
    <div className="page-toolbar">
      <input className="page-search" aria-label="Search bookmarks" placeholder="Search bookmarks"
        value={search} onChange={event => setSearch(event.target.value)}
        onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setSearch(''); event.currentTarget.blur(); } }} />
      {onToggleBookmark && <Button size="sm" onClick={onToggleBookmark}>
        {isBookmarked ? 'Remove bookmark' : 'Bookmark page'}</Button>}
    </div>
    {bookmarks.length === 0 ? <p className="page-empty">{browser.bookmarks?.length ? 'No matches.' : 'No bookmarks yet — click the star in the address bar or press Ctrl+D.'}</p>
      : folders.map(folder => <section key={folder} className="bookmark-folder" aria-label={folder || 'Not in a folder'}>
        {folder && <h3 className="bookmark-folder-name"><Folder aria-hidden="true" />{folder}</h3>}
        {bookmarks.filter(item => (item.folder ?? '') === folder).map((item, at, list) => <div key={item.url} className="page-row">
        {editingBookmark === item.url ? <form className="bookmark-edit-main" onSubmit={event => {
            event.preventDefault();
            bridge.dispatch({type: 'editBookmark', url: item.url, title: bookmarkDraft.trim() || undefined, folder: folderDraft});
            setEditingBookmark(null);
          }} onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setEditingBookmark(null); } }}>
            <input className="bookmark-edit-input" aria-label="Bookmark title" value={bookmarkDraft} autoFocus
              onChange={event => setBookmarkDraft(event.target.value)} maxLength={200} />
            <input className="bookmark-edit-input" aria-label="Folder" placeholder="No folder" list="bookmark-folders" value={folderDraft}
              onChange={event => setFolderDraft(event.target.value)} maxLength={60} />
            <span className="page-row-url">{item.url}</span>
            <span className="page-row-actions bookmark-edit-actions">
              <Button size="sm" type="submit" variant="filled">Save</Button>
              <Button size="sm" type="button" onClick={() => setEditingBookmark(null)}>Cancel</Button>
            </span>
          </form> : <>
          <button type="button" className="page-row-main" title={item.title ? `${item.title} — ${item.url}` : item.url}
            onClick={() => { open(item.url); }}>
            <span className="page-row-title">{item.title || item.url}</span>
            {item.title && <span className="page-row-url">{item.url}</span>}
          </button>
          <span className="page-row-actions bookmark-actions">
            {!query && <>
              <button type="button" className="dl-copy" aria-label={`Move ${item.title || item.url} up`} title="Move up" disabled={at === 0}
                onClick={() => bridge.dispatch({type: 'moveBookmark', url: item.url, by: -1})}><ChevronUp aria-hidden="true" /></button>
              <button type="button" className="dl-copy" aria-label={`Move ${item.title || item.url} down`} title="Move down" disabled={at === list.length - 1}
                onClick={() => bridge.dispatch({type: 'moveBookmark', url: item.url, by: 1})}><ChevronDown aria-hidden="true" /></button>
            </>}
            <Button size="sm" onClick={() => { setEditingBookmark(item.url); setBookmarkDraft(item.title); setFolderDraft(item.folder ?? ''); }}>Edit</Button>
            <button type="button" className={armedDelete === `bm:${item.url}` ? 'dl-copy armed' : 'dl-copy'}
              aria-label={armedDelete === `bm:${item.url}` ? `Click again to remove ${item.title || item.url}` : `Remove bookmark ${item.title || item.url}`}
              title={armedDelete === `bm:${item.url}` ? 'Click again to remove' : 'Remove bookmark'}
              onClick={() => armDelete(`bm:${item.url}`, () => bridge.dispatch({type: 'removeBookmark', url: item.url}))}><X aria-hidden="true" /></button>
          </span>
        </>}
      </div>)}
      </section>)}
    <datalist id="bookmark-folders">{folders.filter(Boolean).map(folder => <option key={folder} value={folder} />)}</datalist>
  </>;
}
