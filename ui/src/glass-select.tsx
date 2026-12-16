// SPDX-License-Identifier: GPL-3.0-or-later
// A choice from a list, drawn in the page as glass. A <select>'s list is
// Chromium's own pop-up, in its own style, outside the Glisse look.
import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Button, Glass } from 'glisse';
import { Check, ChevronDown } from 'lucide-react';

export interface Choice<T extends string | number> { value: T; label: string }

type Place = {top?: number; bottom?: number; left: number; minWidth: number};

/** The interface scale: positions measured on screen are divided by it, as the root's CSS zoom scales them again. */
export const uiZoom = () => parseFloat(getComputedStyle(document.documentElement).zoom) || 1;
const below = (at: DOMRect): Place => { const z = uiZoom(); return {top: (at.bottom + 4) / z, left: at.left / z, minWidth: at.width / z}; };

export function GlassSelect<T extends string | number>({value, options, onChange, label, labelledBy}: {
  value: T; options: readonly Choice<T>[]; onChange: (value: T) => void;
  /** Its name; or `labelledBy`, the id of the text that names it. */
  label?: string; labelledBy?: string;
}) {
  const [open, setOpen] = useState<Place | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();
  const current = options.find(option => option.value === value);
  const close = (refocus: boolean) => { setOpen(null); if (refocus) trigger.current?.focus(); };
  useEffect(() => {
    if (!open) return;
    const away = (event: Event) => {
      const target = event.target as Node;
      if (!trigger.current?.contains(target) && !list.current?.contains(target)) close(false);
    };
    document.addEventListener('pointerdown', away);
    // Close on a scroll that moves the trigger, not on one that only settles.
    const top = trigger.current?.getBoundingClientRect().top ?? 0;
    const moved = () => { if (Math.abs((trigger.current?.getBoundingClientRect().top ?? 0) - top) > 2) setOpen(null); };
    document.addEventListener('scroll', moved, true);
    return () => { document.removeEventListener('pointerdown', away); document.removeEventListener('scroll', moved, true); };
  }, [open]);
  // Below the button, or above it when that would leave the window; the chosen item takes focus.
  useLayoutEffect(() => {
    const box = list.current?.getBoundingClientRect(), at = trigger.current?.getBoundingClientRect();
    if (open?.top !== undefined && box && at && box.bottom > window.innerHeight) {
      setOpen({...open, top: undefined, bottom: (window.innerHeight - at.top + 4) / uiZoom()});
      return;
    }
    (list.current?.querySelector<HTMLElement>('[aria-selected="true"]') ?? list.current?.querySelector<HTMLElement>('[role="option"]'))?.focus();
  }, [open]);
  const choose = (next: T) => { close(true); if (next !== value) onChange(next); };
  return <>
    <Button ref={trigger} size="sm" type="button" className="glass-select" aria-haspopup="listbox" aria-expanded={!!open}
      aria-label={label ? `${label}: ${current?.label ?? ''}` : undefined}
      aria-labelledby={labelledBy ? `${labelledBy} ${id}-value` : undefined}
      onClick={() => {
        setOpen(open ? null : below(trigger.current!.getBoundingClientRect()));
      }}
      onKeyDown={event => {
        if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
        event.preventDefault();
        setOpen(below(trigger.current!.getBoundingClientRect()));
      }}>
      <span id={`${id}-value`}>{current?.label ?? ''}</span><ChevronDown aria-hidden="true" />
    </Button>
    {/* In the body: Settings cards clip what overflows them, even when fixed. */}
    {open && createPortal(<Glass ref={list} className="glass-select-list" variant="regular" role="listbox"
      aria-label={label} aria-labelledby={labelledBy} style={open}
      onKeyDown={event => {
        const items = [...(list.current?.querySelectorAll<HTMLElement>('[role="option"]') ?? [])];
        const at = items.indexOf(document.activeElement as HTMLElement);
        const move = {ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: items.length - 1}[event.key];
        if (move !== undefined) { event.preventDefault(); items[Math.max(0, Math.min(items.length - 1, move))]?.focus(); }
        else if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); close(true); }
        else if (event.key === 'Tab') close(true); // Tab then goes on from the button
      }}>
      {options.map(option => <button key={String(option.value)} type="button" role="option" aria-selected={option.value === value}
        onClick={() => choose(option.value)}>
        <span>{option.label}</span>{option.value === value && <Check aria-hidden="true" />}
      </button>)}
    </Glass>, document.body)}
  </>;
}
