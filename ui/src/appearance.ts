// SPDX-License-Identifier: GPL-3.0-or-later
//
// The appearance model behind Browsella's Liquid Glass settings. Every value
// here becomes a CSS custom property on <html>, so a control is only ever
// "real" if a rule consumes its property. Values persist in localStorage.

export type GlassSetting =
  | 'transparency' | 'blur' | 'brightness' | 'tint' | 'reflection' | 'specular'
  | 'borderBrightness' | 'borderOpacity' | 'shadow' | 'glow' | 'depth' | 'roundness';

export type UiSetting =
  | 'sidebarWidth' | 'tabRoundness' | 'buttonRoundness' | 'spacing'
  | 'omniboxHeight' | 'animationSpeed' | 'density' | 'uiScale';

export interface GlassValues {
  transparency: number;
  blur: number;
  brightness: number;
  tint: number;
  reflection: number;
  specular: number;
  borderBrightness: number;
  borderOpacity: number;
  shadow: number;
  glow: number;
  depth: number;
  roundness: number;
}

export interface UiValues {
  sidebarWidth: number;
  tabRoundness: number;
  buttonRoundness: number;
  spacing: number;
  omniboxHeight: number;
  animationSpeed: number;
  density: number;
  uiScale: number;
}

export interface Appearance {
  glass: GlassValues;
  ui: UiValues;
  accent: string;
  preset: string;
}

export interface ControlSpec<T extends string> {
  id: T;
  label: string;
  hint?: string;
  min: number;
  max: number;
  step: number;
  unit?: string;
}

export const GLASS_CONTROLS: readonly ControlSpec<GlassSetting>[] = [
  { id: 'transparency', label: 'Glass transparency', hint: 'How much of what is behind the glass shows through.', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'blur', label: 'Background blur', hint: 'Softens what is behind the glass. Works where the surface sits over the start page or a background.', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'brightness', label: 'Surface brightness', min: 20, max: 100, step: 1, unit: '%' },
  { id: 'tint', label: 'Glass tint', hint: 'How strongly the accent colour tints the glass.', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'reflection', label: 'Reflection', hint: 'The soft top-lit sheen across a surface.', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'specular', label: 'Specular highlight', hint: 'The crisp interior highlight along the top edge.', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'borderBrightness', label: 'Border brightness', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'borderOpacity', label: 'Border opacity', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'shadow', label: 'Shadow intensity', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'glow', label: 'Ambient glow', hint: 'Accent light that bleeds around the surface.', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'depth', label: 'Surface depth', hint: 'How far a surface appears to float above the page.', min: 0, max: 100, step: 1, unit: '%' },
  { id: 'roundness', label: 'Corner roundness', min: 0, max: 100, step: 1, unit: '%' },
];

export const UI_CONTROLS: readonly ControlSpec<UiSetting>[] = [
  { id: 'uiScale', label: 'Interface scale', hint: 'Size of the whole interface: tabs, toolbar, menus and settings. Pages keep their own zoom.', min: 80, max: 150, step: 5, unit: '%' },
  { id: 'sidebarWidth', label: 'Sidebar width', hint: 'The tab sidebar is a real column: page content is inset by this width.', min: 200, max: 330, step: 2, unit: 'px' },
  { id: 'tabRoundness', label: 'Tab roundness', min: 2, max: 18, step: 1, unit: 'px' },
  { id: 'buttonRoundness', label: 'Button roundness', min: 2, max: 16, step: 1, unit: 'px' },
  { id: 'spacing', label: 'Interface spacing', min: 80, max: 130, step: 1, unit: '%' },
  { id: 'omniboxHeight', label: 'Omnibox height', min: 30, max: 44, step: 1, unit: 'px' },
  { id: 'animationSpeed', label: 'Animation speed', hint: '100% is the tuned default; lower is slower, higher is snappier.', min: 40, max: 180, step: 5, unit: '%' },
  { id: 'density', label: 'Interface density', min: 80, max: 125, step: 1, unit: '%' },
];

export const DEFAULT_GLASS: GlassValues = {
  transparency: 42, blur: 55, brightness: 52, tint: 35,
  reflection: 45, specular: 40, borderBrightness: 55, borderOpacity: 45,
  shadow: 45, glow: 25, depth: 45, roundness: 60,
};

