// SPDX-License-Identifier: GPL-3.0-or-later
import { useRef, useState } from 'react';
import type { CSSProperties } from 'react';
import { Button, Slider } from 'glisse';
import { Check, ImageOff, RotateCcw, Trash2, Upload } from 'lucide-react';
import {
  ACCENT_SWATCHES, DEFAULT_GLASS, DEFAULT_UI, GLASS_CONTROLS, PRESETS, THEMES, UI_CONTROLS,
} from './appearance';
import type { Appearance, ControlSpec, GlassSetting, UiSetting } from './appearance';
import { BACKGROUND_CATEGORIES, BUILTIN_BACKGROUNDS, imageFileToDataUrl } from './backgrounds';
import type { BackgroundCategory, BackgroundFit, BackgroundSettings } from './backgrounds';
import { ColourField } from './colour-field';
import { GlassSelect } from './glass-select';

function SliderRow<T extends string>({spec, value, onChange, onReset, disabled, isDefault, idPrefix = ''}: {
  spec: ControlSpec<T>;
  value: number;
  onChange: (next: number) => void;
  onReset: () => void;
  disabled?: boolean;
  isDefault?: boolean;
  idPrefix?: string;
}) {
  return <div className="control-row">
    <label className="control-label" htmlFor={`control-${idPrefix}${spec.id}`}>{spec.label}</label>
    <span className="control-value">
      {value}{spec.unit ?? ''}
      <button type="button" className="control-reset" aria-label={`Reset ${spec.label}`}
        title={`Reset ${spec.label}`} disabled={isDefault || disabled} onClick={onReset}>
        <RotateCcw size={13} aria-hidden="true" />
      </button>
    </span>
    <div className="control-slider">
      <Slider id={`control-${idPrefix}${spec.id}`} aria-label={spec.label} min={spec.min} max={spec.max}
        step={spec.step} value={value} disabled={disabled}
        onValueChange={next => onChange(Number(next))} />
    </div>
    {spec.hint && <p className="control-hint">{spec.hint}</p>}
  </div>;
}

const THEME_PREVIEW: Record<string, [string, string, string]> = {
  midnight: ['#0b0f1a', '#1a2236', '#8fb8ff'],
  aurora: ['#08121a', '#12232b', '#6ee7c8'],
  night: ['#1c1c22', '#34343f', '#a9a3f5'],
  light: ['#ffffff', '#e9f1f9', '#1b61b7'],
  sepia: ['#fbf6ea', '#f1e4c9', '#a5502b'],
  gray: ['#eef1f4', '#e6eaee', '#24414f'],
};


/** Dark or white ink, whichever has more contrast (WCAG) on this #rrggbb colour. */
export const inkOn = (hex: string) => {
  const [r, g, b] = [1, 3, 5].map(at => { const c = parseInt(hex.slice(at, at + 2), 16) / 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; });
  const lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  // White gives 1.05 / (lum + .05); the dark ink (#0a0d16, luminance ≈ .004) gives (lum + .05) / .054.
  return 1.05 / (lum + 0.05) > (lum + 0.05) / 0.054 ? '#fff' : '#0a0d16';
};
export function ThemePanel({theme, accent, onTheme, onAccent}: {
  theme: string; accent: string;
  onTheme: (id: string) => void;
  onAccent: (value: string) => void;
}) {
  return <>
    <div className="theme-grid" role="group" aria-label="Theme">
      {THEMES.map(item => {
        const [page, surface, accentColour] = THEME_PREVIEW[item.id] ?? THEME_PREVIEW.light;
        return <button type="button" key={item.id} className="theme-card"
          aria-pressed={theme === item.id} onClick={() => onTheme(item.id)}>
          <span className="theme-preview" aria-hidden="true"
            style={{background: page}}>
            <span style={{background: surface, margin: '8px 0 8px 8px', borderRadius: '5px 0 0 5px'}} />
            <span style={{background: `linear-gradient(160deg, ${accentColour}, transparent 130%)`, flex: .5}} />
          </span>
          <strong>{item.label}</strong>
          <small>{item.hint}</small>
        </button>;
      })}
    </div>
    <div className="setting" style={{marginTop: 12}}>
      <span id="accent-label">Accent colour</span>
      <span className="accent-row" role="group" aria-labelledby="accent-label">
        {ACCENT_SWATCHES.map(swatch => <button type="button" key={swatch.id} className="accent-dot"
          style={{background: swatch.colour}} aria-label={swatch.label} title={swatch.label}
          aria-pressed={accent.toLowerCase() === swatch.colour.toLowerCase()}
          onClick={() => onAccent(accent.toLowerCase() === swatch.colour.toLowerCase() ? '' : swatch.colour)}>
          {accent.toLowerCase() === swatch.colour.toLowerCase() && <Check size={13} aria-hidden="true" style={{margin: 'auto', color: inkOn(swatch.colour)}} />}
        </button>)}
        <ColourField label="Custom accent colour" value={accent || '#8fb8ff'} onChange={onAccent} />
        <Button size="sm" disabled={!accent} onClick={() => onAccent('')}>Theme default</Button>
      </span>
    </div>
  </>;
}

