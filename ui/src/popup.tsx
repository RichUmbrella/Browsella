// SPDX-License-Identifier: GPL-3.0-or-later
// The header of a pop-up card: Browsella's logo, whose page it is, and Close. It has no bridge: the shell pushes what to show, and takes
// the buttons as (cancelled) navigations to browsella://popup/<action>.
import type { CSSProperties } from 'react';
import { createRoot } from 'react-dom/client';
import { Glass } from 'glisse';
import { ShieldAlert, ShieldCheck, X } from 'lucide-react';
import { bindGlisseTheme, noPageMenu } from './appearance';
import 'glisse/styles.css';
import './style.css';

interface Bar {
  site: string; secure: boolean; maximized: boolean; controls: boolean; narrow: boolean; theme: string; vars: Record<string, string>;
  background?: { background: string; image: string; filter: string; overlay: number };
  /** The page just outside a card's corners (tl, tr, bl, br), shown in its rounded corners. */
  under?: string[];
  /** In a pop-up window: the header is only the strip, so it meets the page square at the bottom. */
  window?: boolean;
  /** A photo of the screen round a card, `inset` (l, t, r, b) DIP wide: its shadow falls on it. */
  shadow?: { image: string; inset: [number, number, number, number] };
}

const act = (action: 'close') => location.assign(`browsella://popup/${action}`);

function PopupBar({bar}: {bar: Bar}) {
  const art = bar.background;
  return <header className="popup-bar" data-narrow={bar.narrow || undefined}>
    {art && <div className="app-background" data-glisse-backdrop="" aria-hidden="true"
      style={{'--bg-solid': art.background, '--bg-image': (art.image || 'none').replace('url("media/', 'url("/media/'), '--bg-filter': art.filter || 'none', '--bg-dim': art.overlay} as CSSProperties}>
      <div className="app-background-image" /><div className="app-background-dim" />
    </div>}
    <img src="media/logo.png" alt="Browsella" width="20" height="20" />
    <Glass className="popup-site" variant="regular" role="status" aria-label={bar.secure ? 'Site, secure connection' : 'Site, not secure'}>
      {bar.secure ? <ShieldCheck aria-hidden="true" /> : <ShieldAlert aria-hidden="true" />}<span>{bar.site}</span>
    </Glass>
    <div className="window-controls" role="group" aria-label="Pop-up controls">
      <button type="button" className="window-close" aria-label="Close pop-up" title="Close" onClick={() => act('close')}><X aria-hidden="true" /></button>
    </div>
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
  const [tl, tr, bl, br] = bar.under ?? [];
  const html = document.documentElement;
  // The photo also holds the card as it was: its corners get the page colour from just outside them.
  const corner = (c: string | undefined, x: string, y: string) =>
    c ? `linear-gradient(${c}, ${c}) ${x} ${y} calc(var(--shadow-${y[0]}) / var(--ui-scale, 1)) / 14px 14px no-repeat, ` : '';
  const sides = (x: 'left' | 'right') => `${x} calc(var(--shadow-${x[0]}) / var(--ui-scale, 1))`;
  html.style.background = bar.shadow
    ? corner(tl, sides('left'), 'top') + corner(tr, sides('right'), 'top') + corner(bl, sides('left'), 'bottom') + corner(br, sides('right'), 'bottom')
      + `url(data:image/png;base64,${bar.shadow.image}) 0 0 / 100% 100% no-repeat`
    : tl && tr && bl && br ? `linear-gradient(to right, ${tl} 50%, ${tr} 50%) top / 100% 50% no-repeat, linear-gradient(to right, ${bl} 50%, ${br} 50%) bottom / 100% 50% no-repeat`
    : '';
  html.toggleAttribute('data-shadow', !!bar.shadow);
  html.toggleAttribute('data-window', !!bar.window);
  (['l', 't', 'r', 'b'] as const).forEach((side, i) => html.style.setProperty(`--shadow-${side}`, `${bar.shadow?.inset[i] ?? 0}px`));
  root.render(<PopupBar bar={bar} />);
});