export const DEFAULT_UI: UiValues = {
  sidebarWidth: 244, tabRoundness: 10, buttonRoundness: 8, spacing: 100,
  omniboxHeight: 36, animationSpeed: 100, density: 100, uiScale: 110,
};

export const DEFAULT_APPEARANCE: Appearance = {
  glass: DEFAULT_GLASS, ui: DEFAULT_UI, accent: '', preset: 'default',
};

export interface Preset {
  id: string;
  label: string;
  hint: string;
  glass: GlassValues;
  ui?: Partial<UiValues>;
}

// Presets only move the glass, so a chosen layout (sidebar width, corner
// style) survives switching materials.
export const PRESETS: readonly Preset[] = [
  {
    id: 'default', label: 'Default', hint: 'The balanced Liquid Glass look.',
    glass: DEFAULT_GLASS,
  },
  {
    id: 'crystal', label: 'Crystal Clear', hint: 'Bright, crisp glass with a strong edge.',
    glass: { transparency: 66, blur: 72, brightness: 64, tint: 18, reflection: 60, specular: 66, borderBrightness: 78, borderOpacity: 58, shadow: 30, glow: 14, depth: 34, roundness: 70 },
  },
  {
    id: 'frosted', label: 'Frosted', hint: 'Dense, softly diffused panes.',
    glass: { transparency: 26, blur: 88, brightness: 56, tint: 24, reflection: 36, specular: 44, borderBrightness: 46, borderOpacity: 34, shadow: 55, glow: 10, depth: 40, roundness: 55 },
  },
  {
    id: 'soft', label: 'Soft Glass', hint: 'Gentle tint, generous corners, low contrast.',
    glass: { transparency: 50, blur: 44, brightness: 60, tint: 46, reflection: 30, specular: 28, borderBrightness: 40, borderOpacity: 24, shadow: 24, glow: 32, depth: 26, roundness: 82 },
  },
  {
    id: 'deep', label: 'Deep Glass', hint: 'Dark, heavy surfaces that sit far above the page.',
    glass: { transparency: 20, blur: 30, brightness: 38, tint: 30, reflection: 40, specular: 52, borderBrightness: 34, borderOpacity: 46, shadow: 72, glow: 46, depth: 82, roundness: 46 },
  },
  {
    id: 'minimal', label: 'Minimal', hint: 'Almost flat: hairlines, no glow, no blur.',
    glass: { transparency: 54, blur: 0, brightness: 56, tint: 10, reflection: 14, specular: 14, borderBrightness: 30, borderOpacity: 20, shadow: 14, glow: 0, depth: 10, roundness: 36 },
  },
];

export const THEMES: readonly { id: string; label: string; hint: string }[] = [
  { id: 'midnight', label: 'Midnight', hint: 'Deep navy glass, the signature look.' },
  { id: 'aurora', label: 'Aurora', hint: 'Polar-night glass lit by a mint glow.' },
  { id: 'night', label: 'Dark', hint: 'Neutral charcoal for low light.' },
  { id: 'light', label: 'Light', hint: 'Daylight glass on a soft blue-white base.' },
  { id: 'sepia', label: 'Sepia', hint: 'Warm paper tones for long reading.' },
  { id: 'gray', label: 'Gray', hint: 'Quiet, desaturated slate.' },
];

export const THEME_IDS = THEMES.map(theme => theme.id);

/** Themes the native shell knows by name (popover and start page share them). */
export function shellTheme(theme: string): string {
  return THEME_IDS.includes(theme) ? theme : 'light';
}

export const ACCENT_SWATCHES: readonly { id: string; label: string; colour: string }[] = [
  { id: 'ice', label: 'Ice blue', colour: '#7cc7f0' },
  { id: 'periwinkle', label: 'Periwinkle', colour: '#a9a3f5' },
  { id: 'violet', label: 'Violet', colour: '#b98ce8' },
  { id: 'ocean', label: 'Ocean', colour: '#4f9fd6' },
  { id: 'mint', label: 'Mint', colour: '#63c6a6' },
  { id: 'amber', label: 'Amber', colour: '#d9a35a' },
  { id: 'rose', label: 'Rose', colour: '#d97c96' },
  { id: 'crimson', label: 'Crimson', colour: '#d96b6b' },
];

