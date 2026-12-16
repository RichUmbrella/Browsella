// Inline address completion: "exa" -> "example.com", from sites already visited.
export type Visited = { url: string; weight: number };

// The address as people type it: no scheme, no "www.", no trailing slash on a bare host.
export function bareAddress(url: string): string | null {
  let u: URL;
  try { u = new URL(url); } catch { return null; }
  if (u.protocol !== 'https:' && u.protocol !== 'http:') return null;
  const host = u.host.replace(/^www\./, '');
  const rest = `${u.pathname}${u.search}`;
  return rest === '/' ? host : host + rest;
}

// Returns the typed text followed by the completed rest, or null when nothing fits.
// Without a "/" only whole hosts are offered; with one, full addresses.
export function inlineCompletion(typed: string, visited: Visited[]): string | null {
  if (!typed || /\s/.test(typed) || /^[!@]/.test(typed)) return null;
  const scheme = /^https?:\/\//i.exec(typed)?.[0] ?? '';
  let q = typed.slice(scheme.length).toLowerCase();
  const www = q.startsWith('www.');
  if (www) q = q.slice(4);
  if (!q) return null;
  const withPath = q.includes('/');
  const scores = new Map<string, number>();
  for (const v of visited) {
    const bare = bareAddress(v.url);
    if (!bare) continue;
    const key = withPath ? bare : bare.split('/')[0];
    if (key.length > q.length && key.toLowerCase().startsWith(q)) scores.set(key, (scores.get(key) ?? 0) + v.weight);
  }
  let best: string | null = null;
  let bestScore = -1;
  for (const [key, score] of scores) {
    // Highest score wins; on a tie the shorter address (a host before its pages).
    if (score > bestScore || (score === bestScore && best !== null && key.length < best.length)) { best = key; bestScore = score; }
  }
  return best ? typed + best.slice(q.length) : null;
}
