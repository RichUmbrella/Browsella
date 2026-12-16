// SPDX-License-Identifier: GPL-3.0-or-later
// A colour choice drawn in the page: <input type="color"> opens the system's
// colour dialog in a window of its own.
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Glass, Input, Slider } from 'glisse';
import { uiZoom } from './glass-select';

type Hsl = [number, number, number];

export function hexToHsl(hex: string): Hsl {
  const n = parseInt(hex.slice(1), 16);
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map(v => v / 255);
  const max = Math.max(r, g, b), min = Math.min(r, g, b), l = (max + min) / 2, d = max - min;
  if (!d) return [0, 0, Math.round(l * 100)];
  const s = d / (1 - Math.abs(2 * l - 1));
  const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [Math.round((h * 60 + 360) % 360), Math.round(s * 100), Math.round(l * 100)];
}

export function hslToHex([h, s, l]: Hsl): string {
  const a = (s / 100) * Math.min(l / 100, 1 - l / 100);
  const f = (n: number) => {
    const k = (n + h / 30) % 12;
    return Math.round(255 * (l / 100 - a * Math.max(-1, Math.min(k - 3, 9 - k, 1)))).toString(16).padStart(2, '0');
  };
  return `#${f(0)}${f(8)}${f(4)}`;
}

const HEX = /^#[0-9a-f]{6}$/i;

export function ColourField({value, onChange, label}: {value: string; onChange: (hex: string) => void; label: string}) {
  // Where the panel opens, against the window: Settings cards clip what overflows them.
  const [open, setOpen] = useState<{top?: number; bottom?: number; right: number} | null>(null);
  const [hsl, setHsl] = useState<Hsl>(() => hexToHsl(HEX.test(value) ? value : '#8fb8ff'));
  const [text, setText] = useState(value);
  const root = useRef<HTMLSpanElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => { if (HEX.test(value)) { setText(value); if (hslToHex(hsl) !== value.toLowerCase()) setHsl(hexToHsl(value)); } },
    // Follow outside changes only; `hsl` keeps the hue while saturation is 0.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [value]);
  useEffect(() => {
    if (!open) return;
    const away = (event: Event) => {
      const target = event.target as Node;
      if (!root.current?.contains(target) && !panel.current?.contains(target)) setOpen(null);
    };
    document.addEventListener('pointerdown', away);
    // Close on a scroll that moves the trigger, not on one that only settles.
    const top = root.current?.getBoundingClientRect().top ?? 0;
    const moved = () => { if (Math.abs((root.current?.getBoundingClientRect().top ?? 0) - top) > 2) setOpen(null); };
    document.addEventListener('scroll', moved, true);
    return () => { document.removeEventListener('pointerdown', away); document.removeEventListener('scroll', moved, true); };
  }, [open]);
  // Below the swatch, or above it when that would leave the window.
  useLayoutEffect(() => {
    const box = panel.current?.getBoundingClientRect(), at = root.current?.getBoundingClientRect();
    // Settings' floating search bar covers the bottom of the window.
    const floor = Math.min(window.innerHeight, document.querySelector('.settings-search')?.getBoundingClientRect().top ?? Infinity);
    if (open?.top !== undefined && box && at && box.bottom > floor) setOpen({bottom: (window.innerHeight - at.top + 6) / uiZoom(), right: open.right});
  }, [open]);
  // The panel sits at the end of the page: bring the keyboard there.
  useEffect(() => { if (open) panel.current?.querySelector<HTMLElement>('input, [role="slider"]')?.focus(); }, [!open]);
  const pick = (next: Hsl) => { setHsl(next); onChange(hslToHex(next)); };
  const channel = (at: 0 | 1 | 2, name: string, max: number) => <label className="colour-channel">{name}
    <Slider aria-label={`${label}: ${name.toLowerCase()}`} min={0} max={max} step={1} value={hsl[at]}
      onValueChange={v => pick(hsl.map((old, i) => i === at ? v : old) as Hsl)} /></label>;
  const escape = (event: React.KeyboardEvent) => {
    if (event.key === 'Escape' && open) { event.preventDefault(); event.stopPropagation(); setOpen(null); root.current?.querySelector('button')?.focus(); }
    // The panel sits at the end of the page: tabbing out of either end comes back to the swatch.
    if (event.key === 'Tab' && open && panel.current) {
      const stops = [...panel.current.querySelectorAll<HTMLElement>('input, [role="slider"]')];
      if (document.activeElement === (event.shiftKey ? stops[0] : stops.at(-1))) {
        event.preventDefault(); setOpen(null); root.current?.querySelector('button')?.focus();
      }
    }
  };
  return <span ref={root} className="colour-field" onKeyDown={escape}>
    <button type="button" className="colour-swatch" style={{background: HEX.test(value) ? value : undefined}}
      aria-label={`${label}: ${value || 'not set'}`} aria-expanded={!!open} aria-haspopup="dialog" onClick={event => {
        const at = event.currentTarget.getBoundingClientRect();
        // Right-aligned to the swatch, but never past the window's left edge (264 = the panel's width with its margin).
        const right = Math.max(8, Math.min(window.innerWidth - at.right, window.innerWidth - 264 * uiZoom()));
        setOpen(open ? null : {top: (at.bottom + 6) / uiZoom(), right: right / uiZoom()});
      }} />
    {/* In the body: a Settings card's backdrop filter would clip it even when fixed. */}
    {open && createPortal(<Glass ref={panel} className="colour-panel" variant="regular" role="dialog" aria-label={label}
      style={open} onKeyDown={escape}>
      {channel(0, 'Hue', 359)}
      {channel(1, 'Saturation', 100)}
      {channel(2, 'Lightness', 100)}
      <Input size="sm" aria-label={`${label}: hex code`} value={text} maxLength={7} spellCheck={false}
        // "8fb8ff" counts too: the # is easy to leave out when pasting.
        onValueChange={next => { setText(next); const hex = next.trim().replace(/^(?!#)/, '#'); if (HEX.test(hex)) { setHsl(hexToHsl(hex)); onChange(hex.toLowerCase()); } }} />
    </Glass>, document.body)}
  </span>;
}