export function AppearancePanel({appearance, onChange}: {
  appearance: Appearance;
  onChange: (next: Appearance) => void;
}) {
  const ui = appearance.ui;
  const set = (id: UiSetting, value: number) => onChange({
    ...appearance,
    ui: {...ui, [id]: value},
    preset: 'custom',
  });
  return <>
    <p className="settings-note" style={{marginTop: 0}}>Sizing and motion for the whole interface. Each value is saved as you move it.</p>
    {UI_CONTROLS.map(spec => <SliderRow key={spec.id} spec={spec} value={ui[spec.id]}
      isDefault={ui[spec.id] === DEFAULT_UI[spec.id]}
      onChange={next => set(spec.id, next)}
      onReset={() => set(spec.id, DEFAULT_UI[spec.id])} />)}
  </>;
}

export function GlassPanel({appearance, onChange, reduced}: {
  appearance: Appearance;
  onChange: (next: Appearance) => void;
  reduced: boolean;
}) {
  const glass = appearance.glass;
  const set = (id: GlassSetting, value: number) => onChange({
    ...appearance, glass: {...glass, [id]: value}, preset: 'custom',
  });
  return <>
    <div className="preset-grid" role="group" aria-label="Glass presets">
      {PRESETS.map(preset => <button type="button" key={preset.id} className="preset-chip"
        aria-pressed={appearance.preset === preset.id}
        onClick={() => onChange({...appearance, glass: preset.glass, preset: preset.id})}>
        {preset.label}<small>{preset.hint}</small>
      </button>)}
    </div>
    {reduced && <p className="settings-note" role="status">Reduce glass is on: translucency and motion are held back. Turn it off in Tabs &amp; Sidebar to see these settings in full.</p>}
    {GLASS_CONTROLS.map(spec => <SliderRow key={spec.id} spec={spec} value={glass[spec.id]}
      isDefault={glass[spec.id] === DEFAULT_GLASS[spec.id]}
      onChange={next => set(spec.id, next)}
      onReset={() => set(spec.id, DEFAULT_GLASS[spec.id])} />)}
    <p className="settings-note">These settings shape how see-through, shiny and deep the glass looks. The page behind only blurs where glass sits over the start page or a background picture.</p>
  </>;
}

