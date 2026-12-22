// SPDX-License-Identifier: GPL-3.0-or-later
import { useEffect, useRef, useState, type RefObject } from 'react';
import { Button, Glass, Input } from 'glisse';
import { KeyRound } from 'lucide-react';
import { SITE_PERMISSIONS, type Ask, type BrowserBridge } from './bridge';

/** What a permission lets a site do, as the end of "<site> wants to …". */
export function permissionText(kind: string): string {
  return kind === 'files' ? 'view and change files or folders you picked'
    : kind === 'screen' ? 'see your screen'
    : kind === 'screen with sound' ? 'see your screen and hear its sound'
    : kind.split(' and ').map(one => SITE_PERMISSIONS[one as keyof typeof SITE_PERMISSIONS]?.[1] ?? one).join(' and ');
}

/** How long a permission card ignores Enter after it opens. */
export const PERMISSION_ARM_MS = 600;
const PAGE_DIALOG = {alert: 'OK', confirm: 'OK', prompt: 'OK', leave: 'Leave', reload: 'Reload', repost: 'Send again', notice: 'OK'} as const;

/** A page's alert, confirm, prompt, "leave site?" or right-click menu. */
export function AskCard({ask, closing, bridge, focus}: {
  ask: Ask; closing: boolean; bridge: BrowserBridge; focus: (el: HTMLElement | null | undefined) => void;
}) {
  const body = useRef<HTMLDivElement>(null);
  const opened = useRef(performance.now());
  const [text, setText] = useState(ask.type === 'prompt' ? ask.value : '');
  const answer = (ok: boolean, item = 0) => bridge.dispatch({type: 'answer', id: ask.id, ok, text, item});
  useEffect(() => {
    const input = body.current?.querySelector('input');
    // The fill offer opens beside a form someone may be typing in: it leaves the keyboard there.
    if (ask.type === 'fillPassword') return;
    if (input) { input.focus(); input.select(); }
    else focus(body.current?.querySelector<HTMLElement>(ask.type === 'menu' ? 'button:not(:disabled)' : '[type="submit"]'));
    // The card is keyed by ask: this runs once per question.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const card = closing ? ' closing' : '';
  if (ask.type === 'menu') return <Glass className={`tab-menu page-menu chrome-popover${card}`} variant="regular" role="menu" aria-label="Page actions" style={{position: 'fixed'}}
    onKeyDown={event => {
      const step = {ArrowDown: 1, ArrowUp: -1, Home: 0, End: 0}[event.key];
      if (step === undefined) return;
      event.preventDefault();
      const items = [...event.currentTarget.querySelectorAll<HTMLElement>('button:not(:disabled)')];
      const at = items.indexOf(document.activeElement as HTMLElement);
      items[event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (at + step + items.length) % items.length]?.focus();
    }}>
    <div ref={body} className="page-menu-items">
      {ask.items.map((item, at) => item
        ? <button key={at} type="button" role="menuitem" disabled={!item.enabled} onClick={() => answer(true, item.id)}>{item.label}</button>
        : <hr key={at} />)}
    </div>
  </Glass>;
  if (ask.type === 'savePassword') return <Glass className={`chrome-popover page-dialog save-password${card}`} variant="regular" role="dialog"
    aria-labelledby="save-password-title" style={{position: 'fixed'}}
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); answer(false); } }}>
    <div ref={body}>
      <form onSubmit={event => { event.preventDefault(); answer(true, 1); }}>
        <strong id="save-password-title"><KeyRound aria-hidden="true" /> {ask.update ? 'Update' : 'Save'} password for {ask.site}?</strong>
        <div className="save-password-login">
          <span>{ask.username || 'No username'}</span>
          <span aria-label="Password hidden">••••••••</span>
        </div>
        <p className="settings-note">{ask.stored && ask.stored !== 'keyring' ? 'The system keyring isn’t available, so this is kept only until Browsella closes.' : 'Saved encrypted on this computer. Find it in Settings → Passwords.'}</p>
        <div className="actions">
          <Button type="button" onClick={() => answer(true, 2)}>Never for this site</Button>
          <Button type="button" onClick={() => answer(false)}>Not now</Button>
          <Button type="submit" variant="filled">{ask.update ? 'Update' : 'Save'}</Button>
        </div>
      </form>
    </div>
  </Glass>;
  if (ask.type === 'fillPassword') return <Glass className={`chrome-popover page-dialog save-password${card}`} variant="regular" role="dialog"
    aria-labelledby="fill-password-title" style={{position: 'fixed'}}
    // "Not now" is item 0, so the shell can tell it from the card closing because the page moved on.
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); answer(true, 0); } }}>
    <div ref={body}>
      <strong id="fill-password-title"><KeyRound aria-hidden="true" /> Sign in to {ask.site}?</strong>
      <div className="fill-logins" role="group" aria-label="Saved logins">
        {ask.usernames.map((username, at) => <button key={at} type="button" className="fill-login save-password-login"
          aria-label={`Fill login for ${username || 'no username'}`} onClick={() => answer(true, at + 1)}>
          <span>{username || 'No username'}</span>
          <span aria-hidden="true">••••••••</span>
        </button>)}
      </div>
      <p className="settings-note">Fills the saved password into this page. Manage logins in Settings → Passwords.</p>
      <div className="actions">
        <Button type="button" onClick={() => answer(true, 0)}>Not now</Button>
      </div>
    </div>
  </Glass>;
  if (ask.type === 'permission') return <Glass className={`chrome-popover page-dialog${card}`} variant="regular" role="alertdialog"
    aria-labelledby="page-dialog-title" aria-describedby="page-dialog-text" style={{position: 'fixed'}}
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); answer(true, 0); } }}>
    <div ref={body}>
      {/* Enter allows, Escape blocks. Enter counts only once the card has been up a moment,
          so a key meant for the page (a site can ask mid-typing) never allows by accident. */}
      <form onSubmit={event => { event.preventDefault(); if (performance.now() - opened.current >= PERMISSION_ARM_MS) answer(true, 1); }}>
        <strong id="page-dialog-title">{ask.origin}</strong>
        <p id="page-dialog-text">wants to {permissionText(ask.kind)}.</p>
        <div className="actions">
          <Button type="button" onClick={() => answer(true, 0)}>Block</Button>
          <Button type="submit" variant="filled">Allow</Button>
        </div>
      </form>
    </div>
  </Glass>;
  if (ask.type === 'external') return <Glass className={`chrome-popover page-dialog${card}`} variant="regular" role="alertdialog"
    aria-labelledby="page-dialog-title" aria-describedby="page-dialog-text" style={{position: 'fixed'}}
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); answer(false); } }}>
    <div ref={body}>
      {/* Not opening is the safe answer, so it has the focus and Enter. */}
      <form onSubmit={event => { event.preventDefault(); answer(false); }}>
        <strong id="page-dialog-title">Open in {ask.app ?? 'another app'}?</strong>
        <p id="page-dialog-text">{ask.site} wants to open a <code>{ask.scheme}:</code> link{ask.app ? ` in ${ask.app}` : ' in the app your computer uses for it'}.</p>
        <div className="actions">
          <Button type="button" onClick={() => answer(true, 1)}>Open</Button>
          <Button type="submit" variant="filled">Cancel</Button>
        </div>
      </form>
    </div>
  </Glass>;
  if (ask.type === 'signIn') return <SignInCard ask={ask} card={card} body={body} bridge={bridge} />;
  if (ask.type === 'crashed') return <Glass className={`chrome-popover page-dialog${card}`} variant="regular" role="alertdialog"
    aria-labelledby="page-dialog-title" aria-describedby="page-dialog-text" style={{position: 'fixed'}}
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); answer(false); } }}>
    <div ref={body}>
      <form onSubmit={event => { event.preventDefault(); answer(true); }}>
        <strong id="page-dialog-title">This page stopped working</strong>
        <p id="page-dialog-text">Reload it to try again.</p>
        <div className="actions">
          <Button type="button" onClick={() => answer(false)}>Not now</Button>
          <Button type="submit" variant="filled">Reload</Button>
        </div>
      </form>
    </div>
  </Glass>;
  if (ask.type === 'hung') return <Glass className={`chrome-popover page-dialog${card}`} variant="regular" role="alertdialog"
    aria-labelledby="page-dialog-title" aria-describedby="page-dialog-text" style={{position: 'fixed'}}
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); answer(false); } }}>
    <div ref={body}>
      {/* Waiting is the safe answer, so it has the focus and Enter. */}
      <form onSubmit={event => { event.preventDefault(); answer(false); }}>
        <strong id="page-dialog-title">This page isn’t responding</strong>
        <p id="page-dialog-text">You can wait for it, or stop it. Stopping loses anything you typed there.</p>
        <div className="actions">
          <Button type="button" onClick={() => answer(true)}>Stop page</Button>
          <Button type="submit" variant="filled">Wait</Button>
        </div>
      </form>
    </div>
  </Glass>;
  const downloads = ask.type === 'leave' ? ask.downloads ?? 0 : 0;
  const [title, message] = downloads ? ['Close Browsella?', downloads === 1 ? 'A download is still running. Closing cancels it.' : `${downloads} downloads are still running. Closing cancels them.`]
    : ask.type === 'leave' ? ['Leave this page?', 'Changes you made may not be saved.']
    : ask.type === 'reload' ? ['Reload this page?', 'Changes you made may not be saved.']
    : ask.type === 'repost' ? ['Send the form again?', 'This page came from a form you sent. Reloading sends it once more, which can repeat a purchase or a message.']
    : ask.type === 'notice' ? [ask.title, ask.text]
    : [`${ask.site} says`, ask.text];
  return <Glass className={`chrome-popover page-dialog${card}`} variant="regular" role={ask.type === 'alert' || ask.type === 'notice' ? 'alertdialog' : 'dialog'} aria-modal="true"
    aria-labelledby="page-dialog-title" aria-describedby="page-dialog-text" style={{position: 'fixed'}}
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); answer(ask.type === 'alert' || ask.type === 'notice'); } }}>
    <div ref={body}>
      <form onSubmit={event => { event.preventDefault(); answer(true); }}>
        <strong id="page-dialog-title">{title}</strong>
        <p id="page-dialog-text" tabIndex={message.length > 300 ? 0 : undefined}>{message}</p>
        {ask.type === 'prompt' && <Input autoComplete="off" aria-label="Your answer" value={text} onValueChange={setText} />}
        <div className="actions">
          {ask.type !== 'alert' && ask.type !== 'notice' && <Button type="button" onClick={() => answer(false)}>{ask.type === 'leave' || ask.type === 'reload' ? 'Stay' : 'Cancel'}</Button>}
          <Button type="submit" variant="filled">{downloads ? 'Close' : PAGE_DIALOG[ask.type]}</Button>
        </div>
      </form>
    </div>
  </Glass>;
}

