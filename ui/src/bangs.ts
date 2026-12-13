// SPDX-License-Identifier: GPL-3.0-or-later
// Offline omnibox bangs: a small local dataset that resolves `!trigger query`
// inputs without contacting any network service.

export interface Bang {
  trigger: string;
  url: string;
}

export const BANG_DATA: readonly Bang[] = [
  { trigger: '!google', url: 'https://www.google.com/search?q=%s' },
  { trigger: '!bing', url: 'https://www.bing.com/search?q=%s' },
  { trigger: '!duck', url: 'https://duckduckgo.com/?q=%s' },
  { trigger: '!yahoo', url: 'https://search.yahoo.com/search?p=%s' },
  { trigger: '!wikipedia', url: 'https://en.wikipedia.org/?search=%s' },
];

export interface Engine {
  id: string;
  label: string;
  url: string;
}

export const ENGINES: readonly Engine[] = [
  { id: 'google', label: 'Google', url: 'https://www.google.com/search?q=%s' },
  { id: 'bing', label: 'Bing', url: 'https://www.bing.com/search?q=%s' },
  { id: 'duck', label: 'DuckDuckGo', url: 'https://duckduckgo.com/?q=%s' },
  { id: 'brave', label: 'Brave Search', url: 'https://search.brave.com/search?q=%s' },
];

export const DEFAULT_ENGINE = 'google';
const CUSTOM_ENGINES_KEY = 'custom-engines';

export function isValidEngineUrl(url: string): boolean {
  if (!url.includes('%s')) return false;
  try {
    const parsed = new URL(url.replace('%s', 'query'));
    return parsed.protocol === 'https:' || parsed.protocol === 'http:';
  } catch {
    return false;
  }
}

export function loadCustomEngines(): Engine[] {
  try {
    const raw = JSON.parse(localStorage.getItem(CUSTOM_ENGINES_KEY) ?? '[]');
    if (!Array.isArray(raw)) return [];
    return raw.filter((item): item is Engine =>
      Boolean(item && typeof item.id === 'string' && typeof item.label === 'string'
        && typeof item.url === 'string' && item.id.trim() && item.label.trim() && isValidEngineUrl(item.url)));
  } catch {
    return [];
  }
}

export function saveCustomEngines(engines: readonly Engine[]) {
  localStorage.setItem(CUSTOM_ENGINES_KEY, JSON.stringify(engines));
}

export function allEngines(custom: readonly Engine[] = []): readonly Engine[] {
  return [...ENGINES, ...custom];
}

export function resolveEngine(input: string, custom: readonly Engine[] = []): Engine {
  return allEngines(custom).find(engine => engine.id === input) ?? ENGINES[0];
}

export function searchUrl(query: string, engineId: string, custom: readonly Engine[] = []): string {
  const engine = resolveEngine(engineId, custom);
  return engine.url.replace('%s', encodeURIComponent(query));
}

export function resolveBang(input: string, custom: readonly Engine[] = []): string | null {
  const match = input.trim().match(/^(![a-z0-9-]+)(?:\s+(.+))?$/i);
  if (!match) return null;
  const trigger = match[1].toLowerCase();
  const bang = BANG_DATA.find(entry => entry.trigger.toLowerCase() === trigger)
    ?? custom.map(engine => ({ trigger: `!${engine.id.toLowerCase()}`, url: engine.url }))
      .find(entry => entry.trigger === trigger);
  if (!bang) return null;
  const query = (match[2] ?? '').trim();
  if (!query) return null;
  return bang.url.replace('%s', encodeURIComponent(query));
}

/** True when the shell will open the input as a page (http/https, the start
 *  page, a local file, or a bare host such as example.com or localhost:3000); anything else,
 *  "todo: buy milk" or "about:blank" included, is searched. */
export function looksLikeUrl(input: string): boolean {
  if (/^(file:\/\/\/|~?\/)\S/i.test(input)) return true; // local files: file:///…, /path, ~/path
  return !/\s/.test(input) && (/^https?:\/\/./i.test(input) || /^browsella:\/\/start\/?$/i.test(input)
    || (!/^[a-z][a-z0-9+.-]*:\/\//i.test(input) && /^([^:/]+(\.[^:/]+|:\d+)|localhost([/?#]|$))/i.test(input)));
}