export function BackgroundPanel({background, custom, onChange, onCustom}: {
  background: BackgroundSettings;
  custom: string | null;
  onChange: (next: BackgroundSettings) => void;
  onCustom: (dataUrl: string | null) => void;
}) {
  const fileInput = useRef<HTMLInputElement>(null);
  const [error, setError] = useState('');
  const [category, setCategory] = useState<'All' | BackgroundCategory>('All');
  const set = <K extends keyof BackgroundSettings>(key: K, value: BackgroundSettings[K]) =>
    onChange({...background, [key]: value});

  async function upload(file: File | undefined) {
    if (!file) return;
    setError('');
    try {
      if (!file.type.startsWith('image/')) throw new Error('Choose an image file.');
      const dataUrl = await imageFileToDataUrl(file);
      onCustom(dataUrl);
      onChange({...background, mode: 'custom'});
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : 'Could not read that image.');
    }
  }

  // `pressed` undefined: the tile is an action (upload), not a choice.
  const tile = (id: string, name: string, pressed: boolean | undefined, onClick: () => void,
    art?: string, solid?: string, note?: string) => <button type="button" key={id} className="bg-tile"
      aria-pressed={pressed} onClick={onClick}>
      <span className={`bg-thumb${art ? '' : ' empty'}${solid ? ' solid' : ''}`}
        style={solid ? {'--solid': solid} as CSSProperties : undefined}>
        {art ? <img src={art} alt="" loading="lazy" /> : <span className="bg-placeholder">{name}</span>}
        {pressed && <span className="bg-check" aria-hidden="true"><Check size={13} /></span>}
        {art && <span className="bg-thumb-label" aria-hidden="true">{name}</span>}
      </span>
      <span className="bg-name">{name}{note && <small>{note}</small>}</span>
    </button>;

  const shown = BUILTIN_BACKGROUNDS.filter(item => category === 'All' || item.category === category);
  return <>
    <p className="bg-section-label">Your background</p>
    <div className="bg-grid bg-grid-small" role="group" aria-label="Your background">
      {tile('none', 'No background', background.mode === 'none', () => set('mode', 'none'))}
      {tile('solid', 'Solid colour', background.mode === 'solid', () => set('mode', 'solid'), undefined, background.solid)}
      {tile('custom', custom ? 'Custom image' : 'Upload image', custom ? background.mode === 'custom' : undefined,
        () => { if (custom) set('mode', 'custom'); else fileInput.current?.click(); }, custom ?? undefined)}
    </div>
    <div className="bg-gallery-head">
      <p className="bg-section-label">Gallery</p>
      <div className="bg-filters" role="group" aria-label="Background category">
        {(['All', ...BACKGROUND_CATEGORIES] as const).map(value =>
          <button type="button" key={value} className="bg-filter" aria-pressed={category === value}
            onClick={() => setCategory(value)}>{value}</button>)}
      </div>
    </div>
    <div className="bg-grid" role="group" aria-label="Background gallery">
      {shown.map(item => tile(item.id, item.name,
        background.mode === 'image' && background.builtin === item.id,
        () => onChange({...background, mode: 'image', builtin: item.id}),
        `media/backgrounds/${item.id}-thumb.webp`, undefined, item.category))}
    </div>
    <div className="bg-actions">
      <span className="bg-upload">
        <Button size="sm" icon={<Upload size={14} />} onClick={() => fileInput.current?.click()}>Upload…</Button>
        <input ref={fileInput} type="file" accept="image/*" aria-label="Upload a background image"
          onChange={event => { void upload(event.target.files?.[0]); event.target.value = ''; }} />
      </span>
      {custom && <Button size="sm" icon={<Trash2 size={14} />} onClick={() => {
        onCustom(null);
        if (background.mode === 'custom') set('mode', 'none');
      }}>Remove upload</Button>}
      {background.mode !== 'none' && <Button size="sm" icon={<ImageOff size={14} />} onClick={() => set('mode', 'none')}>No background</Button>}
      {error && <span className="settings-note" role="status">{error}</span>}
    </div>
    {background.mode === 'solid' && <div className="setting">
      <span>Colour</span>
      <ColourField label="Background colour" value={background.solid} onChange={hex => set('solid', hex)} />
    </div>}
    {(background.mode === 'image' || background.mode === 'custom') && <>
      <SliderRow idPrefix="bg-" spec={{id: 'brightness', label: 'Background brightness', min: 20, max: 160, step: 1, unit: '%'}}
        value={background.brightness} onChange={next => set('brightness', next)} onReset={() => set('brightness', 100)} />
      <SliderRow idPrefix="bg-" spec={{id: 'saturation', label: 'Background saturation', min: 0, max: 200, step: 1, unit: '%'}}
        value={background.saturation} onChange={next => set('saturation', next)} onReset={() => set('saturation', 100)} />
      <SliderRow idPrefix="bg-" spec={{id: 'contrast', label: 'Background contrast', min: 40, max: 180, step: 1, unit: '%'}}
        value={background.contrast} onChange={next => set('contrast', next)} onReset={() => set('contrast', 100)} />
      <SliderRow idPrefix="bg-" spec={{id: 'blur', label: 'Background blur', min: 0, max: 24, step: 1, unit: 'px'}}
        value={background.blur} onChange={next => set('blur', next)} onReset={() => set('blur', 0)} />
      <SliderRow idPrefix="bg-" spec={{id: 'dim', label: 'Readability dim', hint: 'A quiet overlay that keeps text legible over busy artwork.', min: 0, max: 85, step: 1, unit: '%'}}
        value={background.dim} onChange={next => set('dim', next)} onReset={() => set('dim', 34)} />
      <div className="setting">
        <span>Scaling</span>
        <GlassSelect<BackgroundFit> label="Background scaling" value={background.fit} onChange={next => set('fit', next)}
          options={[{value: 'cover', label: 'Cover (fill, crop)'}, {value: 'contain', label: 'Contain (fit inside)'},
            {value: 'stretch', label: 'Stretch'}, {value: 'center', label: 'Actual size'}]} />
      </div>
      <div className="setting">
        <span>Position</span>
        <GlassSelect label="Background position" value={background.position} onChange={next => set('position', next)}
          options={['center', 'top', 'bottom', 'left', 'right', 'top left', 'top right', 'bottom left', 'bottom right']
            .map(value => ({value, label: value[0].toUpperCase() + value.slice(1)}))} />
      </div>
    </>}
    <p className="settings-note">Built-in artwork is original, locally bundled at 3840 × 2160, and works offline. Uploads are scaled down so they can follow you onto the start page; the chosen background is remembered after restart.</p>
  </>;
}