/** HTTP authentication: the password stays in this card's state until it's sent, then the field is cleared. */
function SignInCard({ask, card, body, bridge}: {ask: Extract<Ask, {type: 'signIn'}>; card: string; body: RefObject<HTMLDivElement | null>; bridge: BrowserBridge}) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const send = (ok: boolean) => {
    bridge.dispatch({type: 'answer', id: ask.id, ok, text: ok ? username : '', item: 0, ...(ok && password ? {secret: password} : {})});
    setPassword('');
  };
  return <Glass className={`chrome-popover page-dialog${card}`} variant="regular" role="dialog"
    aria-labelledby="page-dialog-title" aria-describedby="page-dialog-text" style={{position: 'fixed'}}
    onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); send(false); } }}>
    <div ref={body}>
      <form onSubmit={event => { event.preventDefault(); send(true); }}>
        <strong id="page-dialog-title">Sign in to {ask.proxy ? 'the proxy' : ask.site}</strong>
        <p id="page-dialog-text">{ask.proxy ? `The proxy ${ask.site}` : ask.site} asks for a username and password{ask.realm ? ` for “${ask.realm}”` : ''}.{ask.site.startsWith('http://') ? ' This connection is not secure.' : ''}</p>
        <Input aria-label="Username" placeholder="Username" value={username} onValueChange={setUsername} autoComplete="username" maxLength={512} />
        <Input aria-label="Password" placeholder="Password" type="password" value={password} onValueChange={setPassword} autoComplete="current-password" maxLength={1024} />
        <div className="actions">
          <Button type="button" onClick={() => send(false)}>Cancel</Button>
          <Button type="submit" variant="filled">Sign in</Button>
        </div>
      </form>
    </div>
  </Glass>;
}
