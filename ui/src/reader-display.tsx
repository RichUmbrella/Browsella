// SPDX-License-Identifier: GPL-3.0-or-later
import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { Button, Glass } from 'glisse';
import type { Article } from './reader';
import { GlassSelect } from './glass-select';

function preference(key: string, choices: readonly string[], fallback: string) {
  const value = localStorage.getItem(key);
  return value && choices.includes(value) ? value : fallback;
}

function numericPreference(key: string, minimum: number, maximum: number, fallback: number) {
  const value = Number(localStorage.getItem(key));
  return value >= minimum && value <= maximum ? value : fallback;
}

const FONT_LABELS: Record<string, string> = {serif: 'Serif', 'sans-serif': 'Sans-serif', monospace: 'Monospace'};

const THEME_LABELS: Record<string, string> = {light: 'Light', sepia: 'Sepia', gray: 'Gray', night: 'Night', midnight: 'Midnight'};
const THEME_SWATCHES: Record<string, string> = {light: '#f7f7f5', sepia: '#f4ecd8', gray: '#e3e6e8', night: '#1c1c22', midnight: '#0d1019'};

export function ReaderDisplay({article, standalone = false, appTheme = 'light'}: {
  article: Article | null | undefined; standalone?: boolean; appTheme?: string;
}) {
  const themes = ['light', 'sepia', 'gray', 'night', 'midnight'];
  const fonts = ['serif', 'sans-serif', 'monospace'];
  const [settings, setSettings] = useState(false);
  const [readerTheme, setReaderTheme] = useState(() => preference('reader-theme', themes, ''));
  const theme = readerTheme || (themes.includes(appTheme) ? appTheme : 'light');
  const [font, setFont] = useState(() => preference('reader-font', fonts, 'serif'));
  const [size, setSize] = useState(() => numericPreference('reader-size', 14, 30, 19));
  const [spacing, setSpacing] = useState(() => numericPreference('reader-spacing', 1.3, 2.2, 1.65));
  const [width, setWidth] = useState(() => numericPreference('reader-width', 55, 80, 68));
  const appearanceButton = useRef<HTMLButtonElement>(null);
  const settingsPanel = useRef<HTMLDivElement>(null);

  // The appearance panel is a floating popover: Esc closes it first (and does
  // not fall through to closing the Reader window), an outside click closes
  // it, and focus returns to the Aa button.
  useEffect(() => {
    if (!settings) return;
    // A choice list opened from the panel lives outside it (in the body): it is part of the panel.
    const inList = (target: EventTarget | null) => target instanceof Element && !!target.closest('.glass-select-list');
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || inList(event.target)) return;
      event.stopPropagation();
      setSettings(false);
      appearanceButton.current?.focus();
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (settingsPanel.current?.contains(target) || appearanceButton.current?.contains(target) || inList(target)) return;
      setSettings(false);
    };
    const onScroll = (event: Event) => { if (!inList(event.target)) setSettings(false); };
    document.addEventListener('keydown', onKeyDown, true);
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('scroll', onScroll, true);
    return () => {
      document.removeEventListener('keydown', onKeyDown, true);
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('scroll', onScroll, true);
    };
  }, [settings]);

  return <main className={`page reader ${standalone ? 'reader-window' : ''} ${theme}`} style={{'--reader-w': `${width}ch`} as CSSProperties}>
    <div className="reader-tools">
      <Button size="sm" ref={appearanceButton} aria-label="Reader appearance" title="Reader appearance"
        aria-expanded={settings} aria-controls="reader-settings"
        onClick={() => setSettings(value => !value)}>Aa</Button>
      {standalone && <Button size="sm" className="reader-exit" aria-label="Exit reader" title="Exit reader (Esc)" onClick={() => window.close()}>Exit</Button>}
      {settings && <Glass ref={settingsPanel} id="reader-settings" className="reader-settings" variant="regular"
        role="dialog" aria-label="Reader appearance">
        <div className="reader-setting-row">
          <span id="reader-theme-label">Theme</span>
          <span role="group" aria-labelledby="reader-theme-label" className="reader-theme-swatches">
            {themes.map(value => <button key={value} type="button" className="reader-theme-swatch" aria-pressed={theme === value}
              aria-label={`${THEME_LABELS[value]} theme`} title={THEME_LABELS[value]} style={{'--swatch': THEME_SWATCHES[value]} as CSSProperties}
              onClick={() => { setReaderTheme(value); localStorage.setItem('reader-theme', value); }} />)}
          </span>
          <span aria-hidden="true" />
        </div>
        <div className="reader-setting-row">
          <span id="reader-font-label">Font</span>
          <GlassSelect labelledBy="reader-font-label" value={font} onChange={next => {
            setFont(next);
            localStorage.setItem('reader-font', next);
          }} options={fonts.map(value => ({value, label: FONT_LABELS[value]}))} />
          <span aria-hidden="true" />
        </div>
        <div className="reader-setting-row">
          <label htmlFor="reader-size">Text size</label>
          <input id="reader-size" type="range" min="14" max="30" value={size} onChange={event => {
            setSize(event.target.valueAsNumber);
            localStorage.setItem('reader-size', event.target.value);
          }} />
          <span className="reader-setting-value">{size}px</span>
        </div>
        <div className="reader-setting-row">
          <label htmlFor="reader-spacing">Line spacing</label>
          <input id="reader-spacing" type="range" min="1.3" max="2.2" step=".05" value={spacing} onChange={event => {
            setSpacing(event.target.valueAsNumber);
            localStorage.setItem('reader-spacing', event.target.value);
          }} />
          <span className="reader-setting-value">{spacing.toFixed(2)}</span>
        </div>
        <div className="reader-setting-row">
          <label htmlFor="reader-width">Column width</label>
          <input id="reader-width" type="range" min="55" max="80" step="1" value={width} onChange={event => {
            setWidth(event.target.valueAsNumber);
            localStorage.setItem('reader-width', event.target.value);
          }} />
          <span className="reader-setting-value">{width}ch</span>
        </div>
        <div className="reader-settings-footer">
          <span className="reader-settings-hint">Esc to close</span>
          <Button size="sm" onClick={() => window.print()}>Print / Save PDF</Button>
        </div>
      </Glass>}
    </div>
    {article ? <article style={{fontFamily: font, fontSize: size, lineHeight: spacing, maxWidth: `${width}ch`}}>
      <h1>{article.title}</h1>
      {article.byline && <p className="reader-byline">{article.byline}</p>}
      <div onClickCapture={event => {
        const a = (event.target as HTMLElement).closest('a[href]');
        if (a) { event.preventDefault(); window.open(a.getAttribute('href')!, '_blank'); }
      }}>{article.content}</div>
    </article> : <div className="reader-status" role="status">
      <p>{article === null ? 'Reader could not extract this page.' : 'Preparing Reader…'}</p>
      {article === null && <Button size="sm" onClick={() => location.reload()}>Retry</Button>}
    </div>}
  </main>;
}
