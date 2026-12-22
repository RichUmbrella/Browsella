// SPDX-License-Identifier: GPL-3.0-or-later
//
// Bundled background photography and the settings that place it. Each photo
// is 3840x2160 WebP shipped in ui/public/media/backgrounds, so it works
// offline. Sources, authors and licences are recorded in that directory's
// manifest.json.

export type BackgroundMode = 'none' | 'solid' | 'image' | 'custom';
export type BackgroundFit = 'cover' | 'contain' | 'stretch' | 'center';

export type BackgroundCategory = 'Nature' | 'Cosmic' | 'City' | 'Abstract';

export interface BuiltinBackground {
  id: string;
  name: string;
  category: BackgroundCategory;
  tone: 'dark' | 'light' | 'mixed';
  description: string;
  /** Where the subject sits, as fractions of the image (portrait-safe). */
  focal: readonly [number, number];
  /** Mean colour, seen until the photo is decoded; the shell's `appearance_bg_color` has the same list. */
  average: string;
}

export const BACKGROUND_CATEGORIES: readonly BackgroundCategory[] = ['Nature', 'Cosmic', 'City', 'Abstract'];

export interface BackgroundSettings {
  mode: BackgroundMode;
  builtin: string;
  solid: string;
  brightness: number;
  saturation: number;
  contrast: number;
  blur: number;
  fit: BackgroundFit;
  position: string;
  dim: number;
}

export const BUILTIN_BACKGROUNDS: readonly BuiltinBackground[] = [
  { id: 'aurora', name: 'Aurora', category: 'Nature', tone: 'dark', description: 'Northern lights over Kirkjufell.', focal: [0.45, 0.55], average: '#426155' },
  { id: 'alpine', name: 'Alpine', category: 'Nature', tone: 'light', description: 'The Sass Stria peaks in the Dolomites.', focal: [0.5, 0.5], average: '#7f95aa' },
  { id: 'ocean', name: 'Ocean', category: 'Nature', tone: 'mixed', description: 'Sunlit waves on the Arabian Sea.', focal: [0.5, 0.55], average: '#575b5c' },
  { id: 'deep-space', name: 'Deep Space', category: 'Cosmic', tone: 'dark', description: 'Hubble’s 25th-anniversary star cluster.', focal: [0.5, 0.5], average: '#58454c' },
  { id: 'nebula', name: 'Nebula', category: 'Cosmic', tone: 'dark', description: 'Eta Carinae’s glowing clouds.', focal: [0.5, 0.5], average: '#806f59' },
  { id: 'japanese-night', name: 'Japanese Night', category: 'City', tone: 'dark', description: 'Shibuya Crossing after dark.', focal: [0.5, 0.52], average: '#6c7488' },
  { id: 'foggy-forest', name: 'Foggy Forest', category: 'Nature', tone: 'dark', description: 'Loch Tummel under fog.', focal: [0.5, 0.45], average: '#6d6042' },
  { id: 'glass-waves', name: 'Glass Waves', category: 'Abstract', tone: 'mixed', description: 'Ripples across a swimming pool.', focal: [0.5, 0.5], average: '#346574' },
  { id: 'midnight-blue', name: 'Midnight Blue', category: 'Abstract', tone: 'dark', description: 'Blue light flowing through darkness.', focal: [0.5, 0.5], average: '#090209' },
  { id: 'mountain-sunset', name: 'Mountain Sunset', category: 'Nature', tone: 'mixed', description: 'Last light on the Himalayas.', focal: [0.5, 0.5], average: '#717c80' },
];

export const DEFAULT_BACKGROUND: BackgroundSettings = {
  mode: 'image', builtin: 'aurora', solid: '#0b1020',
  brightness: 100, saturation: 100, contrast: 100, blur: 0, fit: 'cover', position: 'center', dim: 34,
};

const STORAGE_KEY = 'browsella.background.v2';
export const CUSTOM_BACKGROUND_KEY = 'browsella.background.custom.v2';

const FITS: readonly BackgroundFit[] = ['cover', 'contain', 'stretch', 'center'];
const POSITIONS = ['center', 'top', 'bottom', 'left', 'right', 'top left', 'top right', 'bottom left', 'bottom right'] as const;