const STORAGE_KEY = 'browsella.appearance.v2';

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Number.isFinite(value) ? value : min));
}

function readNumbers<T extends object>(source: unknown, defaults: T): T {
  const raw = (source ?? {}) as Record<string, unknown>;
  const next = {...defaults};
  const writable = next as Record<string, number>;
  for (const key of Object.keys(defaults)) {
    const value = raw[key];
    if (typeof value === 'number') writable[key] = value;
  }
  return next;
}

export function normalizeAppearance(value: unknown): Appearance {
  const raw = (value ?? {}) as Partial<Appearance>;
  const glass = readNumbers(raw.glass, DEFAULT_GLASS);
  for (const spec of GLASS_CONTROLS) glass[spec.id] = clamp(glass[spec.id], spec.min, spec.max);
  const ui = readNumbers(raw.ui, DEFAULT_UI);
  for (const spec of UI_CONTROLS) ui[spec.id] = clamp(ui[spec.id], spec.min, spec.max);
  const accent = typeof raw.accent === 'string' && /^#[0-9a-f]{6}$/i.test(raw.accent) ? raw.accent : '';
  return {
    glass, ui, accent,
    preset: typeof raw.preset === 'string' ? raw.preset : 'default',
  };
}

export function loadAppearance(): Appearance {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_APPEARANCE;
    let appearance = normalizeAppearance(JSON.parse(raw));
    // Earlier builds moved the address bar to 32 (or 24). It now matches the
    // 36px Glisse toolbar groups: move those old defaults to 36 once.
    if (appearance.ui.omniboxHeight < 36 && (appearance.ui.omniboxHeight === 32 || localStorage.getItem('omnibox-24'))
      && !localStorage.getItem('omnibox-36')) {
      localStorage.setItem('omnibox-36', '1');
      localStorage.removeItem('omnibox-24');
      appearance = {...appearance, ui: {...appearance.ui, omniboxHeight: 36}};
      saveAppearance(appearance);
    }
    // 120 was the first default Interface scale; the default is now 110.
    if (appearance.ui.uiScale === 120 && !localStorage.getItem('ui-scale-110')) {
      localStorage.setItem('ui-scale-110', '1');
      appearance = {...appearance, ui: {...appearance.ui, uiScale: 110}};
      saveAppearance(appearance);
    }
    return appearance;
  } catch {
    return DEFAULT_APPEARANCE;
  }
}

export function saveAppearance(appearance: Appearance): void {
  try { localStorage.setItem(STORAGE_KEY, JSON.stringify(appearance)); }
  catch { /* private mode or full storage: the session still works in memory */ }
}

export function presetAppearance(preset: Preset, current: Appearance): Appearance {
  return normalizeAppearance({
    ...current,
    glass: preset.glass,
    ui: {...current.ui, ...preset.ui},
    preset: preset.id,
  });
}

const round = (value: number) => Math.round(value * 1000) / 1000;

