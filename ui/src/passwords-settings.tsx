// SPDX-License-Identifier: GPL-3.0-or-later
import { useEffect, useState } from 'react';
import { Button, Input, Switch } from 'glisse';
import { Copy, Eye, EyeOff } from 'lucide-react';
import type { BrowserBridge, BrowserState } from './bridge';

const STORE_NOTE: Record<NonNullable<BrowserState['passwordStore']>, string> = {
  'keyring': 'Saved passwords are encrypted on this computer, with a key kept in your system keyring.',
  'no-keyring': 'No system keyring was found, so passwords saved now are kept only until Browsella closes.',
  'keyring-locked': 'Your keyring is locked or unavailable, so saved passwords can’t be opened now. New ones are kept until Browsella closes.',
  'unavailable': 'Passwords are not saved in private windows.',
};

/** The https origin a typed website stands for, as the shell reads it; null if it isn't one. */
export function typedSite(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  try {
    const url = new URL(trimmed.includes('://') ? trimmed : `https://${trimmed}`);
    return url.protocol === 'https:' && url.hostname ? url.origin : null;
  } catch { return null; }
}

const host = (origin: string) => { try { return new URL(origin).host; } catch { return origin; } };

type Login = NonNullable<BrowserState['passwords']>[number];

/** Settings → Passwords: names are listed; a password is fetched only when the user asks to see or copy it. */
export function PasswordsSection({browser, bridge, copy}: {browser: BrowserState; bridge: BrowserBridge; copy: (text: string) => void}) {
  const [shown, setShown] = useState<Record<string, string>>({});
  const [editing, setEditing] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [draft, setDraft] = useState({username: '', password: ''});
  const [adding, setAdding] = useState({site: '', username: '', password: ''});
  const [addError, setAddError] = useState('');
  const add = (event: React.FormEvent) => {
    event.preventDefault();
    const origin = typedSite(adding.site);
    if (!origin) { setAddError('Enter a website such as example.com. Only https sites can be filled.'); return; }
    if (!adding.password) { setAddError('Enter the password.'); return; }
    if ((browser.passwords ?? []).some(login => login.origin === origin && login.username === adding.username)) {
      setAddError('This site already has a login with that username.'); return;
    }
    bridge.dispatch({type: 'addPassword', site: adding.site, username: adding.username, password: adding.password});
    setAdding({site: '', username: '', password: ''}); setAddError('');
  };
  // The form goes away with the focus in it: hand the keyboard back to the row's Edit button.
  const endEdit = (id: string) => {
    setEditing(null); setClash(false);
    // The row may come back under a new key once the shell answers: look for it for a few frames.
    let tries = 10;
    const find = () => { const button = document.querySelector<HTMLElement>(`[data-edit="${CSS.escape(id)}"]`); if (button) button.focus(); else if (--tries) requestAnimationFrame(find); };
    requestAnimationFrame(find);
  };
  // Trying the keyring again: it can wait on an unlock prompt, so ask for the result until it changes.
  const reopening = !!browser.passwordStoreBusy;
  const [startingOver, setStartingOver] = useState(false);
  const locked = browser.passwordStore === 'keyring-locked';
  useEffect(() => {
    if (!reopening) return;
    const ask = setInterval(() => bridge.dispatch({type: 'getPasswords'}), 1000);
    return () => clearInterval(ask);
  }, [reopening, bridge]);
  const reopen = (fresh: boolean) => { setStartingOver(false); bridge.dispatch({type: 'reopenVault', fresh}); };
  const key = (login: Login) => `${login.origin}\n${login.username}`;
  const [unreadable, setUnreadable] = useState(false);
  const [clash, setClash] = useState(false);
  const reveal = async (login: Login) => {
    const password = await bridge.revealPassword(login.origin, login.username);
    setUnreadable(password === null);
    return password;
  };
  const logins = browser.passwords ?? [];
  const off = !!browser.passwordManagerOff;
  return <section className="settings-section" aria-label="Passwords">
    <h2>Passwords</h2>
    {!browser.isPrivate && <div className="setting"><span id="password-manager">Password manager</span>
      <span className="setting-switch"><span className="setting-state">{off ? 'Off' : 'On'}</span>
      <Switch aria-labelledby="password-manager" checked={!off}
        onCheckedChange={enabled => { bridge.dispatch({type: 'setPasswordManager', enabled}); bridge.dispatch({type: 'getPasswords'}); }} /></span></div>}
    {off ? <p className="settings-note">Browsella doesn’t offer to save, fill or import passwords. Logins you already saved are kept, and come back when you turn this on.</p> : <>
    <p className="settings-note">{STORE_NOTE[browser.passwordStore ?? 'unavailable']} After you sign in, Browsella offers to save the password; on a site with a saved login, the key in the address bar fills it in.</p>
    {(locked || browser.passwordStore === 'no-keyring') && <>
      <div className="setting"><span role="status">{reopening ? 'Waiting for the keyring…' : 'Saved passwords aren’t available'}</span>
        <span className="actions">
          <Button size="sm" disabled={reopening} onClick={() => reopen(false)}>Try again</Button>
          {locked && <Button size="sm" disabled={reopening} destructive={startingOver} onBlur={() => setStartingOver(false)}
            onClick={() => startingOver ? reopen(true) : setStartingOver(true)}>{startingOver ? 'Start over?' : 'Start over'}</Button>}
        </span></div>
      {locked && <p className="settings-note">Start over only if your keyring was reset. Browsella tries the saved passwords once more, then begins an empty list. The old file stays in the profile folder as passwords.vault.bad.</p>}
    </>}
    {browser.passwordStore === 'keyring' && browser.passwords !== undefined && !logins.length && <p className="settings-note">No saved passwords yet.</p>}
    {unreadable && <p className="settings-note" role="alert">Couldn’t read that password from the keyring.</p>}
    {logins.length > 0 && <ul className="password-list">
      {logins.map(login => {
        const id = key(login);
        if (editing === id) return <li key={id} className="password-row editing">
          <form className="password-edit" onSubmit={event => {
            event.preventDefault();
            // The shell refuses a second login with the same username on a site: say so and keep the form.
            if (draft.username !== login.username && logins.some(other => other.origin === login.origin && other.username === draft.username)) { setClash(true); return; }
            bridge.dispatch({type: 'editPassword', origin: login.origin, username: login.username,
              newUsername: draft.username, ...(draft.password ? {password: draft.password} : {})});
            endEdit(key({origin: login.origin, username: draft.username})); setShown(({[id]: _, ...rest}) => rest);
          }}>
            <span className="page-row-title">{host(login.origin)}</span>
            <Input size="sm" aria-label="Username" autoFocus value={draft.username} aria-invalid={clash || undefined} aria-describedby={clash ? 'password-clash' : undefined}
              onValueChange={username => { setClash(false); setDraft(d => ({...d, username})); }} autoComplete="off" />
            <Input size="sm" aria-label="Password" type="password" value={draft.password} onValueChange={password => setDraft(d => ({...d, password}))} autoComplete="new-password" />
            {clash && <span id="password-clash" className="settings-note" role="alert">This site already has a login with that username.</span>}
            <span className="password-actions">
              <Button size="sm" type="button" onClick={() => endEdit(id)}>Cancel</Button>
              <Button size="sm" type="submit" variant="filled">Save</Button>
            </span>
          </form>
        </li>;
        const visible = shown[id];
        return <li key={id} className="password-row">
          <span className="password-main">
            <span className="page-row-title" title={login.origin}>{host(login.origin)}</span>
            <span className="page-row-url">{login.username || 'No username'}</span>
          </span>
          <span className={`password-value${visible === undefined ? ' masked' : ''}`} aria-label={visible === undefined ? 'Password hidden' : undefined}>
            {visible ?? '••••••••'}
          </span>
          <span className="password-actions">
            <button type="button" className="dl-copy" aria-label={`${visible === undefined ? 'Show' : 'Hide'} password for ${login.username || 'no username'} at ${host(login.origin)}`}
              title={visible === undefined ? 'Show password' : 'Hide password'}
              onClick={async () => {
                if (visible !== undefined) { setShown(({[id]: _, ...rest}) => rest); return; }
                const password = await reveal(login);
                if (password !== null) setShown(s => ({...s, [id]: password}));
              }}>{visible === undefined ? <Eye aria-hidden="true" /> : <EyeOff aria-hidden="true" />}</button>
            <button type="button" className="dl-copy" aria-label={`Copy password for ${login.username || 'no username'} at ${host(login.origin)}`} title="Copy password"
              onClick={async () => { const password = await reveal(login); if (password !== null) copy(password); }}><Copy aria-hidden="true" /></button>
            <Button size="sm" aria-label={`Edit login for ${login.username || 'no username'} at ${host(login.origin)}`} data-edit={id} onClick={async () => { setDraft({username: login.username, password: (await reveal(login)) ?? ''}); setEditing(id); setDeleting(null); }}>Edit</Button>
            <Button size="sm" aria-label={`${deleting === id ? 'Confirm: delete' : 'Delete'} login for ${login.username || 'no username'} at ${host(login.origin)}`} destructive={deleting === id}
              onClick={() => { if (deleting === id) { bridge.dispatch({type: 'deletePassword', origin: login.origin, username: login.username}); setDeleting(null); } else setDeleting(id); }}
              onBlur={() => setDeleting(value => value === id ? null : value)}>{deleting === id ? 'Delete?' : 'Delete'}</Button>
          </span>
        </li>;
      })}
    </ul>}
    {browser.passwordStore !== undefined && browser.passwordStore !== 'unavailable' && <form className="password-add" onSubmit={add} aria-label="Add a login">
      <h3>Add a login</h3>
      <div className="password-edit">
        <Input size="sm" aria-label="Website" placeholder="example.com" value={adding.site} maxLength={2048} autoComplete="off"
          aria-invalid={addError && !typedSite(adding.site) ? true : undefined} aria-describedby={addError ? 'password-add-error' : undefined} onValueChange={site => { setAddError(''); setAdding(a => ({...a, site})); }} />
        <Input size="sm" aria-label="Username" placeholder="Username" value={adding.username} maxLength={512} autoComplete="off"
          aria-invalid={addError.startsWith('This site') || undefined} aria-describedby={addError ? 'password-add-error' : undefined}
          onValueChange={username => { setAddError(''); setAdding(a => ({...a, username})); }} />
        <Input size="sm" aria-label="Password" type="password" placeholder="Password" value={adding.password} maxLength={1024} autoComplete="new-password"
          onValueChange={password => { setAddError(''); setAdding(a => ({...a, password})); }} />
        <Button size="sm" type="submit" variant="filled">Add</Button>
      </div>
      {addError && <p id="password-add-error" className="settings-note" role="alert">{addError}</p>}
    </form>}
    {(browser.neverSave?.length ?? 0) > 0 && <>
      <h3 className="password-never-title">Never saved for</h3>
      {browser.neverSave!.map(origin => <div key={origin} className="setting">
        <span>{host(origin)}</span>
        <Button size="sm" aria-label={`Remove ${host(origin)}`} title="Offer to save passwords here again" onClick={() => bridge.dispatch({type: 'forgetNeverSave', origin})}>Remove</Button>
      </div>)}
    </>}
    </>}
  </section>;
}