export function backgroundFile(id: string): string | null {
  // Absolute path: as a CSS custom-property url() the relative form
  // resolves against the bundled stylesheet in /assets/ (404 in the
  // chrome view, leaving glass strips black); /media/... resolves on
  // both the chrome and start origins.
  return BUILTIN_BACKGROUNDS.some(item => item.id === id) ? `/media/backgrounds/${id}.webp` : null;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Number.isFinite(value) ? value : min));
}

export function normalizeBackground(value: unknown): BackgroundSettings {
  const raw = (value ?? {}) as Partial<BackgroundSettings>;
  const mode: BackgroundMode = raw.mode === 'none' || raw.mode === 'solid' || raw.mode === 'custom' || raw.mode === 'image'
    ? raw.mode : DEFAULT_BACKGROUND.mode;
  return {
    mode,
    builtin: backgroundFile(raw.builtin ?? '') ? raw.builtin! : DEFAULT_BACKGROUND.builtin,
    solid: typeof raw.solid === 'string' && /^#[0-9a-f]{6}$/i.test(raw.solid) ? raw.solid : DEFAULT_BACKGROUND.solid,
    brightness: clamp(Number(raw.brightness ?? 100), 20, 160),
    saturation: clamp(Number(raw.saturation ?? 100), 0, 200),
    contrast: clamp(Number(raw.contrast ?? 100), 40, 180),
    blur: clamp(Number(raw.blur ?? 0), 0, 24),
    fit: FITS.includes(raw.fit as BackgroundFit) ? raw.fit as BackgroundFit : 'cover',
    position: POSITIONS.includes(raw.position as typeof POSITIONS[number]) ? raw.position! : 'center',
    dim: clamp(Number(raw.dim ?? 34), 0, 85),
  };
}

export function loadBackground(): BackgroundSettings {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    return raw ? normalizeBackground(JSON.parse(raw)) : DEFAULT_BACKGROUND;
  } catch {
    return DEFAULT_BACKGROUND;
  }
}

export function saveBackground(settings: BackgroundSettings): void {
  try { localStorage.setItem(STORAGE_KEY, JSON.stringify(settings)); }
  catch { /* storage unavailable: the session keeps the value in memory */ }
}

export function loadCustomBackground(): string | null {
  try { return localStorage.getItem(CUSTOM_BACKGROUND_KEY); }
  catch { return null; }
}

export function saveCustomBackground(dataUrl: string | null): void {
  try {
    if (dataUrl) localStorage.setItem(CUSTOM_BACKGROUND_KEY, dataUrl);
    else localStorage.removeItem(CUSTOM_BACKGROUND_KEY);
  } catch { /* ignored: the caller reports the failure */ }
}

export interface BackgroundLayers {
  image: string;
  solid: string;
  filter: string;
  size: string;
  position: string;
  dim: number;
}

/** The concrete CSS a background layer needs, shared by chrome and start page. */
export function backgroundLayers(settings: BackgroundSettings, custom: string | null): BackgroundLayers {
  const file = settings.mode === 'image' ? backgroundFile(settings.builtin)
    : settings.mode === 'custom' ? custom
    : settings.mode === 'solid' ? null : null;
  // With the default "center" the photo's own focal point keeps its subject
  // visible when a portrait window crops the image hard.
  const item = settings.mode === 'image' ? BUILTIN_BACKGROUNDS.find(entry => entry.id === settings.builtin) : undefined;
  const position = item && settings.position === 'center'
    ? `${Math.round(item.focal[0] * 100)}% ${Math.round(item.focal[1] * 100)}%`
    : settings.position;
  const solid = settings.mode === 'solid';
  return {
    image: file ? `url("${file}")` : 'none',
    solid: solid ? settings.solid : 'transparent',
    filter: solid ? 'none' : `brightness(${settings.brightness / 100}) saturate(${settings.saturation / 100}) contrast(${settings.contrast / 100}) blur(${settings.blur}px)`,
    size: settings.fit === 'stretch' ? '100% 100%' : settings.fit === 'center' ? 'auto' : settings.fit,
    position,
    dim: solid ? 0 : settings.dim,
  };
}

export interface DispGeometry { dispW: number; dispH: number; pctX: number; pctY: number }

/**
 * Displayed image size/position percentages for a given img box, with the
 * displayed size quantized to 8px steps. Shared by the chrome sidebar copy
 * and the start page's explicit geometry so both use identical values —
 * and so a 1px viewport change during the sidebar animation does not
 * change the displayed size (no photo re-raster at animation end).
 */
