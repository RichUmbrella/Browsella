// SPDX-License-Identifier: GPL-3.0-or-later
export type ShortcutAction =
  | 'search' | 'newTab' | 'newTabAt' | 'closeTab' | 'closeLeft' | 'reopenTab'
  | 'cycleNext' | 'cyclePrev' | 'reload' | 'history' | 'downloads' | 'bookmarks' | 'sidebar'
  | 'find' | 'reader' | 'zen' | 'bookmark' | 'print';

export interface ShortcutDefinition {
  id: ShortcutAction;
  label: string;
  combo: string;
  nativeOnly?: boolean;
}

export type Bindings = Record<ShortcutAction, string>;

export const SHORTCUTS: readonly ShortcutDefinition[] = [
  { id: 'search', label: 'Search / URL', combo: 'ctrl+l' },
  { id: 'newTab', label: 'New tab', combo: 'ctrl+t' },
  { id: 'newTabAt', label: 'New tab beside active', combo: 'ctrl+alt+t' },
  { id: 'closeTab', label: 'Close tab', combo: 'ctrl+w' },
  { id: 'closeLeft', label: 'Close tabs left', combo: 'ctrl+shift+w' },
  { id: 'reopenTab', label: 'Reopen closed tab', combo: 'ctrl+shift+t' },
  { id: 'cycleNext', label: 'Next tab', combo: 'ctrl+tab' },
  { id: 'cyclePrev', label: 'Previous tab', combo: 'ctrl+shift+tab' },
  { id: 'reload', label: 'Reload', combo: 'ctrl+r' },
  { id: 'history', label: 'History', combo: 'ctrl+h' },
  { id: 'downloads', label: 'Downloads', combo: 'ctrl+j' },
  { id: 'bookmarks', label: 'Bookmarks manager', combo: 'ctrl+shift+o' },
  { id: 'sidebar', label: 'Sidebar', combo: 'ctrl+b' },
  { id: 'find', label: 'Find in page', combo: 'ctrl+f', nativeOnly: true },
  { id: 'reader', label: 'Reader', combo: 'ctrl+alt+r' },
  { id: 'zen', label: 'Zen mode', combo: 'ctrl+alt+z' },
  { id: 'bookmark', label: 'Bookmark page', combo: 'ctrl+d' },
  { id: 'print', label: 'Print page', combo: 'ctrl+p', nativeOnly: true },
];

const STORAGE_KEY = 'shortcuts';
const MODIFIERS = ['ctrl', 'alt', 'shift'] as const;

/** Default bindings, used when nothing valid is stored. */
export function defaultBindings(): Bindings {
  return Object.fromEntries(SHORTCUTS.map(def => [def.id, def.combo])) as Bindings;
}

/**
 * Merge a stored map over the defaults, keeping only known actions and valid
 * canonical combos. Used for both localStorage and shell-provided bindings.
 */
export function normalizeBindings(saved: Record<string, unknown>): Bindings {
  const bindings = defaultBindings();
  for (const def of SHORTCUTS) {
    const value = saved[def.id];
    if (typeof value === 'string' && isValidCombo(value)) bindings[def.id] = value;
  }
  return bindings;
}

/**
 * Parse a stored binding map, falling back to defaults per action so an
 * unknown or hand-edited value cannot leave an action unreachable.
 */
export function loadBindings(): Bindings {
  try {
    return normalizeBindings(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}') as Record<string, unknown>);
  } catch {
    return defaultBindings();
  }
}

export function sameBindings(left: Bindings, right: Bindings) {
  return SHORTCUTS.every(def => left[def.id] === right[def.id]);
}

export function saveBindings(bindings: Bindings) {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(bindings));
}

/** Canonical form: fixed modifier order, lowercase key. */
export function isValidCombo(combo: string) {
  const parts = combo.split('+');
  const key = parts.pop();
  if (!key || parts.some(part => !(MODIFIERS as readonly string[]).includes(part))) return false;
  if (parts.length !== new Set(parts).size) return false;
  const hasCommand = parts.includes('ctrl') || parts.includes('alt');
  return hasCommand && (key === 'tab' || /^[a-z0-9]$/.test(key));
}

/** Build the canonical combo for a keydown, or null if it is not bindable. */
export function comboFromEvent(event: KeyboardEvent): string | null {
  const key = event.key.toLowerCase();
  if (['control', 'alt', 'shift', 'meta'].includes(key)) return null;
  const normalized = key === ' ' ? 'space' : key;
  const parts: string[] = [];
  if (event.ctrlKey) parts.push('ctrl');
  if (event.altKey) parts.push('alt');
  if (event.shiftKey) parts.push('shift');
  const combo = [...parts, normalized].join('+');
  // Escape and plain typing are reserved for the page/chrome; Meta chords
  // belong to the desktop environment.
  if (!isValidCombo(combo)) return null;
  return combo;
}

export function matchesBinding(combo: string, event: KeyboardEvent) {
  const pressed = comboFromEvent(event);
  return pressed !== null && pressed === combo;
}

/** Display tokens, e.g. `ctrl+shift+w` → ['Ctrl', 'Shift', 'W']. */
export function formatCombo(combo: string): string[] {
  return combo.split('+').map(part => {
    if (part === 'ctrl') return 'Ctrl';
    if (part === 'alt') return 'Alt';
    if (part === 'shift') return 'Shift';
    if (part === 'tab') return 'Tab';
    if (part === 'space') return 'Space';
    return part.toUpperCase();
  });
}