/** Publish the appearance as CSS custom properties. */
export function applyAppearance(root: HTMLElement, appearance: Appearance, reduced = false): void {
  const {glass, ui} = appearance;
  const set = (name: string, value: string) => root.style.setProperty(name, value);
  set('--k-alpha', round(0.94 - glass.transparency * 0.006).toString());
  set('--k-blur', `${round(glass.blur * 0.3)}px`);
  set('--k-bright', round(0.8 + glass.brightness * 0.005).toString());
  set('--k-tint', `${glass.tint}%`);
  set('--k-reflection', round(glass.reflection / 100 * 0.62).toString());
  set('--k-specular', round(glass.specular / 100 * 0.58).toString());
  set('--k-border-light', round(0.3 + glass.borderBrightness / 100 * 0.7).toString());
  set('--k-border-alpha', round(glass.borderOpacity / 100 * 0.8).toString());
  set('--k-shadow', round(glass.shadow / 100).toString());
  set('--k-glow', round(glass.glow / 100).toString());
  set('--k-depth', round(glass.depth / 100).toString());
  set('--radius-scale', round(0.5 + glass.roundness / 100 * 1.5).toString());
  set('--tab-radius', `${ui.tabRoundness}px`);
  set('--btn-radius', `${ui.buttonRoundness}px`);
  set('--space-scale', round(ui.spacing / 100).toString());
  set('--omnibox-h', `${ui.omniboxHeight}px`);
  set('--anim-scale', reduced ? '0.001' : round(100 / ui.animationSpeed).toString());
  set('--sidebar-w', `${ui.sidebarWidth}px`);
  set('--density-scale', round(ui.density / 100).toString());
  set('--ui-scale', round(ui.uiScale / 100).toString());
  // Glass design v3 (docs/GLASS-DESIGN.md "Saved control" formulas). Deltas
  // are added to each surface's context value in style.css and clamped there.
  set('--g-alpha-d', round(-(glass.transparency - 42) * 0.004 + (glass.tint - 35) * 0.0015).toString());
  set('--g-blur-d', `${round((glass.blur - 55) * 0.2)}px`);
  set('--g-shine-d', round((glass.specular - 40) * 0.007).toString());
  set('--g-depth', round(Math.min(.55, Math.max(.18, .28 + (glass.depth - 45) * 0.003))).toString());
  set('--g-shadow-k', round(glass.shadow / 45).toString());
  set('--g-radius-d', `${Math.round(Math.min(4, Math.max(-4, (glass.roundness - 60) * 0.1)))}px`);
}

/** Glisse only knows light/dark (`data-theme` on an ancestor). The app keeps
 *  its own theme id on <html data-theme>, which the shell also writes, so
 *  mirror the resolved Glisse mode onto <body> and follow later changes. */
export function bindGlisseTheme(doc: Document = document): void {
  const sync = () => {
    const id = doc.documentElement.dataset.theme ?? 'light';
    const mode = id === 'light' || id === 'sepia' || id === 'gray' ? 'light' : 'dark';
    if (doc.body && doc.body.dataset.theme !== mode) doc.body.dataset.theme = mode;
    doc.documentElement.dataset.browsellaTheme = id;
  };
  if (doc.body) sync(); else doc.addEventListener('DOMContentLoaded', sync, {once: true});
  new MutationObserver(sync).observe(doc.documentElement, {attributes: true, attributeFilter: ['data-theme']});
}

/** Browsella's own surfaces are not pages: Chromium's menu there offers Back,
 * which navigates the card away. Text fields keep it for cut, copy and paste. */
export function noPageMenu(): void {
  addEventListener('contextmenu', event => {
    if (!(event.target as Element | null)?.closest?.('input, textarea')) event.preventDefault();
  });
}

/** Lighten a hex colour towards white by `amount` (0..1). */
function lighten(hex: string, amount: number): string {
  const match = /^#([0-9a-f]{6})$/i.exec(hex);
  if (!match) return hex;
  const value = parseInt(match[1], 16);
  const mix = (channel: number) => Math.round(channel + (255 - channel) * amount);
  const r = mix((value >> 16) & 255);
  const g = mix((value >> 8) & 255);
  const b = mix(value & 255);
  return `#${((1 << 24) | (r << 16) | (g << 8) | b).toString(16).slice(1)}`;
}

/** Apply (or clear) a custom accent. The theme keeps ownership when empty. */
export function applyAccent(root: HTMLElement, accent: string, theme: string): void {
  const lightTheme = theme === 'light' || theme === 'sepia' || theme === 'gray';
  if (!accent) {
    root.style.removeProperty('--accent');
    root.style.removeProperty('--accent-soft');
    root.style.removeProperty('--focus-edge');
    root.style.removeProperty('--caret');
    root.style.removeProperty('--user-accent');
    return;
  }
  root.style.setProperty('--user-accent', accent);
  root.style.setProperty('--accent', accent);
  root.style.setProperty('--accent-soft', lighten(accent, 0.35));
  if (lightTheme) {
    root.style.setProperty('--focus-edge', accent);
    root.style.setProperty('--caret', accent);
  } else {
    root.style.removeProperty('--focus-edge');
    root.style.removeProperty('--caret');
  }
}