export function quantizedDisp(fit: BackgroundFit, position: string, iw: number, ih: number, boxW: number, boxH: number, quantize = true): DispGeometry {
  let dispW = boxW, dispH = boxH;
  if (fit === 'cover' || fit === 'contain') {
    const s = fit === 'cover' ? Math.max(boxW / iw, boxH / ih) : Math.min(boxW / iw, boxH / ih);
    dispW = iw * s; dispH = ih * s;
  } else if (fit === 'center') {
    dispW = iw; dispH = ih;
  }
  if (quantize) {
    const q = (v: number) => Math.max(8, Math.round(v / 8) * 8);
    dispW = q(dispW); dispH = q(dispH);
  }
  const pct = (token: string) => token === 'left' || token === 'top' ? 0
    : token === 'right' || token === 'bottom' ? 100 : token === 'center' ? 50
    : token.endsWith('%') ? parseFloat(token) : 50;
  const posTokens = position.split(/\s+/).filter(Boolean);
  const [pctX, pctY] = posTokens.length === 1 && (posTokens[0] === 'top' || posTokens[0] === 'bottom')
    ? [50, pct(posTokens[0])]
    : posTokens.length === 1 ? [pct(posTokens[0]), 50]
    : posTokens[0] === 'top' || posTokens[0] === 'bottom'
      ? [pct(posTokens[1] ?? 'center'), pct(posTokens[0])]
      : [pct(posTokens[0]), pct(posTokens[1] ?? 'center')];
  return {dispW, dispH, pctX, pctY};
}

/** What the native shell needs to paint the start page identically. */
export interface StartAppearance {
  background: string;
  image: string;
  filter: string;
  size: string;
  position: string;
  overlay: number;
  searchAction: string;
  searchParam: string;
  tone: string;
  accent: string;
}

export function startAppearance(settings: BackgroundSettings, custom: string | null,
  searchAction: string, searchParam: string, accent = ''): StartAppearance {
  const layers = backgroundLayers(settings, custom);
  // An identity filter on the start page still forces a filtered layer
  // repaint on every resize (a cleared-frame flash at large sizes); emit
  // no filter there when every knob is at its default. Chrome keeps the
  // full string (its glass-wall appends its own blur/saturate).
  const identity = settings.brightness === 100 && settings.saturation === 100 && settings.contrast === 100 && settings.blur === 0;
  return {
    background: layers.solid,
    // The shell injects this into start.html and its sanitizer expects the
    // relative form; the absolute /media form is only for CSS custom
    // properties in the chrome view (see backgroundFile).
    image: layers.image.replace('url("/media/', 'url("media/'),
    filter: identity ? '' : layers.filter,
    size: layers.size,
    position: layers.position,
    overlay: layers.dim,
    searchAction,
    searchParam,
    tone: settings.mode === 'image' ? (BUILTIN_BACKGROUNDS.find(entry => entry.id === settings.builtin)?.tone ?? '') : '',
    accent,
  };
}

/** Split a search template ("https://duckduckgo.com/?q=%s") into form action and field name. */
export function searchForm(template: string): {action: string; param: string} | null {
  const probe = template.replace('%s', 'browsella');
  try {
    const url = new URL(probe);
    if (url.protocol !== 'https:' && url.protocol !== 'http:') return null;
    for (const [key, value] of url.searchParams) {
      if (value === 'browsella') {
        url.searchParams.delete(key);
        return {action: `${url.origin}${url.pathname}${url.search}`, param: key};
      }
    }
    return null;
  } catch {
    return null;
  }
}

/**
 * Read an uploaded image, downscale it to something the start-page payload and
 * localStorage can carry, and return a JPEG data URL.
 */
export async function imageFileToDataUrl(file: File): Promise<string> {
  const bitmap = await createImageBitmap(file);
  const target = 1600;
  const scale = Math.min(1, target / Math.max(bitmap.width, bitmap.height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.round(bitmap.width * scale));
  canvas.height = Math.max(1, Math.round(bitmap.height * scale));
  const context = canvas.getContext('2d');
  if (!context) throw new Error('Canvas is unavailable');
  context.imageSmoothingQuality = 'high';
  context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  let quality = 0.84;
  let dataUrl = canvas.toDataURL('image/jpeg', quality);
  // The native start page receives this through the session file, so keep it
  // comfortably under its size budget rather than failing later.
  while (dataUrl.length > 420_000 && quality > 0.4) {
    quality -= 0.1;
    dataUrl = canvas.toDataURL('image/jpeg', quality);
  }
  return dataUrl;
}
