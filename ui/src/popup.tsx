// SPDX-License-Identifier: GPL-3.0-or-later
// The header of a pop-up window: Browsella's logo, whose page it is, and the
// window buttons. It has no bridge: the shell pushes what to show, and takes
// the buttons as (cancelled) navigations to browsella://popup/<action>.
import type { CSSProperties } from 'react';
import { createRoot } from 'react-dom/client';
import { Glass } from 'glisse';
import { Copy, Minus, ShieldAlert, ShieldCheck, Square, X } from 'lucide-react';
import { bindGlisseTheme, noPageMenu } from './appearance';
import 'glisse/styles.css';
import './style.css';

interface Bar {
  site: string; secure: boolean; maximized: boolean; controls: boolean; narrow: boolean; theme: string; vars: Record<string, string>;
  background?: { background: string; image: string; filter: string; overlay: number };
}

const act = (action: 'minimize' | 'maximize' | 'close') => location.assign(`browsella://popup/${action}`);

function PopupBar({bar}: {bar: Bar}) {
  const art = bar.background;
  return <header className="popup-bar" data-narrow={bar.narrow || undefined}>
    {art && <div className="app-background" data-glisse-backdrop="" aria-hidden="true"
      style={{'--bg-solid': art.background, '--bg-image': (art.image || 'none').replace('url("media/', 'url("/media/'), '--bg-filter': art.filter || 'none', '--bg-dim': art.overlay} as CSSProperties}>
      <div className="app-background-image" /><div className="app-background-dim" />
    </div>}
    <img src="media/logo.png" alt="Browsella" width="20" height="20" />
    <Glass className="popup-site" variant="regular" role="status" aria-label="Site">
      {bar.secure ? <ShieldCheck aria-hidden="true" /> : <ShieldAlert aria-hidden="true" />}<span>{bar.site}</span>
    </Glass>
    {bar.controls && <div className="window-controls" role="group" aria-label="Window controls">
      <button type="button" aria-label="Minimize window" title="Minimize" onClick={() => act('minimize')}><Minus /></button>
      <button type="button" aria-label={bar.maximized ? 'Restore window' : 'Maximize window'} title={bar.maximized ? 'Restore' : 'Maximize'}
        onClick={() => act('maximize')}>{bar.maximized ? <Copy /> : <Square />}</button>
      <button type="button" className="window-close" aria-label="Close window" title="Close" onClick={() => act('close')}><X /></button>
    </div>}
  </header>;
}

bindGlisseTheme();
noPageMenu();
document.documentElement.style.setProperty('zoom', 'var(--ui-scale)');
const root = createRoot(document.getElementById('root')!);
// Here, not in an effect: the shell's first message comes right at load.
addEventListener('browsella-bar', event => {
  const bar = (event as CustomEvent<Bar>).detail;
  document.documentElement.dataset.theme = bar.theme;
  for (const [name, value] of Object.entries(bar.vars)) document.documentElement.style.setProperty(name, value);
  root.render(<PopupBar bar={bar} />);
});
