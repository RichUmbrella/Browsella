// SPDX-License-Identifier: GPL-3.0-or-later
import { useLayoutEffect, useRef, type RefObject } from 'react';

/** `ms` at the user's animation speed; next to nothing when motion is reduced. */
export const motionMs = (ms: number) => matchMedia('(prefers-reduced-motion: reduce)').matches ? 0
  : ms * (parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--anim-scale')) || 1);

export const EASE = 'cubic-bezier(.2, 0, 0, 1)'; // --ease-emph

/** Tabs glide to their new places when the list changes (`key`), and new ones
 *  fade in. Only `translate`, `scale` and `opacity` move, so nothing is laid out again. */
export function useTabMotion(strip: RefObject<HTMLElement | null>, key: string) {
  const last = useRef<{width: number; places: Map<Element, {x: number; y: number}>} | null>(null);
  useLayoutEffect(() => {
    const nav = strip.current;
    if (!nav) return;
    const before = last.current;
    const places = new Map([...nav.querySelectorAll<HTMLElement>('.tab, .tab-group')].map(node => [node as Element, {x: node.offsetLeft, y: node.offsetTop}]));
    last.current = {width: nav.clientWidth, places};
    const duration = motionMs(220);
    // After a window resize the old places mean nothing.
    if (!before || before.width !== nav.clientWidth || duration < 1) return;
    for (const [node, now] of places) {
      const was = before.places.get(node);
      if (!was) node.animate([{opacity: 0, scale: .92}, {opacity: 1, scale: 1}], {duration, easing: EASE});
      // Added to a move still running, so a quick second change does not jump.
      else if (was.x !== now.x || was.y !== now.y) node.animate([{translate: `${was.x - now.x}px ${was.y - now.y}px`}, {translate: '0px 0px'}], {duration, easing: EASE, composite: 'add'});
    }
  }, [strip, key]);
}
