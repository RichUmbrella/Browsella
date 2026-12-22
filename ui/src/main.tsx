// SPDX-License-Identifier: GPL-3.0-or-later
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { CSSProperties, ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { Button, Glass, Input, ScrollArea, SearchField, Switch, Toolbar } from 'glisse';
import { AppWindow, ArrowLeft, ArrowLeftRight, ArrowRight, BookOpen, Bookmark as BookmarkIcon, Camera, ChevronLeft, ChevronRight, ChevronDown, ChevronUp, Check, Code2, Columns2, Download, EyeOff, Gauge, History, Home, KeyRound, Keyboard, Layers, MoreHorizontal, PanelLeft, PictureInPicture2, Plus, Printer, Puzzle, RotateCw, Search, Settings, ShieldAlert, ShieldCheck, Star, Minus, Square, Copy, X } from 'lucide-react';
import { GROUP_COLORS, SITE_PERMISSIONS, SITE_SETTINGS, menuCard, type SitePermissionKind, type Ask, type BrowserBridge, type PopoverKind, type Tab, type TabGroup, type Workspace } from './bridge';
import type { Article } from './reader';
import { ReaderDisplay } from './reader-display';
import { createMockBridge } from './mock';
import { BANG_DATA, DEFAULT_ENGINE, ENGINES, allEngines, isValidEngineUrl, loadCustomEngines, looksLikeUrl, resolveBang, saveCustomEngines, searchUrl } from './bangs';
import type { Engine } from './bangs';
import { inlineCompletion } from './autocomplete';
import type { Visited } from './autocomplete';
import { SHORTCUTS, comboFromEvent, defaultBindings, formatCombo, loadBindings, matchesBinding, normalizeBindings, sameBindings, saveBindings } from './shortcuts';
import type { Bindings, ShortcutAction } from './shortcuts';
import { THEMES, applyAccent, applyAppearance, bindGlisseTheme, loadAppearance, noPageMenu, saveAppearance } from './appearance';
import type { Appearance } from './appearance';
import { BUILTIN_BACKGROUNDS, backgroundLayers, loadBackground, loadCustomBackground, quantizedDisp, saveBackground, saveCustomBackground, searchForm, startAppearance } from './backgrounds';
import type { BackgroundSettings } from './backgrounds';
import { AppearancePanel, BackgroundPanel, GlassPanel, ThemePanel } from './appearance-settings';
import { createCefBridge } from './cef';
import { AskCard, permissionText } from './ask';
import { DownloadActions, dlStateLabel } from './download-row';
import { LibraryPage } from './library-pages';
import { Sidebar } from './sidebar';
import { SidebarSections, SidebarSectionsSetting, useSidebarSections } from './sidebar-sections';
import { PREVIEW_DELAY_MS, TabPreviewCard } from './tab-preview';
import { PerformancePage } from './performance-page';
import { SetupPage, type SetupStep } from './setup-page';
import { TabStrip, groupLabel, isStartUrl, tabLabel } from './tab-strip';
import { PasswordsSection } from './passwords-settings';
import 'glisse/styles.css';
import './style.css';
import { GlassSelect, uiZoom } from './glass-select';
import { motionMs } from './motion';

/** Toolbar buttons that open a card: they act on press (see the effect that uses it). */
const PRESS_MENUS = new Set(['More actions', 'Show bookmarks', 'History', 'Downloads', 'Extensions', 'Site information']);

type MoreSub = 'page' | 'library' | 'spaces';
type Layout = 'compact' | 'separate' | 'sidebar';
const layouts: Layout[] = ['compact', 'separate', 'sidebar'];
const SETTINGS_NAV = [
  'Default Browser', 'Appearance', 'Liquid Glass', 'Backgrounds', 'Themes', 'Start Page', 'Search', 'Import',
  'Tabs & Sidebar', 'Passwords', 'Privacy & Security', 'Zoom', 'Downloads', 'Extensions', 'Web Apps',
  'History', 'Shortcuts', 'About',
] as const;

/** Focus a popover row the card picked itself (not the user): its ring stays
 *  hidden until the first key press, so a mouse-opened menu shows no ring. */
function autoFocus(el: HTMLElement | null | undefined) {
  if (!el) return;
  el.dataset.autofocus = '';
  el.focus();
}
if (typeof window !== 'undefined') addEventListener('keydown', event => event.key !== 'Escape' && document.querySelectorAll<HTMLElement>('[data-autofocus]')
  .forEach(node => delete node.dataset.autofocus), {capture: true});

function DefaultBrowserSetting({embedded = false}: {embedded?: boolean}) {
  const [status, setStatus] = useState('checking');
  const request = useRef(0);
  function check(set: boolean) {
    const id = ++request.current;
    setStatus(set ? 'setting' : 'checking');
    const finish = (value: string) => {
      if (request.current === id) setStatus(set && value === 'default' ? 'updated' : value);
    };
    window.cefQuery?.({
      request: JSON.stringify({type: 'defaultBrowser', set}),
      onSuccess: finish,
      onFailure: () => finish('unverified'),
    });
  }
  useEffect(() => {
    check(false);
    return () => { request.current++; };
  }, []);
  const busy = status === 'setting' || status === 'checking';
  const isDefault = status === 'default' || status === 'updated';
  const inner = <div className="default-browser" data-search="make default browser set as default system links linux http https kde plasma start menu web search krunner">
      <span role="status">{status === 'updated' ? 'Browsella is now the default for HTTP and HTTPS links.'
        : status === 'default' ? 'Browsella is your default browser.'
        : status === 'checking' ? 'Checking your default browser…'
        : status === 'setting' ? 'Updating your default browser…'
        : status === 'unverified' ? 'Couldn’t verify your default browser. Choose Browsella in your desktop’s Default Applications settings.'
        : 'Open web links from other apps and desktop search in Browsella.'}</span>
      <Button size="md" variant={isDefault ? 'glass' : 'filled'} disabled={busy} loading={busy} onClick={() => check(true)}>
        {isDefault ? 'Reapply default' : 'Set as default browser'}
      </Button>
    </div>;
  return embedded ? inner : <section className="settings-section default-browser-card" aria-label="Default Browser">
    <h2>Default Browser</h2>
    {inner}
  </section>;
}

function Tool({label, icon, onClick, disabled, pressed, expanded, hint, controlsId, popupKind}: {
  label: string; icon: ReactNode; onClick: (event: React.MouseEvent<HTMLButtonElement>) => void; disabled?: boolean; pressed?: boolean; expanded?: boolean;
  hint?: string; controlsId?: string; popupKind?: 'menu' | 'dialog';
}) {
  return <Button type="button" size="sm" aria-label={label} title={hint ? `${label} (${hint})` : label} icon={icon}
    disabled={disabled} aria-pressed={pressed} aria-expanded={expanded}
    aria-haspopup={popupKind} aria-controls={controlsId} onClick={onClick} />;
}

/** Keep a popover mounted briefly after it closes so the overlay can retract
 *  over it. Without this the chrome page would flash its opaque base. */
function usePresence(open: boolean) {
  const [present, setPresent] = useState(open);
  const [closing, setClosing] = useState(false);
  // Mount in this render, not in an effect: the chrome view's fit() must see
  // the measured popover in the same commit that opens it.
  if (open && !present) { setPresent(true); setClosing(false); }
  useEffect(() => {
    if (open) { if (closing) setClosing(false); return; }
    if (!present) return;
    setClosing(true);
    const timer = setTimeout(() => { setPresent(false); setClosing(false); }, motionMs(130));
    return () => clearTimeout(timer);
  }, [open, present, closing]);
  return { present, closing };
}

const CHROME_WEB_STORE_ID = /(?:^|[/])([a-p]{32})(?:$|[/?#])/i;
function chromeWebStoreId(input: string): string | null {
  const value = input.trim();
  if (/^[a-p]{32}$/i.test(value)) return value.toLowerCase();
  try {
    const url = new URL(value);
    const hostOk = url.hostname === 'chromewebstore.google.com' || url.hostname === 'chrome.google.com';
    if (!hostOk) return null;
    const match = url.pathname.match(CHROME_WEB_STORE_ID) ?? url.href.match(CHROME_WEB_STORE_ID);
    return match?.[1]?.toLowerCase() ?? null;
  } catch { return null; }
}

// Interface zoom (Settings > Interface scale); the html zoom reads --ui-scale.
// Read before anything is saved: a profile whose toolbar has stored nothing yet is new.
const FRESH_PROFILE = (() => { try { return localStorage.length === 0; } catch { return false; } })();
let UI_SCALE = loadAppearance().ui.uiScale / 100;

// Width breakpoints in style.css are written for a 1.2 interface scale and
// media queries see the unzoomed window: rescale them to the current scale.
const breakpoints = new WeakMap<CSSMediaRule, string>();
function scaleBreakpoints(scale: number) {
  const visit = (rules: CSSRuleList) => {
    for (const rule of Array.from(rules)) {
      // @layer / @supports / nested @media blocks hold more rules.
      if ('cssRules' in rule) visit((rule as CSSGroupingRule).cssRules);
      if (!(rule instanceof CSSMediaRule)) continue;
      const original = breakpoints.get(rule) ?? rule.media.mediaText;
      // The minifier writes (max-width: 768px) as (width<=768px).
      if (!/width\s*[:<>]=?\s*[\d.]+px/.test(original)) continue;
      breakpoints.set(rule, original);
      const next = original.replace(/(width\s*[:<>]=?\s*)([\d.]+)px/g, (_, key: string, px: string) => `${key}${Math.round(Number(px) / 1.2 * scale)}px`);
      if (next !== rule.media.mediaText) rule.media.mediaText = next;
    }
  };
  for (const sheet of Array.from(document.styleSheets)) {
    try { visit(sheet.cssRules); } catch { /* cross-origin sheet */ }
  }
}
/** The icon-rail rule in style.css (1048px), scaled as above. */
const autoRail = () => matchMedia(`(max-width: ${Math.round(1048 / 1.2 * UI_SCALE)}px)`).matches;

function App({bridge, native, surface}: {bridge: BrowserBridge; native: boolean; surface: 'chrome' | 'popover'}) {
  const isSurface = surface === 'popover';
  const browser = useSyncExternalStore(bridge.subscribe, bridge.snapshot);
  const active = browser.tabs.find(tab => tab.id === browser.activeId)!;
  const [layout, setLayout] = useState<Layout>(() => {
    const saved = localStorage.getItem('layout');
    return layouts.find(value => value === saved) ?? 'compact';
  });
  const [reduceGlass, setReduceGlass] = useState(() => localStorage.getItem('reduce-glass') === 'true');
  const reduced = !!(isSurface ? browser.reduceGlass : reduceGlass) || !!browser.performanceSaver;
  const [sidebarSections, setSidebarSections] = useSidebarSections();
  const [sidebar, setSidebar] = useState(() => localStorage.getItem('sidebar-tabs') === 'true');
  const [sidebarRail, setSidebarRail] = useState(() => localStorage.getItem('sidebar-rail') === 'true');
  const [sidebarRight, setSidebarRight] = useState(() => localStorage.getItem('sidebar-side') === 'right');
  // Animated sidebar presence: mounted stays true through the close
  // transition so width can animate to 0 while fit() reports the
  // measured width each frame (shell inset follows in sync).
  const [sidebarMounted, setSidebarMounted] = useState(false);
  const [sidebarClosing, setSidebarClosing] = useState(false);
  const [sidebarOpening, setSidebarOpening] = useState(false);
  // Which pinned extension's popup this toolbar opened, so its button can
  // show the toggled (tinted glass) state while the popup is up.
  const [extPopupDir, setExtPopupDir] = useState<string | null>(null);
  const sidebarFirstSync = useRef(true);
  const coveredRef = useRef(false); // a full page covers the tabs
  const [settings, setSettings] = useState(false);
  const [settingsNav, setSettingsNav] = useState(native ? 'Default Browser' : 'Appearance');
  // The section list scrolls on short windows: keep the current section in view.
  useEffect(() => {
    document.querySelector('.settings-nav button[aria-current="true"]')?.scrollIntoView({block: 'nearest'});
  }, [settingsNav]);
  const [settingsQuery, setSettingsQuery] = useState('');
  const settingsSearch = useRef<HTMLInputElement>(null);
  const settingsScroll = useRef<HTMLDivElement>(null);
  function searchSettings(query: string) {
    setSettingsQuery(query);
    settingsScroll.current?.scrollTo(0, 0);
  }
  const [settingsEmpty, setSettingsEmpty] = useState(false);
  // Full pages (History/Downloads/Bookmarks/Extensions) replace the workspace
  // like Settings does; the toolbar popovers stay as quick glances with a
  // "Show all" link into these pages.
  const [fullPage, setFullPage] = useState<null | 'history' | 'downloads' | 'bookmarks' | 'extensions' | 'performance'>(null);
  const [importSource, setImportSource] = useState('');
  const [importing, setImporting] = useState(false);
  useEffect(() => { if (browser.importResult) setImporting(false); }, [browser.importResult]);
  // First launch only (never for a profile that has stored anything); Settings → About reopens it.
  // 'first': opened by itself. Private windows and web apps always start with nothing stored, so not there.
  const [setupAsked, setSetupOpen] = useState<boolean | 'first'>(() => !isSurface && !localStorage.getItem('setup-done')
    && (native ? FRESH_PROFILE : new URLSearchParams(location.search).has('setup')) && 'first');
  const setupOpen = setupAsked === 'first' ? !browser.isPrivate && !browser.appName : setupAsked;
  const setupTab = useRef(0);
  const [setupCookies, setSetupCookies] = useState(false);
  const [setupPasswords, setSetupPasswords] = useState(false);
  const tallPage = settings || fullPage !== null || setupOpen;
  // A popover view carries only one card; the shell passes it in the URL hash.
  const [showHistory, setShowHistory] = useState(() => isSurface && location.hash === '#history');
  const [showDownloads, setShowDownloads] = useState(() => isSurface && location.hash === '#downloads');
  const [showBookmarks, setShowBookmarks] = useState(() => isSurface && location.hash === '#bookmarks');
  const [showExtensions, setShowExtensions] = useState(() => isSurface && location.hash === '#extensions');
  const [showMore, setShowMore] = useState(() => isSurface && location.hash === '#more');
  const [showSuggestions, setShowSuggestions] = useState(() => isSurface && location.hash === '#suggestions');
  const [showSiteInfo, setShowSiteInfo] = useState(() => isSurface && location.hash === '#siteinfo');
  const [suggestionsOpen, setSuggestionsOpen] = useState(false);
  // The tab menu is drawn in the popover surface (above the page), as kind
  // `tabmenu:<tab id>:<x>:<y>`; the surface reads the tab id from its hash.
  const surfaceTabMenuHash = () => isSurface && location.hash.startsWith('#tabmenu:') ? location.hash.slice(1) as PopoverKind : null;
  const [surfaceTabMenu, setSurfaceTabMenu] = useState<PopoverKind | null>(surfaceTabMenuHash);
  const [tabMenuId, setTabMenuId] = useState<number | null>(() => {
    const kind = surfaceTabMenuHash();
    return kind ? Number(kind.split(':')[1]) : null;
  });
  // A page dialog or menu (`ask:<id>…`); its contents come with the state.
  const surfaceAskHash = () => isSurface && location.hash.startsWith('#ask:') ? location.hash.slice(1) as PopoverKind : null;
  const [surfaceAsk, setSurfaceAsk] = useState<PopoverKind | null>(surfaceAskHash);
  const lastAsk = useRef<Ask | null>(null);
  const lastAskKind = useRef(surfaceAsk); // kept for the closing animation
  if (surfaceAsk) lastAskKind.current = surfaceAsk;
  if (browser.ask) lastAsk.current = browser.ask;
  const ask = lastAsk.current && (surfaceAsk ?? lastAskKind.current)?.split(':')[1] === String(lastAsk.current.id) ? lastAsk.current : null;
  const [tabMenuPos, setTabMenuPos] = useState<{x: number; y: number} | null>(null);
  // The tab hover card: drawn in the popover surface as `tabpreview:<tab id>:<x>:<y>`; it never takes the keyboard.
  const [preview, setPreview] = useState<{id: number; x: number; y: number} | null>(null);
  const previewRef = useRef(preview); previewRef.current = preview;
  // A workspace switch takes the hovered tab off the strip: its card goes too.
  useEffect(() => { clearTimeout(previewTimer.current); setPreview(null); }, [browser.workspace]);
  const previewTimer = useRef(0);
  const surfacePreviewHash = () => isSurface && location.hash.startsWith('#tabpreview:') ? location.hash.slice(1) as PopoverKind : null;
  const [surfacePreview, setSurfacePreview] = useState<PopoverKind | null>(surfacePreviewHash);
  const previewKind: PopoverKind | null = isSurface ? surfacePreview
    : native && preview ? `tabpreview:${preview.id}:${preview.x}:${preview.y}` : null;
  const tabMenuKind = tabMenuId === null ? null : isSurface ? surfaceTabMenu
    : native && tabMenuPos ? `tabmenu:${tabMenuId}:${Math.round(tabMenuPos.x)}:${Math.round(tabMenuPos.y)}` as const : null;
  const [finding, setFinding] = useState(() => isSurface && location.hash === '#find');
  const [findText, setFindText] = useState('');
  const popoverKind: PopoverKind | null = tabMenuKind ?? surfaceAsk ??
    (showMore ? 'more' : showExtensions ? 'extensions' : showBookmarks ? 'bookmarks'
    : showHistory ? 'history' : showDownloads ? 'downloads' : showSiteInfo ? 'siteinfo'
    : native && finding ? 'find'
    : (isSurface ? showSuggestions : suggestionsOpen) ? 'suggestions' : null) ?? previewKind;
  const morePopover = usePresence(showMore);
  // More's child lists replace the card's contents in place (spec section 1).
  const [moreSub, setMoreSub] = useState<MoreSub | null>(null);
  const moreReturn = useRef<MoreSub | null>(null);
  useEffect(() => { if (!showMore) { setMoreSub(null); moreReturn.current = null; } }, [showMore]);
  useEffect(() => {
    // Focus the first row of a child list, or the originating row on return.
    if (!showMore) return;
    const card = document.getElementById('popover-more');
    const target = moreSub ? card?.querySelector<HTMLElement>('button:not(:disabled)')
      : moreReturn.current ? card?.querySelector<HTMLElement>(`[data-sub="${moreReturn.current}"]`) : null;
    autoFocus(target);
  }, [moreSub, showMore]);
  const extensionsPopover = usePresence(showExtensions);
  const bookmarksPopover = usePresence(showBookmarks);
  const historyPopover = usePresence(showHistory);
  const findPopover = usePresence(native && finding);
  const downloadsPopover = usePresence(showDownloads);
  const suggestionsPopover = usePresence(isSurface ? showSuggestions : suggestionsOpen);
  const siteinfoPopover = usePresence(showSiteInfo);
  // Permission rows listed since the card opened: clearing one (Ask) must not pull it out from under the pointer.
  const shownPermissions = useRef(new Set<SitePermissionKind>());
  useEffect(() => { if (!showSiteInfo) shownPermissions.current.clear(); }, [showSiteInfo]);
  // The size-to-content view can only ever show one card: a hidden view freezes
  // its timers, so per-card presence could leave a stale card mounted. One
  // presence keeps the last kind for the exit animation, then unmounts it.
  const surfacePresence = usePresence(isSurface && popoverKind !== null);
  // Imported passwords ride only on demand (Settings), not every poll.
  useEffect(() => { if (settings && native && !isSurface) bridge.dispatch({type: 'getPasswords'}); }, [settings, native, isSurface, bridge, browser.importResult]);
  // The surface instance owns its card switches/closes: publish kind changes
  // after mount (skipping the initial null, which would clear a header-set
  // kind in a mount race) so shell overlay + header pressed states follow.
  const prevSurfaceKind = useRef<string | null | undefined>(undefined);
  // The kind the shell last set through location.hash: echoing it back is
  // redundant and, arriving late, reopened a menu the header just closed.
  // The view is created already showing a kind, so that one came from the shell
  // too: without it the first close was never reported, and the next click on the
  // toolbar button only closed a menu nobody could see.
  const shellKind = useRef<string | null>(isSurface ? location.hash.replace(/^#/, '') || null : null);
  useEffect(() => {
    if (!isSurface || !native) return;
    if (prevSurfaceKind.current === undefined) { prevSurfaceKind.current = popoverKind; return; }
    if (prevSurfaceKind.current !== popoverKind) {
      prevSurfaceKind.current = popoverKind;
      if (popoverKind !== shellKind.current) bridge.dispatch({type: 'popover', kind: popoverKind});
    }
  }, [isSurface, native, bridge, popoverKind]);
  // Retract the overlay the moment the card unmounts (event, not timer):
  // the shell's delayed hide is only a backstop if this never arrives.
  const surfacePresentRef = useRef(surfacePresence.present);
  useEffect(() => {
    const was = surfacePresentRef.current;
    surfacePresentRef.current = surfacePresence.present;
    if (isSurface && was && !surfacePresence.present) bridge.dispatch({type: 'popoverGone'});
  }, [isSurface, surfacePresence.present, bridge]);
  const lastSurfaceKind = useRef(popoverKind);
  if (popoverKind) lastSurfaceKind.current = popoverKind;
  const cardShown = (kind: NonNullable<typeof popoverKind> | 'tabmenu' | 'tabpreview' | 'ask', presence: {present: boolean}) =>
    isSurface ? surfacePresence.present && (lastSurfaceKind.current === kind || !!lastSurfaceKind.current?.startsWith(`${kind}:`))
      : presence.present && !native;
  const cardClosing = (presence: {closing: boolean}) =>
    isSurface ? surfacePresence.closing : presence.closing;
  const [zen, setZen] = useState(() => localStorage.getItem('zen') === 'true');
  // Optional buttons in the library/tools group (Settings → Toolbar buttons).
  const [toolbarExtras, setToolbarExtras] = useState<string[]>(() => {
    try { const v = JSON.parse(localStorage.getItem('toolbar-extras') ?? 'null'); if (Array.isArray(v)) return v.filter(x => typeof x === 'string'); } catch { /* default below */ }
    return ['history', 'downloads', 'settings'];
  });
  const toggleToolbarExtra = (id: string, on: boolean) => setToolbarExtras(list => {
    const next = on ? [...new Set([...list, id])] : list.filter(x => x !== id);
    localStorage.setItem('toolbar-extras', JSON.stringify(next)); return next;
  });
  const [theme, setTheme] = useState(() => THEMES.some(t => t.id === localStorage.getItem('theme')) ? localStorage.getItem('theme')! : 'midnight');
  const [appearance, setAppearance] = useState<Appearance>(loadAppearance);
  const [background, setBackground] = useState<BackgroundSettings>(loadBackground);
  const [customBackground, setCustomBackground] = useState<string | null>(loadCustomBackground);
  // The chrome view can be just the toolbar strip, so the wallpaper inside it
  // is always sized to the whole window: track the real window size.
  // In CSS px of this (UI_SCALE-zoomed) document: every use is a CSS length.
  const [windowSize, setWindowSize] = useState(() => ({
    width: (window.outerWidth || window.innerWidth) / UI_SCALE, height: (window.outerHeight || window.innerHeight) / UI_SCALE,
  }));
  useEffect(() => {
    const update = () => setWindowSize({
      width: (window.outerWidth || window.innerWidth) / UI_SCALE, height: (window.outerHeight || window.innerHeight) / UI_SCALE,
    });
    window.addEventListener('resize', update);
    return () => window.removeEventListener('resize', update);
  }, []);
  // Collapsed header height as reported by fit(): the shell insets the page
  // by this much, so the sidebar's wallpaper copy needs it to line up with
  // the page's own photo (see sidebarWallImgStyle below).
  const [headerH, setHeaderH] = useState(0);
  // Natural size of an uploaded custom background, for the same geometry.
  const [customImgSize, setCustomImgSize] = useState<[number, number] | null>(null);
  useEffect(() => {
    setCustomImgSize(null);
    if (background.mode !== 'custom' || !customBackground) return;
    const img = new Image();
    img.onload = () => setCustomImgSize([img.naturalWidth, img.naturalHeight]);
    img.src = customBackground;
  }, [background.mode, customBackground]);
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    if (native) return;
    const timer = window.setInterval(() => setNow(new Date()), 30_000);
    return () => window.clearInterval(timer);
  }, [native]);
  const [customEngines, setCustomEngines] = useState<Engine[]>(loadCustomEngines);
  const [engine, setEngine] = useState(() => {
    const saved = localStorage.getItem('search-engine');
    return allEngines(loadCustomEngines()).some(e => e.id === saved) ? saved! : DEFAULT_ENGINE;
  });
  const [engineError, setEngineError] = useState('');
  const [startShortcutError, setStartShortcutError] = useState('');
  const [downloadsError, setDownloadsError] = useState('');
  const [extPathError, setExtPathError] = useState('');
  const [webStoreError, setWebStoreError] = useState('');
  const [confirming, setConfirming] = useState<string | null>(null);
  const confirmTimer = useRef<number | undefined>(undefined);
  const deleteTimer = useRef<number | undefined>(undefined);
  const pendingZoom = useRef<number | null>(null);
  useEffect(() => {
    if (pendingZoom.current !== null && browser.zoomPercent === pendingZoom.current) pendingZoom.current = null;
  }, [browser.zoomPercent]);
  const lastFillRef = useRef(35);
  // Two-step confirm for destructive actions (clears): first click arms the
  // button ("Click again") for 3s, second click runs it.
  function confirmAction(key: string, label: string, action: () => void, confirmLabel = 'Click again') {
    const armed = confirming === key;
    return {
      children: armed ? confirmLabel : label,
      destructive: armed,
      style: {minWidth: 104},
      onClick: () => {
        if (confirming === key) {
          setConfirming(null);
          action();
          return;
        }
        setConfirming(key);
        window.clearTimeout(confirmTimer.current);
        confirmTimer.current = window.setTimeout(() => setConfirming(null), 3000);
      },
    };
  }
  // Two-step arm for icon-only delete buttons (history/bookmark rows): first
  // click arms (red "!" state via .armed), second click within 3s deletes.
  const [armedDelete, setArmedDelete] = useState<string | null>(null);
  function armDelete(key: string, action: () => void) {
    if (armedDelete === key) {
      setArmedDelete(null);
      window.clearTimeout(deleteTimer.current);
      action();
      return;
    }
    setArmedDelete(key);
    window.clearTimeout(deleteTimer.current);
    deleteTimer.current = window.setTimeout(() => setArmedDelete(null), 3000);
  }
  const [omniQuery, setOmniQuery] = useState('');
  // Address text: Glisse Input is controlled, so all edits go through state.
  const [editText, setEditText] = useState('');
  const [omniOpen, setOmniOpen] = useState(false);
  const [omniIndex, setOmniIndex] = useState(-1);
  const [omniRect, setOmniRect] = useState<{left: number; width: number; top: number} | null>(null);
  const [bindings, setBindings] = useState(loadBindings);
  const combo = (id: ShortcutAction) => formatCombo(bindings[id]).join('+');
  const [capturing, setCapturing] = useState<ShortcutAction | null>(null);
  const [shortcutError, setShortcutError] = useState('');
  const adoptedBindings = useRef(false);
  useLayoutEffect(() => {
    // The popover view is a second instance of this app; it inherits
    // `data-theme`, and must never reset the app theme from its own
    // (separate-origin, empty) storage or re-dispatch `setTheme`.
    if (isSurface) return;
    document.documentElement.dataset.theme = theme;
    localStorage.setItem('theme', theme);
  }, [theme, isSurface]);
  useEffect(() => {
    if (native && !isSurface) bridge.dispatch({type: 'setTheme', theme});
  }, [theme, native, bridge, isSurface]);
  // Every appearance control writes CSS custom properties and is persisted.
  useLayoutEffect(() => {
    if (isSurface) return;
    const scale = appearance.ui.uiScale / 100;
    applyAppearance(document.documentElement, appearance, reduced);
    saveAppearance(appearance);
    // Size effects read UI_SCALE on resize: rerun them at the new scale.
    if (scale !== UI_SCALE) { UI_SCALE = scale; scaleBreakpoints(scale); window.dispatchEvent(new Event('resize')); }
  }, [appearance, reduced, isSurface]);
  useEffect(() => {
    if (isSurface) return;
    applyAccent(document.documentElement, appearance.accent, theme);
  }, [appearance.accent, theme, isSurface]);
  // Relay glass variables to the shell so the popover surface + ext frames
  // can paint with the same material (they are separate documents).
  useEffect(() => {
    if (!native || isSurface) return;
    const fixed = ['--ui-scale', '--tab-radius', '--btn-radius', '--sidebar-w', '--omnibox-h', '--radius-scale', '--space-scale', '--density-scale', '--anim-scale', '--accent', '--accent-soft', '--focus-edge', '--caret'];
    // All of it after the last step: reading every variable per slider step made dragging lag.
    const timer = window.setTimeout(() => {
      const cs = getComputedStyle(document.documentElement);
      const vars: Record<string, string> = {};
      for (const name of [...cs]) {
        if (name.startsWith('--k-') || name.startsWith('--r-') || name.startsWith('--sp-') || name.startsWith('--dur') || name.startsWith('--ease-') || fixed.includes(name)) {
          const value = cs.getPropertyValue(name).trim();
          if (value) vars[name] = value;
        }
      }
      if (reduced) vars['--k-reduced'] = '1';
      bridge.dispatch({type: 'setAppearanceVars', vars});
    }, 200);
    return () => window.clearTimeout(timer);
  }, [native, isSurface, bridge, appearance, reduced]);
  useEffect(() => { saveBackground(background); }, [background]);
  useEffect(() => { saveCustomBackground(customBackground); }, [customBackground]);
  // The native start page is a separate document: hand its appearance to the
  // shell (which injects it into start.html) whenever it changes.
  useEffect(() => {
    if (!native || isSurface) return;
    const form = searchForm(searchUrl('browsella', engine, customEngines));
    const payload = startAppearance(background, customBackground, form?.action ?? '', form?.param ?? 'q', appearance.accent);
    const timer = window.setTimeout(() => bridge.dispatch({type: 'setStartAppearance', appearance: payload}), 200);
    return () => window.clearTimeout(timer);
  }, [native, isSurface, bridge, background, customBackground, engine, customEngines, appearance.accent]);
  // Explicit settled start-page photo geometry (quantized px, shared with
  // the sidebar copy via quantizedDisp): the start view keeps this exact
  // displayed size across a sidebar toggle, so its last bounds tick does
  // not re-raster the photo. Dispatched live (no reload) when it changes.
  const lastStartGeom = useRef('');
  useEffect(() => {
    if (!native || isSurface) return;
    const imgSize = background.mode === 'image' ? [3840, 2160] as const
      : background.mode === 'custom' ? customImgSize : null;
    if (!imgSize || headerH <= 0 || windowSize.width <= 0 || windowSize.height <= headerH) return;
    const settledSideW = !zen && (sidebar || layout === 'sidebar') ? (sidebarRail || autoRail() ? 52 : appearance.ui.sidebarWidth) : 0;
    const boxW = windowSize.width - settledSideW + 64;
    const boxH = windowSize.height - headerH + 64;
    if (boxW <= 0 || boxH <= 0) return;
    const {dispW, dispH, pctX, pctY} = quantizedDisp(background.fit,
      backgroundLayers(background, customBackground).position, imgSize[0], imgSize[1], boxW, boxH);
    // These are toolbar CSS px (zoomed by UI_SCALE); start.html has its own
    // fixed 1.2 zoom. Same 32px bleed on both sides, each in its own px.
    const k = UI_SCALE / 1.2;
    const size = `${Math.round(dispW * k)}px ${Math.round(dispH * k)}px`;
    const at = (free: number, pct: number) => Math.round((free * pct / 100 - 32) * k + 32);
    const position = `${at(boxW - dispW, pctX)}px ${at(boxH - dispH, pctY)}px`;
    const key = `${size}|${position}`;
    if (key === lastStartGeom.current) return;
    lastStartGeom.current = key;
    bridge.dispatch({type: 'setStartGeometry', size, position});
  }, [native, isSurface, bridge, background, customBackground, customImgSize, windowSize, headerH, zen, sidebar, layout, appearance.ui.sidebarWidth, sidebarRail]);
  // The shell shows its first tab on the first measurement. Send it before
  // passive effects enqueue state polls and preference updates.
  useLayoutEffect(() => {
    if (!native || isSurface) return;
    const rectBottom = (selector: string) => {
      const node = document.querySelector(selector);
      return node ? node.getBoundingClientRect().bottom + window.scrollY : 0;
    };
    let lastHeaderVar = '';
    let lastPageXVar = '';
    let followed: Animation | undefined;
    let live = true;
    const fit = () => {
      // The header view scrolls as a fallback in Chromium; keep chrome pinned.
      window.scrollTo(0, 0);
      document.documentElement.scrollTop = 0;
      document.body.scrollTop = 0;
      const chrome = document.querySelector('.chrome');
      const paddingBottom = (chrome ? parseFloat(getComputedStyle(chrome).paddingBottom) || 0 : 0) * UI_SCALE;
      // Measure actual rendered content, never `.chrome`'s current (already
      // expanded) height, which would feed stale `innerHeight` back into fit.
      // The find bar and the permission/download questions sit under the toolbar
      // and push the page down while open: anything below the header is covered
      // by the page view.
      const promptBottom = Math.max(0, ...[...document.querySelectorAll('.chrome-prompt')].map(node => node.getBoundingClientRect().bottom));
      const headerBottom = Math.max(rectBottom('.title-row'), rectBottom('.browser-toolbar'), rectBottom('.find-bar'), promptBottom);
      const height = tallPage ? Math.round(window.outerHeight)
        : zen ? Math.max(Math.round(38 * UI_SCALE), promptBottom && Math.ceil(promptBottom + 5 * UI_SCALE))
        : Math.ceil((headerBottom || 0) + paddingBottom + 5 * UI_SCALE);
      if (height <= 0) return;
      let overlayHeight = height;
      const sidebarOpen = sidebarMounted || sidebar || layout === 'sidebar';
      if (!tallPage && !zen) {
        // The sidebar is a full-height column: the chrome overlay spans the
        // whole window and the shell insets the page content to its right.
        if (sidebarOpen) overlayHeight = Math.round(window.outerHeight);
        // Every floating surface must fit inside the chrome view or the view
        // clips it: suggestions, the tab menu, extension/bookmark popovers,
        // find and prompts.
        const extraBottoms = [
          ['.find-bar', paddingBottom + 5 * UI_SCALE],
          ['.tab-menu', 5 * UI_SCALE],
          ['.omnibox-suggestions', 5 * UI_SCALE],
          ['.chrome-popover', 5 * UI_SCALE],
        ] as const;
        for (const [selector, allowance] of extraBottoms) {
          const bottom = rectBottom(selector);
          if (bottom > 0) overlayHeight = Math.max(overlayHeight, Math.ceil(bottom + allowance));
        }
      }
      // The sidebar is a real column: report its measured width so the shell
      // insets page content by exactly what is drawn (the width is a setting).
      const sidebarNode = document.querySelector('.sidebar');
      const sidebarWidth = sidebarNode ? Math.round(sidebarNode.getBoundingClientRect().width) : 244;
      // Publish the page's origin so the chrome strips can line their copy of
      // the wallpaper up with the page's own (see .glass-wall).
      const pageX = !zen && sidebarNode && !sidebarRight ? sidebarWidth : 0;
      const root = document.documentElement;
      // Only write vars when they change: fit() runs on most renders, and
      // redundant style writes churn style recalc (and repaint of the
      // filtered glass-wall layers) for no visual change.
      const headerVar = `${height / UI_SCALE}px`;
      if (headerVar !== lastHeaderVar) { root.style.setProperty('--header-h', headerVar); lastHeaderVar = headerVar; }
      const pageXVar = `${pageX / UI_SCALE}px`;
      if (pageXVar !== lastPageXVar) { root.style.setProperty('--page-x', pageXVar); lastPageXVar = pageXVar; }
      setHeaderH(prev => prev === height / UI_SCALE ? prev : height / UI_SCALE); // CSS px, like windowSize
      // While it slides, report the measured width each frame: the shell moves
      // the page along with the edge and resizes it once, where the window
      // hides it. On the right the page cannot move out of the way, so it
      // takes its final size from the click on.
      const slide = sidebarRight ? undefined : sidebarNode?.getAnimations().find(animation => animation.playState === 'running');
      if (slide && slide !== followed) { followed = slide; slide.finished.then(() => { if (live) fit(); }, () => {}); }
      // In a narrow window the sidebar is a 52px icon rail (spec section 5).
      const targetVar = autoRail() || document.querySelector('.sidebar.rail') ? 52 * UI_SCALE
        : (parseFloat(getComputedStyle(root).getPropertyValue('--sidebar-w')) * UI_SCALE) || sidebarWidth;
      // The click's own render comes before the one that starts the slide: hold the page still for it.
      const starting = !sidebarRight && !sidebarFirstSync.current && sidebarMounted !== (sidebar || layout === 'sidebar') && !sidebarClosing;
      const dispatchWidth = zen ? 0 : starting ? (sidebarMounted ? sidebarWidth : 0) : slide ? sidebarWidth : !zen && (sidebar || layout === 'sidebar') ? Math.round(targetVar) : 0;
      bridge.dispatch({type: 'resize', height, overlayHeight: tallPage ? height : overlayHeight,
        sidebarWidth: dispatchWidth, sidebarRight, sidebarSliding: !zen && (starting || !!slide)});
      if (omniOpen) captureOmniRect();
    };
    // Settings and other full pages take long to draw the first time. The page
    // stays in view until they have: a third frame starts only once the first is on screen.
    let held = 0;
    if (tallPage && !coveredRef.current && !sidebarFirstSync.current) {
      const draw = (left: number) => { held = left ? requestAnimationFrame(() => draw(left - 1)) : 0; if (!left) fit(); };
      draw(3);
    } else fit();
    coveredRef.current = tallPage;
    if (tallPage) {
      window.addEventListener('resize', fit);
      return () => { live = false; cancelAnimationFrame(held); if (held) coveredRef.current = false; window.removeEventListener('resize', fit); };
    }
    const root = document.querySelector('.chrome')?.parentElement ?? document.body;
    if (typeof ResizeObserver === 'undefined') return () => { live = false; };
    const observer = new ResizeObserver(fit);
    document.querySelectorAll('.chrome, .workspace, .sidebar, .omnibox-suggestions, .tab-menu, .find-bar')
      .forEach(node => observer.observe(node));
    const targets = '.chrome, .workspace, .sidebar, .omnibox-suggestions, .tab-menu, .find-bar';
    // Panels mount and unmount: watch the new ones, at most once a frame (typing and tab titles change the DOM constantly).
    let queued = 0;
    const mutation = new MutationObserver(() => {
      if (queued) return;
      queued = requestAnimationFrame(() => { queued = 0; document.querySelectorAll(targets).forEach(node => observer.observe(node)); fit(); });
    });
    mutation.observe(root, {childList: true, subtree: true});
    return () => { live = false; cancelAnimationFrame(queued); observer.disconnect(); mutation.disconnect(); };
  // Not on tab changes: the observers above catch what they change, and re-subscribing on every tab update
  // re-measured (a forced style and layout) several times per tab action, mid-animation.
  }, [settings, fullPage, setupOpen, zen, native, isSurface, bridge, omniOpen,
    sidebar, sidebarMounted, sidebarClosing, sidebarRail, sidebarRight, layout]);

  // Popovers are separate native views: publish which one is open and mirror
  // kinds the shell switches (header buttons, History inside the menu).
  // Only changes the shell doesn't have yet: echoing Downloads (opened for a download) back
  // arrived after a permission card had taken its place, and closed that card.
  const shellHas = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (!native || isSurface || popoverKind === shellHas.current) return;
    shellHas.current = popoverKind;
    bridge.dispatch({type: 'popover', kind: popoverKind});
  }, [native, bridge, popoverKind, isSurface]);

  // An extension popup is a separate view: clicks in the chrome close it, as a
  // native popup would. Its own toolbar button is the toggle and is exempt.
  useEffect(() => {
    if (!native || isSurface || !browser.extPopupOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if ((event.target as HTMLElement | null)?.closest('[data-ext-popup-toggle]')) return;
      bridge.dispatch({type: 'closeExtensionPopup'});
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') bridge.dispatch({type: 'closeExtensionPopup'});
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [native, isSurface, browser.extPopupOpen, bridge]);

  // Cards follow the same rule: a click anywhere in the toolbar closes them.
  // Their own buttons toggle, and the page side is the shell's (focus).
  const pageMenu = browser.ask?.type === 'menu' ? browser.ask.id : null;
  useEffect(() => {
    if (!native || isSurface || (pageMenu === null && (popoverKind === null || popoverKind === 'suggestions' || tabMenuKind !== null))) return;
    const onPointerDown = (event: PointerEvent) => {
      if (pageMenu !== null) { bridge.dispatch({type: 'answer', id: pageMenu, ok: false, text: '', item: 0}); return; }
      if ((event.target as HTMLElement | null)?.closest('[aria-expanded], [aria-pressed]')) return;
      setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowSiteInfo(false);
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    return () => document.removeEventListener('pointerdown', onPointerDown, true);
  }, [native, isSurface, bridge, popoverKind, tabMenuKind, pageMenu]);

  // A press on the empty tab strip went to the window manager as a drag and left the menu open. While a menu
  // (or extension pop-up) is open the drag areas are no-drag (style.css, data-card-open), so the press lands
  // here and closes it; the extension pop-up closes through its own pointerdown effect.
  const cardOpen = native && !isSurface && (menuCard(popoverKind) || browser.extPopupOpen);
  useEffect(() => {
    if (!cardOpen) return;
    const down = (event: PointerEvent) => {
      if (!(event.target as Element | null)?.matches('.window-drag, .tab-row')) return;
      setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowSiteInfo(false);
      setTabMenuId(null);
    };
    document.addEventListener('pointerdown', down, true);
    return () => document.removeEventListener('pointerdown', down, true);
  }, [cardOpen]);

  // Menu buttons open on press, as Chromium's do: on click they waited for the release, which a normal click
  // holds for 60-120 ms. The release's click is then dropped; Enter and Space still click (detail 0).
  useEffect(() => {
    if (!native || isSurface) return;
    let pressed: Element | null = null;
    const down = (event: PointerEvent) => {
      pressed = null;
      if (event.button !== 0 || event.pointerType === 'touch') return;
      const button = (event.target as Element | null)?.closest('button');
      if (!(button instanceof HTMLButtonElement) || button.disabled || !PRESS_MENUS.has(button.getAttribute('aria-label') ?? '')) return;
      pressed = button;
      button.click();
    };
    const click = (event: MouseEvent) => {
      if (!event.isTrusted) return;
      if (pressed && event.detail > 0 && (event.target as Element | null)?.closest('button') === pressed) { event.stopPropagation(); event.preventDefault(); }
      pressed = null;
    };
    document.addEventListener('pointerdown', down, true);
    document.addEventListener('click', click, true);
    return () => { document.removeEventListener('pointerdown', down, true); document.removeEventListener('click', click, true); };
  }, [native, isSurface]);

  // The tracked popup dir only lives while its popup is open (any close
  // path — toggle, Escape, outside click — clears extPopupOpen).
  useEffect(() => {
    if (!browser.extPopupOpen) setExtPopupDir(null);
  }, [browser.extPopupOpen]);

  useEffect(() => {
    if (!isSurface) return;
    const apply = () => {
      const kind = location.hash.replace(/^#/, '');
      shellKind.current = kind || null;
      setShowMore(kind === 'more');
      setShowExtensions(kind === 'extensions');
      setShowBookmarks(kind === 'bookmarks');
      setShowHistory(kind === 'history');
      setShowDownloads(kind === 'downloads');
      setShowSuggestions(kind === 'suggestions');
      setShowSiteInfo(kind === 'siteinfo');
      setFinding(kind === 'find');
      const menu = kind.startsWith('tabmenu:') ? kind as PopoverKind : null;
      setSurfaceTabMenu(menu);
      setSurfaceAsk(surfaceAskHash());
      setSurfacePreview(surfacePreviewHash());
      if (kind.startsWith('ask:')) bridge.dispatch({type: 'state'});
      setTabMenuId(menu ? Number(menu.split(':')[1]) : null);
    };
    addEventListener('hashchange', apply);
    return () => removeEventListener('hashchange', apply);
  }, [isSurface]);

  // Size-to-content: report the card so the shell can shrink-wrap the view.
  useEffect(() => {
    if (!isSurface || !native) return;
    // The card can mount after this effect (suggestions wait for the relayed
    // omni state), so watch the DOM and (re)observe whichever card is current.
    let card: Element | null = null;
    let rows: Element | null = null;
    const report = () => {
      if (!(card instanceof HTMLElement)) return;
      const dpr = devicePixelRatio || 1;
      // A card that ends partway into a pixel would lose its bottom edge to the rounding below: grow it to a whole one.
      const scrolled = card.scrollTop;
      card.style.minHeight = card.style.maxHeight = card.style.overflowY = '';
      // Taller than the window has room for (the shell says how much): scroll instead of running off its edge.
      const room = (window as {browsellaRoom?: number}).browsellaRoom;
      if (room && !rows && card.getBoundingClientRect().height > room) { card.style.maxHeight = `${room / uiZoom()}px`; card.style.overflowY = 'auto'; }
      card.scrollTop = scrolled;
      card.style.minHeight = `${Math.ceil(card.getBoundingClientRect().height * dpr - 0.05) / dpr / uiZoom()}px`;
      const rect = card.getBoundingClientRect();
      // Report the card's far edges, not just its size: the card currently
      // sits offset inside the surface view, and
      // sizing the view to rect.width/height alone
      // clipped the card entirely below the view. Once the surface CSS
      // places the card at (0,0), right/bottom equal width/height again.
      // Device pixels, floored: the shell picks the view size that ends on
      // the card's last whole pixel (rounding up showed a 1px view-background
      // line; a DIP floor cut the rim off at fractional scales).
      bridge.dispatch({type: 'popoverSize', width: Math.floor(rect.right * dpr + 0.05), height: Math.floor(rect.bottom * dpr + 0.05), scale: dpr,
        // Suggestions: the view has room for every row, only the card's part of it shows.
        ...(rows && {clip: Math.floor(rows.getBoundingClientRect().bottom * dpr + 0.05)})});
    };
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(report);
    const attach = () => {
      // The view is only as big as the card; the window's height caps how tall it may get.
      document.documentElement.style.setProperty('--win-h', `${outerHeight / uiZoom()}px`);
      const next = document.querySelector('.suggestions-room, .chrome-popover');
      const nextRows = document.querySelector('.omnibox-suggestions-card');
      // Other rows in the same card (a submenu): its least height, set below, keeps it from shrinking by itself.
      if (next === card && nextRows === rows) { if (!rows) report(); return; }
      if (card) observer.unobserve(card);
      if (rows) observer.unobserve(rows);
      card = next; rows = nextRows;
      if (rows) observer.observe(rows);
      if (card) { observer.observe(card); report(); }
    };
    attach();
    addEventListener('browsella-room', report);
    // Not via requestAnimationFrame: the view stays hidden until this report, and a hidden view runs no frames,
    // so cards that mount late (dialogs and permission questions wait for the state) were never shown.
    const mutations = new MutationObserver(attach);
    mutations.observe(document.body, {childList: true, subtree: true});
    return () => { observer.disconnect(); mutations.disconnect(); removeEventListener('browsella-room', report); };
  }, [isSurface, native, bridge, popoverKind]);

  // The header view follows kinds that the popover view switches on its own.
  useEffect(() => {
    if (!native || isSurface) return;
    const sync = (event: Event) => {
      const kind = (event as CustomEvent<string | null>).detail;
      // A question card is the popover view's own: the toolbar shows none.
      shellHas.current = kind?.startsWith('ask:') ? null : kind;
      setShowMore(kind === 'more');
      setShowExtensions(kind === 'extensions');
      setShowBookmarks(kind === 'bookmarks');
      setShowHistory(kind === 'history');
      setShowDownloads(kind === 'downloads');
      setShowSiteInfo(kind === 'siteinfo');
      if (kind !== 'find') setFinding(false);
      if (!kind?.startsWith('tabmenu:')) { setTabMenuId(null); setTabMenuPos(null); }
      if (!kind?.startsWith('tabpreview:')) { clearTimeout(previewTimer.current); setPreview(null); }
    };
    addEventListener('browsella-popover-kind', sync as EventListener);
    // The shell nudges the suggestions card per keystroke: refresh now.
    const omni = () => bridge.dispatch({type: 'state'});
    if (isSurface) addEventListener('browsella-omni', omni);
    return () => { removeEventListener('browsella-popover-kind', sync as EventListener); removeEventListener('browsella-omni', omni); };
  }, [native, isSurface, bridge]);
  // The shell persists shortcuts synchronously and survives a crash, so its
  // session copy wins over a possibly-stale localStorage on startup.
  useEffect(() => {
    if (!native || adoptedBindings.current || !browser.shortcuts) return;
    adoptedBindings.current = true;
    const next = normalizeBindings(browser.shortcuts);
    if (sameBindings(bindings, next)) return;
    setBindings(next);
    saveBindings(next);
  }, [native, browser.shortcuts, bindings]);

  function applyBindings(next: Bindings) {
    setBindings(next);
    saveBindings(next);
    if (native) bridge.dispatch({type: 'setShortcuts', bindings: next});
  }

  function newTab() {
    navigate(() => bridge.dispatch({type: 'newTab'}));
    if (!isSurface) requestAnimationFrame(() => address.current?.focus());
  }
  function openLink(url: string) {
    setTabMenuId(null);
    navigate(async () => { await bridge.dispatch({type: 'newTab'}); bridge.dispatch({type: 'navigate', input: url}); });
  }
  function closeActive() {
    navigate(() => bridge.dispatch({type: 'closeActive'}));
  }
  function cycleTabs(direction: 'next' | 'prev') {
    navigate(() => bridge.dispatch({type: 'cycle', direction}));
  }
  function newTabAt() {
    navigate(() => bridge.dispatch({type: 'newTabAt'}));
  }
  function closeLeft() {
    navigate(() => bridge.dispatch({type: 'closeLeft'}));
  }
  function pinTab(tab: Tab) {
    const id = tab.id;
    bridge.dispatch({type: 'pin', id, pinned: !tab.pinned});
  }
  async function copyText(text: string) {
    try { await navigator.clipboard?.writeText(text); return; } catch { }
    const ta = document.createElement('textarea');
    ta.value = text; ta.style.position = 'fixed'; ta.style.opacity = '0';
    document.body.appendChild(ta); ta.select();
    document.execCommand('copy');
    ta.remove();
  }
  async function copySecret(text: string) {
    await copyText(text);
    bridge.dispatch({type: 'clearCopiedPassword'});
  }
  function toggleSidebar() {
    setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false);
    setSidebarTabs(!isSidebarNow.current);
  }
  function toggleHistory() {
    setShowHistory(value => !value);
    setShowDownloads(false);
  }
  function reload() {
    if (isStartUrl(active.url) && !active.loading) return;
    if (document.activeElement !== address.current || !addressTyped.current) setEditText(isStartUrl(active.url) ? '' : active.url);
    bridge.dispatch({type: 'reload'});
  }
  const findInput = useRef<HTMLInputElement>(null);
  // The Find card closed another way (another card, a click elsewhere): clear the highlights with it.
  const wasFinding = useRef(false);
  useEffect(() => {
    if (isSurface && wasFinding.current && !finding) { setFindText(''); bridge.dispatch({type: 'stopFind'}); }
    wasFinding.current = finding;
  }, [isSurface, finding, bridge]);
  function showFind() {
    if (settingsSearch.current) {
      settingsSearch.current.focus({preventScroll: true});
      settingsSearch.current.select();
      return;
    }
    setFinding(true);
    // In the app Find is a card in the popover layer, which takes the keyboard itself.
    if (native) { setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowSiteInfo(false); return; }
    // Already open: Ctrl+F again re-selects the query (the effect below only runs on open).
    findInput.current?.focus({preventScroll: true});
    findInput.current?.select();
  }
  // Focus after the bar has rendered; don't let Chromium scroll chrome down to
  // reveal Find before the view has room (which pushed tabs off-screen).
  useEffect(() => {
    if (!finding) return;
    document.documentElement.scrollTop = 0;
    document.body.scrollTop = 0;
    findInput.current?.focus({preventScroll: true});
    findInput.current?.select();
  }, [finding]);
  function findBody() {
    return <>
          <form onSubmit={event => {
            event.preventDefault();
            if (findText.trim()) bridge.dispatch({type: 'find', text: findText, direction: 'next'});
          }}>
            <input ref={findInput} aria-label="Find in page" placeholder="Find in page" value={findText} maxLength={512}
              onKeyDown={event => {
                if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); stopFind(true); }
                if (event.key === 'Enter' && event.shiftKey && findText.trim()) {
                  event.preventDefault();
                  bridge.dispatch({type: 'find', text: findText, direction: 'previous'});
                }
              }}
              onChange={event => {
                const text = event.target.value;
                setFindText(text);
                if (text.trim()) bridge.dispatch({type: 'find', text, direction: 'initial'});
                else bridge.dispatch({type: 'stopFind'});
              }} />
          </form>
          <span role="status" className={findText.trim() && !browser.findMatches?.[0] ? 'find-none' : undefined}>{
            !findText.trim() ? '' : !browser.findMatches?.[0] ? 'No matches'
            : browser.findMatches[1] > 0 ? `${browser.findMatches[1]} of ${browser.findMatches[0]}`
            : `${browser.findMatches[0]} ${browser.findMatches[0] === 1 ? 'match' : 'matches'}`}</span>
          <Tool label="Previous match" hint="Shift+Enter" icon={<ChevronUp />} disabled={!findText.trim()}
            onClick={() => bridge.dispatch({type: 'find', text: findText, direction: 'previous'})} />
          <Tool label="Next match" hint="Enter" icon={<ChevronDown />} disabled={!findText.trim()}
            onClick={() => bridge.dispatch({type: 'find', text: findText, direction: 'next'})} />
          <Tool label="Close find" icon={<X />} onClick={() => stopFind(true)} />
    </>;
  }
  function stopFind(restoreFocus = false) {
    setFinding(false);
    setFindText('');
    bridge.dispatch({type: 'stopFind'});
    // Escape returns focus to the page that was being searched.
    if (restoreFocus && (isSurface || native)) bridge.dispatch({type: 'focusPage', id: active.id});
    else if (restoreFocus) address.current?.focus();
  }
  const address = useRef<HTMLInputElement>(null);
  // Inline completion: what the user typed (without the completed rest) and the selection to apply after render.
  const typedAddress = useRef('');
  const completionSelect = useRef<[number, number] | null>(null);
  // The completed text is often the same as before the key (lo|calhost -> loc|alhost): count changes so the selection is still set.
  const [completionTick, setCompletionTick] = useState(0);
  useLayoutEffect(() => {
    const range = completionSelect.current;
    completionSelect.current = null;
    if (range && address.current && address.current.value.length === range[1]) address.current.setSelectionRange(range[0], range[1]);
  }, [editText, completionTick]);
  // Closing Settings or a full page removes whatever had focus: hand it to the toolbar button that opens Settings
  // (or More, which holds it). Not the address bar: Escape there would stop closing the next full page.
  const pageOpen = !!settings || !!fullPage;
  const wasPageOpen = useRef(pageOpen);
  useEffect(() => {
    if (wasPageOpen.current && !pageOpen && (document.activeElement === document.body || !document.activeElement)) {
      document.querySelector<HTMLElement>('.browser-toolbar [aria-label="Settings"], .browser-toolbar .more-button')?.focus();
    }
    wasPageOpen.current = pageOpen;
  }, [pageOpen]);
  // When the chrome view loses focus (page or popover clicked), let go of an
  // untouched address field: Chromium otherwise refocuses it the moment the
  // view is clicked again, and its focus handler closed the popover being
  // opened (Site info) or reopened (toggling it shut) and opened suggestions.
  useEffect(() => {
    if (!native || isSurface) return;
    // Deferred and re-checked: CEF focus moves blur and refocus in one beat.
    const release = () => setTimeout(() => {
      if (!document.hasFocus() && document.activeElement === address.current && !addressTyped.current) address.current?.blur();
    }, 0);
    addEventListener('blur', release);
    return () => removeEventListener('blur', release);
  }, [native, isSurface]);
  const shownUrl = active.pendingUrl ?? (isStartUrl(active.url) ? '' : active.failedUrl ?? active.url);
  const shownUrlRef = useRef(shownUrl);
  shownUrlRef.current = shownUrl;
  // Whether the field already had focus when the pointer went down: a click
  // into a focused field places the caret instead of reselecting everything.
  const focusedAtDown = useRef(false);
  // A tab switch always shows that tab's URL; a URL change on the same tab
  // (redirect, title load) never overwrites what the user is typing.
  useEffect(() => { setEditText(shownUrl); }, [active.id]); // eslint-disable-line react-hooks/exhaustive-deps
  // Only text the user typed is protected from navigation; a focused but
  // untouched field still follows the page URL.
  const addressTyped = useRef(false);
  useEffect(() => { if (document.activeElement !== address.current || !addressTyped.current) setEditText(shownUrl); }, [shownUrl]);
  const lastOmniRect = useRef('');
  function captureOmniRect() {
    const rect = address.current?.closest('.address-field')?.getBoundingClientRect();
    if (!rect) return;
    const next = {left: rect.left, width: rect.width, top: rect.bottom + 12};
    const key = `${Math.round(next.left)}:${Math.round(next.width)}:${Math.round(next.top)}`;
    if (key === lastOmniRect.current) return; // unchanged: skip dispatch + setState churn
    lastOmniRect.current = key;
    setOmniRect(next);
    if (native) bridge.dispatch({type: 'popoverPlace', x: Math.round(rect.left), width: Math.round(rect.width), y: Math.round(rect.bottom + 6 * UI_SCALE)});
  }
  // Start/blank tabs leave the omnibox empty and ready for typing.
  // The popover-surface instance must never do this: its omnibox is hidden,
  // and focusing it steals host focus from the chrome view (typing stops
  // when the suggestions popover is created).
  const focusedByStart = useRef(false);
  const typedAhead = useRef(0); // the tab whose first letters came before the focus: selecting would lose them
  const early = useRef(''); // letters the shell handed on before this page knew of the new tab
  const earlyCount = useRef(0);
  const typeEarly = useRef(() => {});
  typeEarly.current = () => {
    if (!early.current || !isStartUrl(active.url) || !address.current) return;
    const field = address.current;
    if (document.activeElement !== field) field.focus();
    if (typedAhead.current !== active.id) { typedAhead.current = active.id; earlyCount.current = 0; }
    // They were typed before anything that reached the field directly, but can arrive after it.
    const typed = field.value.slice(0, field.selectionStart ?? undefined), at = earlyCount.current;
    earlyCount.current += early.current.length;
    field.select();
    document.execCommand('insertText', false, typed.slice(0, at) + early.current + typed.slice(at)); // as if typed: suggestions follow
    early.current = '';
  };
  useEffect(() => {
    if (isSurface) return;
    const typed = (event: Event) => { early.current += (event as CustomEvent<string>).detail; typeEarly.current(); };
    addEventListener('browsella-typed', typed);
    return () => removeEventListener('browsella-typed', typed);
  }, [isSurface]);
  useEffect(() => {
    if (isSurface || (native && !active.id)) return; // the real tabs are still on their way
    if (!isStartUrl(active.url)) {
      // Started with a web address: the start page before it focused the address bar, and suggestions would open.
      if (focusedByStart.current && !addressTyped.current) {
        if (document.activeElement === address.current) address.current?.blur();
        // The page is what Browsella started on: it gets the keyboard.
        if (native) bridge.dispatch({type: 'focusPage', id: active.id});
      }
      focusedByStart.current = false;
      return;
    }
    // The new tab's view takes the keyboard, even from a toolbar that had it, and
    // asking for it back does nothing until that view is on screen: check and retry.
    let timer = 0;
    const claim = (tries: number) => {
      if (!native || document.activeElement !== address.current) return;
      if (!document.hasFocus()) bridge.dispatch({type: 'chromeFocus', owned: false}); // the shell acts on a change
      bridge.dispatch({type: 'chromeFocus', owned: true});
      if (tries) timer = window.setTimeout(() => { if (!document.hasFocus()) claim(tries - 1); }, 60);
    };
    const frame = requestAnimationFrame(() => { focusedByStart.current = true; address.current?.focus(); if (typedAhead.current !== active.id) address.current?.select(); typeEarly.current(); claim(10); });
    return () => { cancelAnimationFrame(frame); window.clearTimeout(timer); };
  }, [active.id, active.url]);
  const permission = browser.permission;
  // A permission card hangs from the site icon: tell the shell where the address field is, and again on resize.
  useEffect(() => {
    if (!native || isSurface || !permission?.card) return;
    const place = () => { lastOmniRect.current = ''; captureOmniRect(); };
    place();
    addEventListener('resize', place);
    return () => removeEventListener('resize', place);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [permission?.id, permission?.card]);
  const isSidebar = sidebar || layout === 'sidebar';
  // Shortcut/shell listeners are registered once: read the live value, not a stale closure.
  const isSidebarNow = useRef(isSidebar);
  isSidebarNow.current = isSidebar;
  // Animate sidebar open/close with width keyframes (see sidebarMounted
  // above): open grows from width 0, close collapses to 0 and unmounts on
  // animationend. The opening class is left in place after the open
  // animation ends (its end state is the natural styles; clearing it via
  // a state update caused an end-of-animation flash) and is cleared when
  // closing starts. First sync (app load) skips animation.
  useEffect(() => {
    const first = sidebarFirstSync.current;
    sidebarFirstSync.current = false;
    if (isSidebar) {
      setSidebarMounted(true);
      setSidebarClosing(false);
      if (first) return;
      setSidebarOpening(true);
      return;
    }
    if (sidebarMounted && !first) {
      setSidebarOpening(false);
      setSidebarClosing(true);
      const timer = window.setTimeout(() => { setSidebarMounted(false); setSidebarClosing(false); }, 650);
      return () => window.clearTimeout(timer);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isSidebar]);
  // Tall pages hide the sidebar (display:none). Restoring it would replay
  // the retained open animation and resize-storm the page views, flashing
  // cleared frames. Drop the opening class while a tall page is open so
  // the sidebar simply reappears at full width on return.
  useEffect(() => {
    if (tallPage || zen) setSidebarOpening(false);
  }, [tallPage, zen]);
  const [reader, setReader] = useState(false);
  const lastFindUrl = useRef(active.url);
  useEffect(() => {
    // Not in the card view: its first state reads as a navigation and shut a freshly made Find; the toolbar's copy closes it.
    if (!isSurface && lastFindUrl.current !== active.url) { lastFindUrl.current = active.url; if (finding) stopFind(); }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active.url]);
  const [article, setArticle] = useState<Article | null | undefined>(undefined);

  const pinnedExtensions = browser.extensions?.filter(e => e.pinned && (e.enabled || e.dir === browser.extensionInstall?.dir)) ?? [];
  // Downloads joins the shortcut capsule during a transfer and stays until
  // the user opens Downloads (spec: acknowledged by opening it).
  const [downloadsSeen, setDownloadsSeen] = useState(0);
  const downloadsShortcut = showDownloads || (browser.downloads ?? []).some(d => d.state === 'downloading')
    || (browser.downloads?.length ?? 0) > downloadsSeen;
  useEffect(() => { if (showDownloads) setDownloadsSeen(browser.downloads?.length ?? 0); }, [showDownloads, browser.downloads?.length]);
  const isBookmarked = Boolean(!isStartUrl(active.url) && browser.bookmarks?.some(b => b.url === active.url));
  function toggleBookmarkActive() {
    if (isStartUrl(active.url) || !/^https?:\/\//.test(active.url)) return;
    bridge.dispatch({type: 'toggleBookmark', url: active.url, title: active.title});
  }

  useEffect(() => {
    const actions: Record<ShortcutAction, () => void> = {
      search: () => { if (isSurface) return; address.current?.focus(); address.current?.select(); },
      newTab,
      newTabAt,
      closeTab: closeActive,
      closeLeft,
      reopenTab: () => navigate(() => bridge.dispatch({type: 'reopenClosedTab'})),
      cycleNext: () => cycleTabs('next'),
      cyclePrev: () => cycleTabs('prev'),
      reload,
      history: () => openFullPage('history'),
      downloads: () => openFullPage('downloads'),
      bookmarks: () => openFullPage('bookmarks'),
      sidebar: toggleSidebar,
      find: () => { if (isSurface) return; !native && finding && !settings ? stopFind() : showFind(); },
      reader: () => {
        if (native) bridge.dispatch({type: 'openReader'});
        else setReader(value => !value);
      },
      zen: () => { setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setZen(value => { const next = !value; localStorage.setItem('zen', String(next)); return next; }); },
      bookmark: toggleBookmarkActive,
      print: () => bridge.dispatch({type: 'print'}),
    };
    const shortcuts = (event: KeyboardEvent) => {
      if (capturing) return;
      // Typed before the new tab's address bar has the focus: the letter goes there all the same.
      if (native && !isSurface && isStartUrl(active.url) && !tallPage && document.activeElement === document.body
        && event.key.length === 1 && event.key !== ' ' && !event.ctrlKey && !event.altKey && !event.metaKey) {
        if (typedAhead.current !== active.id) { typedAhead.current = active.id; earlyCount.current = 0; }
        address.current?.focus();
        return;
      }
      if (event.key === 'Escape') {
        // One layer per press, topmost first; layer-local handlers also
        // stopPropagation when they consume Escape.
        if (surfaceAsk) bridge.dispatch({type: 'answer', id: Number(surfaceAsk.split(':')[1]), ok: false, text: '', item: 0});
        else if (tabMenuId !== null) { setTabMenuId(null); setTabMenuPos(null); }
        else if (showSuggestions) setShowSuggestions(false);
        else if (showMore) setShowMore(false);
        else if (showExtensions) setShowExtensions(false);
        else if (showDownloads) setShowDownloads(false);
        else if (showBookmarks) setShowBookmarks(false);
        else if (showHistory) setShowHistory(false);
        else if (showSiteInfo) setShowSiteInfo(false);
        else if (finding) stopFind();
        else if (confirming) setConfirming(null);
        else if (fullPage) setFullPage(null);
        else if (settings) setSettings(false);
        return;
      }
      const definition = SHORTCUTS.find(def =>
        (!def.nativeOnly || native) && matchesBinding(bindings[def.id], event));
      if (!definition) return;
      if (definition.id === 'reader' && !browser.readable) return;
      if (event.repeat && (definition.id === 'reader' || definition.id === 'zen')) return;
      event.preventDefault();
      actions[definition.id]();
    };
    // Settings and full pages lie over the tab: going somewhere in it, from any view, takes them away.
    const navigated = () => { if (settings) setSettingsOpen(false); setFullPage(null); };
    addEventListener('browsella-navigated', navigated);
    // The popover view asks the header view to open panels it does not own.
    const openSettings = () => setSettingsOpen(true);
    const openSettingsExtensions = () => {
      setSettingsOpen(true);
      window.setTimeout(() => {
        scrollToSettings('Extensions');
      }, 80);
    };
    const openSettingsShortcuts = () => {
      setSettingsOpen(true);
      window.setTimeout(() => {
        scrollToSettings('Shortcuts');
      }, 80);
    };
    // Install progress/results reach the UI through browser.extensionInstall
    // state (the shell only ever sends extension-progress; the old
    // extension-installed/-failed events were never sent and are removed).
    const installProgress = () => {
      bridge.dispatch({type: 'state'});
    };
    // Overlay-card clicks come back through the shell: run the header's
    // own suggestion closure for that index.
    const suggestionRun = (event: Event) => {
      const index = (event as CustomEvent<number>).detail;
      suggestionsRef.current[index]?.run();
    };
    const focusSearch = () => { address.current?.focus(); address.current?.select(); };
    addEventListener('keydown', shortcuts);
    addEventListener('browsella-find', showFind);
    addEventListener('browsella-search', focusSearch);
    addEventListener('browsella-settings', openSettings);
    addEventListener('browsella-settings-extensions', openSettingsExtensions);
    addEventListener('browsella-settings-shortcuts', openSettingsShortcuts);
    // Page-focused shortcut chords arrive from the shell accelerator.
    addEventListener('browsella-history', actions.history);
    addEventListener('browsella-downloads', actions.downloads);
    addEventListener('browsella-bookmarks', actions.bookmarks);
    addEventListener('browsella-sidebar', actions.sidebar);
    addEventListener('browsella-zen', actions.zen);
    addEventListener('browsella-extension-progress', installProgress);
    addEventListener('browsella-suggestion-run', suggestionRun as EventListener);
    return () => {
      removeEventListener('keydown', shortcuts);
      removeEventListener('browsella-navigated', navigated);
      removeEventListener('browsella-find', showFind);
      removeEventListener('browsella-search', focusSearch);
      removeEventListener('browsella-settings', openSettings);
      removeEventListener('browsella-settings-extensions', openSettingsExtensions);
      removeEventListener('browsella-settings-shortcuts', openSettingsShortcuts);
      removeEventListener('browsella-history', actions.history);
      removeEventListener('browsella-downloads', actions.downloads);
      removeEventListener('browsella-bookmarks', actions.bookmarks);
      removeEventListener('browsella-sidebar', actions.sidebar);
      removeEventListener('browsella-zen', actions.zen);
      removeEventListener('browsella-extension-progress', installProgress);
      removeEventListener('browsella-suggestion-run', suggestionRun as EventListener);
    };
  }, [browser.readable, bridge, native, finding, settings, fullPage, showHistory, showBookmarks, showDownloads, showExtensions, showMore, showSiteInfo, showSuggestions, tabMenuId, surfaceAsk, bindings, capturing, confirming, active.id, active.url, active.title]);

  // Capture the next key chord while the Settings shortcut row is armed.
  useEffect(() => {
    if (!capturing) return;
    const capture = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (event.key === 'Escape') {
        setCapturing(null);
        setShortcutError('');
        return;
      }
      const combo = comboFromEvent(event);
      if (!combo) {
        setShortcutError('Use Ctrl or Alt with a letter, number, or Tab.');
        return;
      }
      const taken = SHORTCUTS.find(def => def.id !== capturing && bindings[def.id] === combo);
      if (taken) {
        setShortcutError(`Already used by ${taken.label}.`);
        return;
      }
      applyBindings({...bindings, [capturing]: combo});
      setCapturing(null);
      setShortcutError('');
    };
    addEventListener('keydown', capture, true);
    return () => removeEventListener('keydown', capture, true);
  }, [capturing, bindings]);

  function resetShortcuts() {
    applyBindings(defaultBindings());
    setCapturing(null);
    setShortcutError('');
  }

  useEffect(() => {
    if (!reader || !browser.readable) return;
    let stale = false;
    Promise.all([bridge.articleSource(), import('./reader')]).then(([source, module]) => {
      if (!stale) setArticle(source ? module.extractArticle(source) : null);
    }).catch(() => { if (!stale) setArticle(null); });
    return () => { stale = true; };
  }, [bridge, browser.readable, reader, active]);

  function navigate(action: () => void) {
    setReader(false);
    setArticle(undefined);
    if (finding) stopFind();
    action();
  }

  // Only the workspace on screen; `browser.tabs` keeps every tab.
  const spaces = browser.workspaces ?? [];
  const space = browser.workspace ?? 0;
  const spaceList = [{id: 0, name: 'Main'}, ...spaces];
  const spaceName = spaceList.find(w => w.id === space)?.name ?? 'Main';
  // One click goes to the next workspace; More → Workspaces has the list.
  const spaceChip = spaces.length > 0 && !browser.appName && <button type="button" className="workspace-chip"
    aria-label={`Workspace: ${spaceName}. Switch to the next one`}
    onClick={() => { setTabMenuId(null); const next = spaceList[(spaceList.findIndex(w => w.id === space) + 1) % spaceList.length].id; navigate(() => bridge.dispatch({type: 'switchWorkspace', id: next})); }}>
    <Layers size={14} aria-hidden="true" /><span>{spaceName}</span>
  </button>;
  const orderedTabs = browser.tabs.filter(tab => (tab.workspace ?? 0) === space).sort((a, b) => (b.pinned ? 1 : 0) - (a.pinned ? 1 : 0));
  const appMode = !!browser.appName;
  const appTitle = browser.appName ?? undefined;
  const activeOrigin = (() => { try { return new URL(active.url).origin; } catch { return ''; } })();
  // Same rule as the shell: the page is inside the app's scope (or, for
  // records without one, the start URL's folder).
  const appInstalled = !!activeOrigin && (browser.webApps ?? []).some(a => {
    try {
      const scope = new URL(a.scope || new URL('.', a.url).href);
      const page = new URL(active.url);
      return page.origin === scope.origin && page.pathname.startsWith(scope.pathname);
    } catch { return false; }
  });

  function showPreview(tab: Tab | null, rect: DOMRect | undefined, inSidebar: boolean) {
    clearTimeout(previewTimer.current);
    if (!tab || !rect || tabMenuId !== null) { setPreview(null); return; }
    const at = {id: tab.id, x: Math.round(inSidebar ? (sidebarRight ? rect.left - 288 * UI_SCALE : rect.right + 8 * UI_SCALE) : Math.max(8, Math.min(rect.left, window.innerWidth - 300 * UI_SCALE))),
      y: Math.round(inSidebar ? rect.top : rect.bottom + 6 * UI_SCALE)};
    // Moving along the strip swaps the open card at once; the first one waits.
    if (previewRef.current) setPreview(at);
    else previewTimer.current = window.setTimeout(() => setPreview(at), PREVIEW_DELAY_MS);
  }
  function openTabMenu(tab: Tab, rect: DOMRect, inSidebar: boolean) {
    showPreview(null, undefined, inSidebar);
    if (tabMenuId === tab.id) { setTabMenuId(null); setTabMenuPos(null); return; }
    setTabMenuPos({x: inSidebar ? (sidebarRight ? rect.left - 212 * UI_SCALE : rect.right + 6 * UI_SCALE) : Math.max(8, Math.min(rect.left, Math.max(8, window.innerWidth - 206 * UI_SCALE))), y: inSidebar ? rect.top : rect.bottom + 6 * UI_SCALE});
    setTabMenuId(tab.id);
    setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowSiteInfo(false);
  }
  const tabs = (inSidebar = false) => <TabStrip inSidebar={inSidebar} tabs={orderedTabs} allTabs={browser.tabs} groups={browser.groups} activeId={active.id}
    splitId={browser.splitId} native={native} bridge={bridge} navigate={navigate} openLink={openLink} pinTab={pinTab}
    onMenu={(tab, rect) => openTabMenu(tab, rect, inSidebar)} closeMenu={() => setTabMenuId(null)}
    onPreview={(tab, rect) => showPreview(tab, rect, inSidebar)} />;

  function setSettingsOpen(open: boolean) {
    setSettings(open);
    if (open) {
      setFullPage(null);
      if (finding) stopFind();
      setSettingsNav(native ? 'Default Browser' : 'Appearance');
      searchSettings('');
    }
    if (!open) setShowHistory(false);
  }
  // Settings search: hide rows (and then sections) whose text does not match.
  useEffect(() => {
    const root = document.querySelector('.settings-content');
    if (!settings || !root) return;
    const terms = settingsQuery.trim().toLowerCase().split(/\s+/);
    const visible = new Set<string>();
    let any = false;
    root.querySelectorAll<HTMLElement>(':scope > .settings-section').forEach(section => {
      const head = `${section.getAttribute('aria-label') ?? ''} ${section.querySelector('h2')?.textContent ?? ''}`.toLowerCase();
      const whole = terms.every(term => head.includes(term));
      let hit = false;
      section.querySelectorAll<HTMLElement>(':scope > *:not(h2)').forEach(row => {
        const text = `${head} ${row.dataset.search ?? ''} ${row.getAttribute('aria-label') ?? ''} ${row.textContent ?? ''} ${[...row.querySelectorAll('[aria-label]')].map(e => e.getAttribute('aria-label')).join(' ')}`.toLowerCase();
        const show = whole || terms.every(term => text.includes(term));
        row.hidden = !show; hit ||= show;
      });
      section.hidden = !(whole || hit); any ||= !section.hidden;
      if (!section.hidden) visible.add(section.getAttribute('aria-label') ?? '');
    });
    document.querySelectorAll<HTMLButtonElement>('.settings-nav button').forEach(button => {
      button.hidden = !visible.has(button.textContent ?? '');
    });
    if (any && !visible.has(settingsNav)) setSettingsNav([...visible][0]);
    setSettingsEmpty(!any);
  });
  // Opening a new tab (or switching tabs) leaves Settings behind: it is a
  // full-page view over the previous tab, so a tab change closes it. This
  // also covers tabs the shell creates (popups routed to a tab).
  useEffect(() => {
    if (settings) setSettingsOpen(false);
    setFullPage(null);
    // Setup too, but not for the first tab arriving at start-up.
    if (setupTab.current > 0 && setupTab.current !== active.id) setSetupOpen(false);
    setupTab.current = active.id;
    if (!isSurface) { setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowSiteInfo(false); }
  }, [active.id]);
  // A full page or Settings replaces the view under the omnibox: drop open
  // suggestions on every path that opens one (menu, shortcut, shell).
  useEffect(() => { if (fullPage || settings) setOmniOpen(false); }, [fullPage, settings]);
  function openFullPage(page: 'history' | 'downloads' | 'bookmarks' | 'extensions' | 'performance') {
    // From the popover surface the page belongs to the chrome view: ask the
    // shell to close the popover and signal the chrome view instead.
    if (isSurface) { bridge.dispatch({type: 'openPage', page}); return; }
    setSettings(false);
    setShowHistory(false); setShowDownloads(false); setShowBookmarks(false);
    setShowExtensions(false); setShowMore(false);
    setFullPage(page);
  }
  function closeTabMenu(returnFocus = false) {
    const id = tabMenuId;
    setTabMenuId(null);
    setTabMenuPos(null);
    if (returnFocus && id !== null) {
      document.querySelector<HTMLElement>(`[data-tab-id="${id}"]`)?.focus();
    }
  }
  useEffect(() => {
    if (!importSource && browser.importSources?.length) setImportSource(browser.importSources[0].id);
  }, [browser.importSources, importSource]);

  // The shell signals full-page requests dispatched from the popover surface (tests send them too).
  useEffect(() => {
    if (isSurface) return;
    const kinds = ['history', 'downloads', 'bookmarks', 'extensions', 'performance'] as const;
    const handlers = kinds.map(kind => {
      const handler = () => openFullPage(kind);
      window.addEventListener(`browsella-open-${kind}`, handler);
      return [kind, handler] as const;
    });
    return () => handlers.forEach(([kind, handler]) => window.removeEventListener(`browsella-open-${kind}`, handler));
    // openFullPage only uses stable setters/dispatch; subscribe once.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [native, isSurface]);

  // Tab menu: focus its first item on open, close on outside click.
  useEffect(() => {
    if (tabMenuId === null) return;
    const menu = document.querySelector<HTMLElement>('.tab-menu');
    menu?.querySelector('button')?.focus();
    if (menu) {
      // Flip/clamp against the actually measured menu size so a tab near an
      // edge (or a sidebar tab) never opens the menu off-screen.
      const r = menu.getBoundingClientRect();
      // r is zoomed (UI_SCALE); offset sizes are CSS px.
      const w = menu.offsetWidth * UI_SCALE, h = menu.offsetHeight * UI_SCALE;
      const nx = Math.max(8, Math.min(r.left, window.innerWidth - 8 - w));
      const ny = r.top + h > window.innerHeight - 8 ? Math.max(8, r.top - h - 34 * UI_SCALE) : r.top;
      if (nx !== r.left || ny !== r.top) setTabMenuPos({x: nx, y: ny});
    }
    const onPointer = (event: PointerEvent) => {
      if (event.button !== 0) return;
      if (!menu?.contains(event.target as Node)) { setTabMenuId(null); setTabMenuPos(null); }
    };
    const onClose = () => { setTabMenuId(null); setTabMenuPos(null); };
    document.addEventListener('pointerdown', onPointer, true);
    document.addEventListener('browsella-close-tab-menu', onClose);
    if (native && !isSurface) bridge.dispatch({type: 'tabMenu', open: true});
    return () => {
      document.removeEventListener('pointerdown', onPointer, true);
      document.removeEventListener('browsella-close-tab-menu', onClose);
      if (native && !isSurface) bridge.dispatch({type: 'tabMenu', open: false});
    };
  }, [tabMenuId, native, isSurface, bridge]);
  // Keep the active tab in view in an overflowing strip or sidebar.
  useEffect(() => {
    document.querySelectorAll<HTMLElement>('nav.tabs .tab[data-selected="true"]')
      .forEach(tab => tab.scrollIntoView({block: 'nearest', inline: 'nearest'}));
    // The sidebar may be sliding open from nothing: only its list scrolls, and only down.
    document.querySelectorAll('.sidebar, .sidebar nav.tabs').forEach(node => { node.scrollLeft = 0; });
  }, [active.id, browser.tabs.length, windowSize.width, sidebarMounted, sidebarRail]);
  // Surface cards other than suggestions take focus: their first control gets it.
  useEffect(() => {
    if (!isSurface || !popoverKind || popoverKind === 'suggestions' || popoverKind.startsWith('ask:')) return;
    // Focusing a button takes the keyboard from the page. The shell hands it to
    // cards the user opened; one that opened by itself (a download) waits for a click.
    const first = () => autoFocus(document.querySelector<HTMLElement>('.chrome-popover :is(button, input, select, a[href]):not([disabled])'));
    const frame = requestAnimationFrame(() => { if (popoverKind !== 'downloads' || document.hasFocus()) first(); });
    if (popoverKind === 'downloads') addEventListener('focus', first, {once: true});
    return () => { cancelAnimationFrame(frame); removeEventListener('focus', first); };
  }, [isSurface, popoverKind]);
  // More menu: focus its first item on open (its Glass also carries the
  // ArrowUp/Down cycling handler, mirroring the tab menu).
  useEffect(() => {
    if (!showMore) return;
    autoFocus(document.querySelector<HTMLElement>('.more-popover button'));
  }, [showMore]);

  function setSidebarTabs(next: boolean) {
    setSidebar(next);
    localStorage.setItem('sidebar-tabs', String(next));
    if (!next) setLayout(current => {
      if (current !== 'sidebar') return current;
      localStorage.setItem('layout', 'compact');
      return 'compact';
    });
  }

  function addCustomEngine(label: string, url: string) {
    const cleanLabel = label.trim();
    const cleanUrl = url.trim();
    if (!cleanLabel) { setEngineError('Enter a name for the search engine.'); return false; }
    if (!isValidEngineUrl(cleanUrl)) { setEngineError('URL must be http(s) and include %s.'); return false; }
    const baseId = cleanLabel.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'custom';
    let id = baseId;
    let n = 2;
    while (allEngines(customEngines).some(e => e.id === id)) { id = `${baseId}-${n++}`; }
    const next = [...customEngines, { id, label: cleanLabel, url: cleanUrl }];
    setCustomEngines(next);
    saveCustomEngines(next);
    setEngineError('');
    return true;
  }

  function removeCustomEngine(id: string) {
    const next = customEngines.filter(e => e.id !== id);
    setCustomEngines(next);
    saveCustomEngines(next);
    if (engine === id) {
      setEngine(DEFAULT_ENGINE);
      localStorage.setItem('search-engine', DEFAULT_ENGINE);
    }
  }

  // The popover-surface instance has no omnibox of its own: it renders the
  // dropdown from the shell-relayed omni state instead.
  const omniQ = isSurface ? (browser.omni?.query ?? '') : omniQuery;
  const omniIsOpen = isSurface ? (browser.omni?.open ?? false) : omniOpen;
  const omniIdx = isSurface ? (browser.omni?.index ?? -1) : omniIndex;
  const trimmedOmni = omniQ.trim().toLowerCase();
  const visitedSites = (): Visited[] => [
    ...(browser.history ?? []).map(v => ({url: v.url, weight: 1 + Math.min(v.count ?? 0, 40)})),
    ...(browser.bookmarks ?? []).map(b => ({url: b.url, weight: 5})),
    ...browser.tabs.map(t => ({url: t.url, weight: 3})),
  ];
  const suggestions = (() => {
    if (!omniIsOpen || !trimmedOmni) return [];
    const items: { key: string; kind: 'bang' | 'tab' | 'bookmark' | 'history' | 'search'; label: string; detail: string; title?: string; run: () => void }[] = [];
    // "@tabs" (Chrome's keyword) lists every open tab, filtered by what follows it.
    if ('@tabs'.startsWith(trimmedOmni.toLowerCase()) && trimmedOmni.length < 5) {
      items.push({ key: 'scope:tabs', kind: 'bang', label: '@tabs', detail: 'Search open tabs',
        run: () => { addressTyped.current = true; setEditText('@tabs '); setOmniQuery('@tabs '); setOmniIndex(-1); address.current?.focus(); } });
      return items;
    }
    const tabScope = /^@tabs(\s|$)/i.exec(trimmedOmni);
    if (tabScope) {
      const q = trimmedOmni.slice(5).trim().toLowerCase();
      for (const tab of browser.tabs.filter(tab => !q || tabLabel(tab).toLowerCase().includes(q) || tab.url.toLowerCase().includes(q)).slice(0, 6))
        items.push({ key: `tab:${tab.id}`, kind: 'tab', label: tabLabel(tab), detail: `${tab.id === active.id ? 'This tab' : 'Switch to tab'} · ${tab.url}`,
          run: () => { setOmniOpen(false); bridge.dispatch({type: 'activate', id: tab.id}); address.current?.blur(); } });
      return items;
    }
    if (trimmedOmni.startsWith('!')) {
      for (const b of BANG_DATA) {
        if (b.trigger.startsWith(trimmedOmni)) {
          items.push({ key: `bang:${b.trigger}`, kind: 'bang', label: b.trigger, detail: `Search ${new URL(b.url).hostname.replace(/^www\./, '')}`,
            run: () => {
              addressTyped.current = true; setEditText(`${b.trigger} `); address.current?.focus();
              setOmniQuery(`${b.trigger} `);
              setOmniOpen(false);
              setOmniIndex(-1);
            } });
        }
      }
      for (const c of customEngines) {
        const trigger = `!${c.id}`;
        if (trigger.startsWith(trimmedOmni)) {
          items.push({ key: `bang:${trigger}`, kind: 'bang', label: `${trigger} (${c.label})`, detail: `Search ${c.label}`,
            run: () => {
              addressTyped.current = true; setEditText(`${trigger} `); address.current?.focus();
              setOmniQuery(`${trigger} `);
              setOmniOpen(false);
              setOmniIndex(-1);
            } });
        }
      }
    }
    // Ranked candidates: match quality, then kind, frequency and recency.
    // Dedupe by URL keeping the best-scoring entry (tab > bookmark > history
    // via the kind bonus). Bang completions above stay in front.
    type SuggestionItem = typeof items[number];
    const q = trimmedOmni.toLowerCase();
    const matchScore = (label: string, url: string): number => {
      const l = label.toLowerCase();
      const u = url.toLowerCase();
      let host = '';
      try { host = new URL(url).hostname.toLowerCase(); } catch { /* ignore */ }
      if (l.startsWith(q)) return 100;
      if (host.startsWith(q)) return 75;
      if (u.startsWith(q)) return 70;
      if (l.includes(q)) return 50;
      if (u.includes(q)) return 30;
      return -1;
    };
    const byUrl = new Map<string, {score: number; item: SuggestionItem}>();
    // One row per URL with the best score, labelled by the strongest kind (an
    // open tab beats a bookmark beats a history entry).
    const kindRank: Partial<Record<SuggestionItem['kind'], number>> = {tab: 3, bookmark: 2, history: 1};
    const consider = (url: string, score: number, item: SuggestionItem) => {
      const cur = byUrl.get(url);
      if (!cur) { byUrl.set(url, {score, item}); return; }
      byUrl.set(url, {score: Math.max(score, cur.score), item: (kindRank[item.kind] ?? 0) > (kindRank[cur.item.kind] ?? 0) ? item : cur.item});
    };
    for (const tab of browser.tabs) {
      if (tab.id === active.id || isStartUrl(tab.url)) continue;
      const label = tabLabel(tab);
      const ms = matchScore(label, tab.url);
      if (ms >= 0) consider(tab.url, ms + 30, { key: `tab:${tab.id}`, kind: 'tab', label, detail: `Switch to tab · ${tab.url}`,
        run: () => { setOmniOpen(false); bridge.dispatch({type: 'activate', id: tab.id}); address.current?.blur(); } });
    }
    for (const bm of browser.bookmarks ?? []) {
      const ms = matchScore(bm.title || bm.url, bm.url);
      if (ms >= 0) consider(bm.url, ms + 20, { key: `bm:${bm.url}`, kind: 'bookmark', label: bm.title || bm.url, detail: `Bookmark · ${bm.url}`,
        run: () => { setOmniOpen(false); navigate(() => bridge.dispatch({type: 'navigate', input: bm.url})); address.current?.blur(); } });
    }
    const nowSec = Date.now() / 1000;
    for (const visit of browser.history ?? []) {
      const title = visit.title ?? '';
      const ms = matchScore(title || visit.url, visit.url);
      if (ms < 0) continue;
      const age = nowSec - (visit.at ?? 0);
      const recency = age < 86400 ? 20 : age < 7 * 86400 ? 10 : age < 30 * 86400 ? 5 : 0;
      const score = ms + Math.min(visit.count ?? 0, 40) + recency;
      consider(visit.url, score, { key: `hist:${visit.url}`, kind: 'history', label: title || visit.url, detail: `History · ${visit.url}`,
        run: () => { setOmniOpen(false); navigate(() => bridge.dispatch({type: 'navigate', input: visit.url})); address.current?.blur(); } });
    }
    const ranked = [...byUrl.values()].sort((a, b) => b.score - a.score).map(entry => entry.item);
    items.push(...ranked);
    // An unknown "!word query" is searched as typed, like any other text.
    if (!trimmedOmni.startsWith('!') || (!items.length && !resolveBang(trimmedOmni, customEngines) && /\s/.test(trimmedOmni))) {
      const query = omniQ.trim();
      const looksUrl = looksLikeUrl(query);
      if (!looksUrl) {
        const engineLabel = allEngines(customEngines).find(e => e.id === engine)?.label ?? 'the selected engine';
        const target = searchUrl(query, engine, customEngines);
        items.unshift({ key: 'search', kind: 'search', label: `Search ${engineLabel} for “${query}”`, detail: target.replace(/^https?:\/\//, '').split('/')[0], title: target,
          run: () => { setOmniOpen(false); navigate(() => bridge.dispatch({type: 'navigate', input: target})); address.current?.blur(); } });
      }
    }
    // The inline completion leads, so Enter opens the site that is filled in.
    const completed = inlineCompletion(omniQ.trim(), visitedSites());
    if (completed) items.unshift({ key: 'complete', kind: 'history', label: completed.replace(/^https?:\/\//i, ''), detail: 'Visited site',
      run: () => { setOmniOpen(false); navigate(() => bridge.dispatch({type: 'navigate', input: completed})); address.current?.blur(); } });
    return items.slice(0, 6);
  })();
  const suggestionsRef = useRef(suggestions);
  suggestionsRef.current = suggestions;

  // Relay omnibox suggestion state to the shell so the popover-surface view
  // renders the dropdown as an overlay card (the page never moves), and
  // adopt the hover index chosen there.
  useEffect(() => {
    if (!native || isSurface) return;
    bridge.dispatch({type: 'omniQuery', query: omniQuery, open: omniOpen, index: omniIndex});
  }, [native, isSurface, bridge, omniQuery, omniOpen, omniIndex]);
  useEffect(() => {
    if (!native || isSurface) return;
    setSuggestionsOpen(omniOpen && suggestions.length > 0 && !zen);
  }, [native, isSurface, omniOpen, suggestions.length, zen]);
  useEffect(() => {
    if (!native || isSurface) return;
    const idx = browser.omni?.index;
    if (typeof idx === 'number' && idx !== omniIndex) setOmniIndex(idx);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [native, isSurface, browser.omni?.index]);


  // Web Store install progress/permissions/failure. Rendered in the
  // extensions popover and in the Extensions settings section alike, so a
  // failure never vanishes by switching surfaces.
  function extensionInstallBox() {
    const job = browser.extensionInstall;
    if (!job) return null;
    const pct = job.totalBytes && job.totalBytes > 0 ? Math.min(100, Math.round(job.receivedBytes * 100 / job.totalBytes)) : null;
    const fmtBytes = (n: number) => n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.round(n / 1024)} KB`;
    const stageLabel = job.stage === 'downloading'
      ? (job.totalBytes ? `Downloading ${fmtBytes(job.receivedBytes)} / ${fmtBytes(job.totalBytes)} (${pct}%)` : `Downloading ${fmtBytes(job.receivedBytes)}…`)
      : job.stage === 'verifying' ? 'Verifying CRX3 signature…'
      : job.stage === 'unpacking' ? 'Unpacking extension…'
      : job.stage === 'permissions' ? 'Review permissions before enabling'
      : job.stage === 'done' ? 'Ready to load after restart'
      : job.stage === 'cancelled' ? 'Cancelled'
      : 'Failed';
    const stagedWidth = job.stage === 'downloading' ? (pct ?? 35) : job.stage === 'verifying' ? 85 : job.stage === 'unpacking' ? 95 : 100;
    if (job.stage === 'downloading' || job.stage === 'verifying' || job.stage === 'unpacking') lastFillRef.current = stagedWidth;
    const fillWidth = job.stage === 'failed' || job.stage === 'cancelled' ? (pct ?? lastFillRef.current) : stagedWidth;
    const ariaNow = job.stage === 'downloading' ? (pct ?? undefined)
      : job.stage === 'failed' || job.stage === 'cancelled' ? Math.round(fillWidth) : stagedWidth;
    return <div className="ext-install-box" role="status" aria-live="polite">
      <div className="ext-install-head">
        <span className="ext-label">
          {job.icon ? <img src={job.icon} alt="" className="ext-icon" /> : <Puzzle size={16} aria-hidden="true" />}
          <strong>{job.name}</strong>
        </span>
        <span className="ext-stage">{stageLabel}</span>
      </div>
      <div className="ext-progress-track" role="progressbar" aria-label={`Installing ${job.name}`} aria-valuemin={0} aria-valuemax={100}
        aria-valuenow={ariaNow}>
        <div className={`ext-progress-fill${job.stage === 'downloading' && pct === null ? ' indeterminate' : ''}${job.stage === 'failed' ? ' failed' : ''}${job.stage === 'cancelled' ? ' cancelled' : ''}`}
          style={{width: `${fillWidth}%`}} />
      </div>
      {job.stage === 'failed' && <p className="ext-stage ext-stage--error">{job.error || 'Unknown error'}</p>}
      {job.stage === 'permissions' && <div className="ext-perms">
        <p className="settings-note">Requested permissions:</p>
        {job.permissions.length > 0
          ? <ul className="ext-perm-list">{job.permissions.map(p => <li key={p}>{p}</li>)}</ul>
          : <p className="settings-note">No special permissions requested.</p>}
      </div>}
      <div className="actions">
        {job.stage === 'downloading' &&
          <Button size="sm" onClick={() => bridge.dispatch({type: 'cancelExtensionInstall'})}>Cancel</Button>}
        {(job.stage === 'failed' || job.stage === 'cancelled') && <>
          <Button size="sm" onClick={() => bridge.dispatch({type: 'dismissExtensionInstall'})}>Dismiss</Button>
          <Button size="sm" variant="filled" onClick={() => bridge.dispatch({type: 'installWebStoreExtension', id: job.id})}>Retry</Button>
        </>}
        {job.stage === 'permissions' && job.dir && <>
          <Button size="sm" {...confirmAction('install-cancel-perm', 'Cancel', () => {
            bridge.dispatch({type: 'removeExtension', dir: job.dir!});
            bridge.dispatch({type: 'dismissExtensionInstall'});
          }, 'Delete extension files?')} />
          <Button size="sm" onClick={() => bridge.dispatch({type: 'approveExtensionInstall', dir: job.dir!})}>Enable on next launch</Button>
          <Button size="sm" variant="filled"
            onClick={() => bridge.dispatch({type: 'approveExtensionInstall', dir: job.dir!, restart: true})}>Enable and restart</Button>
        </>}
        {job.stage === 'done' && <>
          <Button size="sm" onClick={() => bridge.dispatch({type: 'dismissExtensionInstall'})}>Later</Button>
          <Button size="sm" variant="filled" onClick={() => bridge.dispatch({type: 'restart'})}>Restart Browsella</Button>
        </>}
      </div>
    </div>;
  }

  function extensionsSection(withHeading = true) {
    return <section className="settings-section" aria-label="Extensions">
        {extensionInstallBox()}
        {withHeading && <div className="extensions-head">
          <h2>Extensions</h2>
          <div className="actions">
            {browser.extensionsDir && <Button size="sm" onClick={() => bridge.dispatch({type: 'openExtensionsDir'})}>Show extensions folder</Button>}
            <Button size="sm" onClick={() => {
              navigate(() => {
                bridge.dispatch({type: 'newTabAt'});
                bridge.dispatch({type: 'navigate', input: 'https://chromewebstore.google.com/'});
              });
              setSettingsOpen(false);
            }}>Chrome Web Store</Button>
          </div>
        </div>}
        <form className="setting-form" onSubmit={event => {
          event.preventDefault();
          const input = (event.currentTarget as HTMLFormElement).querySelector('input')!;
          const dir = input.value.trim();
          if (!dir) return;
          if (!dir.startsWith('/')) { setExtPathError('Use an absolute path to the extension folder.'); return; }
          setExtPathError('');
          // Keep the typed path: if the folder is not accepted it stays put
          // instead of silently vanishing (the shell only accepts absolute
          // paths to folders containing manifest.json).
          bridge.dispatch({type: 'addExtension', dir});
        }}>
          <input className="dir-input" aria-label="Unpacked MV3 extension directory" placeholder="/absolute/path/to/unpacked-extension" maxLength={512} />
          <Button size="sm" type="submit">Install unpacked</Button>
        </form>
        {extPathError && <p className="settings-note settings-error" role="alert">{extPathError}</p>}
        <p className="settings-note">Use an absolute path to a folder containing manifest.json; accepted extensions appear in the list below.</p>
        {browser.needsRestart && browser.extensionInstall?.stage !== 'done' && <div className="ext-restart-banner" role="status">
          <span>Restart Browsella to apply extension changes.</span>
          <Button size="sm" onClick={() => bridge.dispatch({type: 'restart'})}>Restart Browsella</Button>
        </div>}
        {browser.extensions && browser.extensions.length > 0 ? <ul className="custom-engines">
          {browser.extensions.map(ext => <li key={ext.dir} className={ext.enabled ? undefined : 'ext-disabled'}>
            <span className="ext-label" title={`${ext.name}${ext.version ? ` v${ext.version}` : ''} — ${ext.dir}`}>
              {ext.icon ? <img src={ext.icon} alt="" className="ext-icon" onError={event => { event.currentTarget.style.display = 'none'; }} /> : <Puzzle size={16} className="ext-icon" aria-hidden="true" />}
              <span>{ext.name}{ext.version ? ` v${ext.version}` : ''}</span>
            </span>
            <div className="actions">
              {ext.enabled && !ext.loaded && <span>Loads after restart</span>}
              {ext.enabled && ext.loaded && ext.popup && <Button size="sm" onClick={() => {
                setFullPage(null);
                setSettingsOpen(false);
                bridge.dispatch({type: 'openExtensionPopup', dir: ext.dir});
              }}>Open</Button>}
              {ext.options && ext.enabled && ext.loaded &&
                <Button size="sm" onClick={() => { bridge.dispatch({type: 'openExtensionOptions', dir: ext.dir}); setFullPage(null); setSettingsOpen(false); }}>Options</Button>}
              {ext.unapproved
                ? <span className="ext-unapproved" title="This install still needs its permissions review. Remove it and reinstall from the Web Store to enable it.">Needs permission review</span>
                : <Button size="sm" aria-label={`${ext.enabled ? 'Disable' : 'Enable'} ${ext.name}`}
                    onClick={() => bridge.dispatch({type: 'setExtensionEnabled', dir: ext.dir, enabled: !ext.enabled})}>
                    {ext.enabled ? 'Disable' : 'Enable'}
                  </Button>}
              <Button size="sm" aria-label={`${ext.pinned ? 'Unpin' : 'Pin'} ${ext.name}`}
                onClick={() => bridge.dispatch({type: 'pinExtension', dir: ext.dir, pinned: !ext.pinned})}>
                {ext.pinned ? 'Unpin' : 'Pin'}
              </Button>
              <Button size="sm" aria-label={`Remove ${ext.name}`}
                {...confirmAction(`remove-ext-${ext.dir}`, 'Remove', () => bridge.dispatch({type: 'removeExtension', dir: ext.dir}), 'Delete files?')} />
            </div>
          </li>)}
        </ul> : <p className="page-empty">No extensions installed yet. Browse the Chrome Web Store above, or paste an unpacked extension path.</p>}
        <p className="settings-note ext-storage-note">Extensions are stored in <code>{browser.extensionsDir ?? 'profile/extensions'}</code> and loaded on launch.</p>
      </section>
  }

  // The scroll a nav click causes must not re-pick the section (near the end
  // the clicked one may never reach the top line).
  const settingsNavClickAt = useRef(0);
  function scrollToSettings(label: string) {
    settingsNavClickAt.current = performance.now();
    const viewport = settingsScroll.current;
    const section = viewport?.querySelector<HTMLElement>(`.settings-content > section[aria-label="${label}"]:not([hidden])`);
    if (!viewport || !section) return;
    // Rects are zoomed (UI_SCALE), scrollTop is in CSS px.
    const align = () => { viewport.scrollTop += (section.getBoundingClientRect().top - viewport.getBoundingClientRect().top) / UI_SCALE - 12; };
    align();
    // Sections above it are drawn at their real height only after the jump (content-visibility) and move it:
    // follow it while they settle, unless the user scrolls first.
    const sizes = new ResizeObserver(align);
    viewport.querySelectorAll('.settings-content > section').forEach(each => sizes.observe(each));
    const stop = () => { sizes.disconnect(); viewport.removeEventListener('wheel', stop); viewport.removeEventListener('pointerdown', stop); };
    viewport.addEventListener('wheel', stop, {passive: true}); viewport.addEventListener('pointerdown', stop);
    setTimeout(stop, 800);
    setSettingsNav(label);
  }

  function settingsContent() {
    return <>
      {native && <DefaultBrowserSetting />}
      <section className="settings-section" aria-label="Appearance">
        <h2>Appearance</h2>
        <AppearancePanel appearance={appearance} onChange={setAppearance} />
      </section>
      <section className="settings-section" aria-label="Liquid Glass">
        <h2>Liquid Glass</h2>
        <GlassPanel appearance={appearance} onChange={setAppearance} reduced={reduced} />
      </section>
      <section className="settings-section" aria-label="Backgrounds">
        <h2>Backgrounds</h2>
        <BackgroundPanel background={background} custom={customBackground}
          onChange={setBackground} onCustom={setCustomBackground} />
      </section>
      <section className="settings-section" aria-label="Themes">
        <h2>Themes</h2>
        <ThemePanel theme={theme} accent={appearance.accent}
          onTheme={setTheme} onAccent={accent => setAppearance(value => ({...value, accent}))} />
      </section>
      {native && <section className="settings-section" aria-label="Start Page">
        <h2>Start Page</h2>
        <p className="settings-note">Pinned shortcuts come first on the start page, followed by sites you visit often.</p>
        <form className="setting-form" onSubmit={event => {
          event.preventDefault();
          const form = event.currentTarget;
          const input = form.elements.namedItem('shortcutUrl') as HTMLInputElement;
          const value = input.value.trim();
          if (!value) { setStartShortcutError(''); return; }
          let parsed: URL | null = null;
          // A bare domain gets https://, as in the address bar.
          try { parsed = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(value) ? value : `https://${value}`); } catch { parsed = null; }
          if (!parsed || (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') || !parsed.hostname.includes('.') && parsed.hostname !== 'localhost') { setStartShortcutError('Enter a website address, e.g. example.com'); return; }
          if ((browser.startShortcuts ?? []).some(s => s.url === parsed.href)) { setStartShortcutError('That shortcut is already pinned.'); return; }
          if ((browser.startShortcuts ?? []).length >= 12) { setStartShortcutError('Start page shortcuts are limited to 12.'); return; }
          setStartShortcutError('');
          bridge.dispatch({type: 'setStartShortcuts',
            shortcuts: [...(browser.startShortcuts ?? []), {url: parsed.href, title: ''}]});
          input.value = '';
        }}>
          <input name="shortcutUrl" className="dir-input" aria-label="Shortcut URL"
            placeholder="example.com" maxLength={512} />
          <Button size="sm" type="submit">Add shortcut</Button>
        </form>
        {startShortcutError && <p className="settings-note settings-error" role="alert">{startShortcutError}</p>}
        {(browser.startShortcuts ?? []).length > 0
          ? <ul className="start-shortcut-list">
              {(browser.startShortcuts ?? []).map(item => <li key={item.url}>
                <span className="start-shortcut-main">
                  <span className="page-row-title">{item.title || item.url}</span>
                  <span className="page-row-url">{item.url}</span>
                </span>
                <Button size="sm" onClick={() => bridge.dispatch({type: 'setStartShortcuts',
                  shortcuts: (browser.startShortcuts ?? []).filter(other => other.url !== item.url)})}>Remove</Button>
              </li>)}
            </ul>
          : <p className="settings-note">No pinned shortcuts yet.</p>}
      </section>}
      <section className="settings-section" aria-label="Search">
        <h2>Search</h2>
        <div className="setting"><span>Default search engine</span>
          <GlassSelect label="Default search engine" value={engine}
            onChange={id => { setEngine(id); localStorage.setItem('search-engine', id); }}
            options={allEngines(customEngines).map(e => ({value: e.id, label: e.label}))} />
        </div>
        <form className="setting-form custom-engine-form" onSubmit={event => {
          event.preventDefault();
          const form = event.currentTarget;
          const labelInput = form.elements.namedItem('engineLabel') as HTMLInputElement;
          const urlInput = form.elements.namedItem('engineUrl') as HTMLInputElement;
          if (addCustomEngine(labelInput.value, urlInput.value)) {
            labelInput.value = '';
            urlInput.value = '';
          }
        }}>
          <input name="engineLabel" className="dir-input" aria-label="Custom engine name" placeholder="Name (e.g. Kagi)" maxLength={40} />
          <input name="engineUrl" className="dir-input" aria-label="Custom engine URL" placeholder="https://example.com/search?q=%s" maxLength={512} />
          <Button size="sm" type="submit">Add engine</Button>
        </form>
        {engineError && <p className="settings-note settings-error" role="alert">{engineError}</p>}
        {customEngines.length > 0 && <ul className="custom-engines">
          {customEngines.map(item => <li key={item.id}>
            <span>{item.label} (<code>!{item.id}</code>)</span>
            <Button size="sm" aria-label={`Remove engine ${item.label}`} onClick={() => { removeCustomEngine(item.id); document.querySelector<HTMLInputElement>('input[name="engineLabel"]')?.focus(); }}>Remove</Button>
          </li>)}
        </ul>}
        <p className="settings-note">Address bar: a URL loads it directly; anything else searches with the selected engine. Suggestions use only local tabs, bookmarks, and history. Bangs: !google, !bing, !duck, !yahoo, !wikipedia.</p>
      </section>
      {native && <section className="settings-section" aria-label="Import">
        <h2>Import from another browser</h2>
        {browser.importSources?.length ? <>
          <div className="setting"><span id="import-source">Browser profile</span>
            <GlassSelect labelledBy="import-source" value={importSource} onChange={setImportSource}
              options={browser.importSources.map(source => ({value: source.id, label: source.label}))} /></div>
          <div className="setting"><span>Bookmarks, history, cookies and passwords</span>
            <Button size="sm" disabled={!importSource || importing}
              onClick={() => { setImporting(true); bridge.dispatch({type: 'importFromBrowser', source: importSource}); }}>{importing ? 'Importing…' : 'Import'}</Button></div>
          <p className="settings-note">Passwords are decrypted with the source browser's own keyring entry (or its Linux fallback) and stored in this profile only. On a site with a saved login, the key in the address bar fills it in.</p>
        </> : <p className="settings-note">No Chromium or Firefox profiles found on this system.</p>}
        {browser.importResult && <p className="settings-note import-result" role="status">{browser.importResult}</p>}
      </section>}
      <section className="settings-section" aria-label="Tabs & Sidebar">
        <h2>Tabs &amp; Sidebar</h2>
        <div className="setting"><span>Layout</span>
          <GlassSelect<Layout> label="Layout" value={layout} options={layouts.map(value => ({value, label: value[0].toUpperCase() + value.slice(1)}))} onChange={next => {
            setLayout(next);
            setSidebar(false);
            localStorage.setItem('layout', next);
            localStorage.setItem('sidebar-tabs', 'false');
          }} />
        </div>
        <p className="settings-note">Where tabs appear: Compact (top bar), Separate (own row), or Sidebar.</p>
        <div className="setting"><span>Sidebar side</span>
          <GlassSelect<'left' | 'right'> label="Sidebar side" value={sidebarRight ? 'right' : 'left'}
            options={[{value: 'left', label: 'Left'}, {value: 'right', label: 'Right'}]} onChange={next => {
              setSidebarRight(next === 'right');
              localStorage.setItem('sidebar-side', next);
            }} />
        </div>
        <SidebarSectionsSetting sections={sidebarSections} onChange={setSidebarSections} />
        {native && <fieldset className="toolbar-extras" aria-label="Toolbar buttons">
          <legend>Toolbar buttons</legend>
          {([['history', 'History'], ['downloads', 'Downloads'], ['settings', 'Settings'], ['split', 'Split view'], ['sidebar', 'Tab sidebar'], ['private', 'New private window']] as const).map(([id, label]) =>
            <label key={id} className="setting"><span>{label}</span>
              <input type="checkbox" aria-label={`Show ${label} button`} checked={toolbarExtras.includes(id)} onChange={event => toggleToolbarExtra(id, event.target.checked)} /></label>)}
          <p className="settings-note">Buttons next to Bookmarks and Extensions. Downloads also appears on its own while a download is new.</p>
        </fieldset>}
        {native && <>
          <div className="setting"><span id="performance-saver">Performance-saving mode</span>
            <span className="setting-switch"><span className="setting-state">{browser.performanceSaver ? 'On' : 'Off'}</span>
            <Switch aria-labelledby="performance-saver" checked={!!browser.performanceSaver}
              onCheckedChange={enabled => bridge.dispatch({type: 'setPerformanceSaver', enabled})} /></span></div>
          <p className="settings-note">For slow computers or battery power: background tabs freeze after 5 minutes at most (unless set to Never), tabs show no picture when you point at them, and surfaces are solid with gentler motion.</p>
          <div className="setting"><span>Freeze background tabs</span>
            <GlassSelect label="Freeze background tabs" value={browser.tabFreezeMinutes ?? 30}
              onChange={minutes => bridge.dispatch({type: 'setTabFreezing', minutes})}
              options={[0, 5, 15, 30, 60].map(m => ({value: m, label: m ? `After ${m} minutes` : 'Never'}))} />
          </div>
          <p className="settings-note">A frozen tab stops running until you open it again. Never frozen: the tabs on screen, pinned tabs, tabs playing media, tabs with text typed into a form, sites allowed to send notifications or use the camera or microphone, and the sites below. Downloads keep going either way.</p>
          <form className="setting-form" onSubmit={event => {
            event.preventDefault();
            const input = event.currentTarget.elements.namedItem('freezeSite') as HTMLInputElement;
            bridge.dispatch({type: 'setFreezeExclusion', site: input.value, excluded: true});
            input.value = '';
          }}>
            <input name="freezeSite" className="dir-input" aria-label="Site never to freeze" placeholder="mail.example.com" maxLength={253} />
            <Button size="sm" type="submit">Never freeze</Button>
          </form>
          {(browser.tabFreezeExclusions?.length ?? 0) > 0 && <ul className="custom-engines" aria-label="Sites never frozen">
            {browser.tabFreezeExclusions!.map(site => <li key={site}><span>{site}</span>
              <Button size="sm" aria-label={`Allow freezing ${site}`} onClick={() => bridge.dispatch({type: 'setFreezeExclusion', site, excluded: false})}>Remove</Button></li>)}
          </ul>}
        </>}
        <div className="setting"><span id="restore-tabs">Restore tabs on startup</span>
          <span className="setting-switch"><span className="setting-state">{browser.restoreTabs ? 'On' : 'Off'}</span>
          <Switch aria-labelledby="restore-tabs" checked={!!browser.restoreTabs}
            onCheckedChange={next => bridge.dispatch({type: 'setRestoreTabs', enabled: next})} /></span></div>
        <p className="settings-note">Off (default): every launch opens a fresh start page. On: web tabs from the last session reopen.</p>
        <div className="setting"><span id="auto-update">Install updates automatically</span>
          <span className="setting-switch"><span className="setting-state">{browser.autoUpdate ? 'On' : 'Off'}</span>
          <Switch aria-labelledby="auto-update" checked={!!browser.autoUpdate}
            onCheckedChange={next => bridge.dispatch({type: 'setAutoUpdate', enabled: next})} /></span></div>
        <p className="settings-note">Off (default). On: once a day Browsella checks GitHub for a new release, downloads and verifies it, and the next launch runs it. Codec builds keep their codecs when the CEF version is unchanged.</p>
        {native && <>
          <div className="setting"><span id="native-wayland">Use native Wayland</span>
            <span className="setting-switch"><span className="setting-state">{browser.nativeWayland ? 'On' : 'Off'}</span>
            <Switch aria-labelledby="native-wayland" aria-describedby="native-wayland-note" checked={!!browser.nativeWayland} disabled={!browser.waylandSession}
              onCheckedChange={enabled => bridge.dispatch({type: 'setNativeWayland', enabled})} /></span></div>
          <p className="settings-note" id="native-wayland-note">{!browser.waylandSession
            ? 'Only for Wayland desktop sessions. This session runs X11, so Browsella uses it directly.'
            : 'Draws straight to the Wayland desktop: games and scrolling follow each screen\'s own refresh rate. Off (default): runs through XWayland, which works on every desktop. Takes effect after a restart.'}</p>
          {browser.waylandSession && browser.platformForced && <p className="settings-note" role="status">This window was started with --ozone-platform, which wins over this setting.</p>}
          {browser.waylandFailed && <p className="settings-note settings-error" role="status">Native Wayland didn't start, so this window uses X11. It is tried again at the next start.</p>}
          {browser.waylandSession && !browser.platformForced && !browser.waylandFailed && !!browser.nativeWayland !== !!browser.wayland && <div className="ext-restart-banner" role="status">
            <span>Restart Browsella to {browser.nativeWayland ? 'use native Wayland' : 'go back to XWayland'}.</span>
            <Button size="sm" onClick={() => bridge.dispatch({type: 'restart'})}>Restart to apply</Button>
          </div>}
        </>}
        <div className="setting"><span id="reduce-glass">Reduce glass</span>
          <span className="setting-switch"><span className="setting-state">{reduceGlass ? 'On' : 'Off'}</span>
          <Switch aria-labelledby="reduce-glass" checked={reduceGlass} onCheckedChange={value => {
            setReduceGlass(value);
            localStorage.setItem('reduce-glass', String(value));
          }} /></span></div>
        <p className="settings-note">Use solid surfaces instead of translucent glass, and gentler motion.</p>
        <div className="setting"><span id="zen">Zen mode</span>
          <span className="setting-switch"><span className="setting-state">{zen ? 'On' : 'Off'}</span>
          <Switch aria-labelledby="zen" checked={zen} onCheckedChange={value => {
            setZen(value);
            localStorage.setItem('zen', String(value));
          }} /></span></div>
        <p className="settings-note">Hide the toolbar for a focused view. Exit with {combo('zen')}.</p>
      </section>
      {<PasswordsSection browser={browser} bridge={bridge} copy={text => void copySecret(text)} />}
      {native && <section className="settings-section" aria-label="Privacy & Security">
        <h2>Privacy &amp; Security</h2>
        <div className="setting"><span id="native-blocking">Block ads and trackers</span>
          <span className="setting-switch"><span className="setting-state">{(browser.blockingEnabled ?? true) ? 'On' : 'Off'}</span>
          <Switch aria-labelledby="native-blocking" checked={browser.blockingEnabled ?? true}
            onCheckedChange={enabled => bridge.dispatch({type: 'setBlocking', enabled})} /></span></div>
        <p className="settings-note">{browser.blockedTotal ?? 0} {(browser.blockedTotal ?? 0) === 1 ? 'request' : 'requests'} blocked since Browsella started.</p>
        {(browser.blockingAllowedSites?.length ?? 0) > 0 && <div className="setting-list" aria-label="Sites where blocking is off">
          <span className="setting-list-title">Blocking is off on</span>
          {browser.blockingAllowedSites!.map(site => <div key={site} className="setting">
            <span>{site}</span>
            <Button size="sm" aria-label={`Block on ${site} again`} onClick={() => bridge.dispatch({type: 'setBlockingAllowed', allowed: false, site})}>Block again</Button>
          </div>)}
        </div>}
        <form className="setting-form custom-filters" onSubmit={event => {
          event.preventDefault();
          const text = (event.currentTarget.elements.namedItem('filters') as HTMLTextAreaElement).value;
          bridge.dispatch({type: 'setCustomFilters', text});
        }}>
          <label htmlFor="custom-filters">My filters <span className="settings-note">(Adblock Plus / uBlock syntax, one per line)</span></label>
          <textarea id="custom-filters" name="filters" rows={4} spellCheck={false} maxLength={1048576}
            key={browser.customFilters ?? ''} defaultValue={browser.customFilters ?? ''} placeholder={'||ads.example.com^\n@@||example.org/allowed.js'} />
          <Button size="sm" type="submit">Save filters</Button>
        </form>
        <div className="setting"><span>Clear browsing data (history, cookies, cache and what sites stored)</span>
          <Button size="sm" tint="var(--lg-destructive)" {...confirmAction('clear-data', 'Clear data', () => bridge.dispatch({type: 'clearBrowsingData'}))} /></div>
        <div className="setting"><span>Private browsing</span>
          <Button size="sm" onClick={() => bridge.dispatch({type: 'newPrivateWindow'})}>New private window</Button></div>
        <p className="settings-note">Every site runs in its own sandboxed process, and web pages and extensions can't reach Browsella's own interface.</p>
      </section>}
      {native && <section className="settings-section" aria-label="Zoom">
        <h2>Zoom</h2>
        <div className="setting zoom-row">
          <span id="zoom-label">Zoom</span>
          <span className="zoom-stepper">
            <Tool label="Zoom out" icon={<Minus />} disabled={(browser.zoomPercent ?? 100) <= 25}
              onClick={() => { const next = Math.max(25, (pendingZoom.current ?? browser.zoomPercent ?? 100) - 10); pendingZoom.current = next; bridge.dispatch({type: 'setZoom', percent: next}); }} />
            <Button size="sm" className="zoom-value" aria-label="Reset zoom" title="Reset zoom to 100%" onClick={() => { pendingZoom.current = 100; bridge.dispatch({type: 'setZoom', percent: 100}); }}>
              {browser.zoomPercent ?? 100}%
            </Button>
            <Tool label="Zoom in" icon={<Plus />} disabled={(browser.zoomPercent ?? 100) >= 500}
              onClick={() => { const next = Math.min(500, (pendingZoom.current ?? browser.zoomPercent ?? 100) + 10); pendingZoom.current = next; bridge.dispatch({type: 'setZoom', percent: next}); }} />
            <span className="zoom-presets">
              {[50, 150, 200].map(preset => <button key={preset} type="button" className="zoom-preset"
                aria-label={`Zoom ${preset}%`} title={`Zoom ${preset}%`} aria-pressed={browser.zoomPercent === preset}
                onClick={() => bridge.dispatch({type: 'setZoom', percent: preset})}>{preset}%</button>)}
            </span>
          </span>
        </div>
      </section>}
      {native && <section className="settings-section" aria-label="Downloads">
        <h2>Downloads</h2>
        <div className="setting downloads-dir">
          <span>Default directory</span>
          <form className="downloads-dir-form setting-form" onSubmit={event => {
            event.preventDefault();
            const input = (event.currentTarget as HTMLFormElement).querySelector('input')!;
            const dir = input.value.trim();
            if (dir && !dir.startsWith('/')) { setDownloadsError('Use an absolute path (starting with /), or leave empty to be asked each time.'); return; }
            setDownloadsError('');
            bridge.dispatch({type: 'setDownloadsDir', dir});
          }}>
            <input className="dir-input" aria-label="Default downloads directory" placeholder="/absolute/path (empty = ask each time)"
              maxLength={512} defaultValue={browser.downloadsDir ?? ''} title="Default downloads directory (empty = ask each time)" />
            <Button size="sm" type="submit">Save</Button>
          </form>
        </div>
        {downloadsError && <p className="settings-note settings-error" role="alert">{downloadsError}</p>}
        <p className="settings-note">Currently: {browser.downloadsDir ?? 'ask each time'}. Use an absolute path; leave the field empty to be asked where to save each download.</p>
        <div className="setting">
          <span>Ask where to save each file</span>
          <Switch aria-label="Ask where to save each file" checked={!!browser.askWhereToSave || !browser.downloadsDir}
            disabled={!browser.downloadsDir}
            onCheckedChange={enabled => bridge.dispatch({type: 'setAskWhereToSave', enabled})} />
        </div>
      </section>}
      {native && extensionsSection(true)}
      {native && <section className="settings-section" aria-label="Web Apps">
        <h2>Web Apps</h2>
        <p className="settings-note">Sites installed as dedicated app windows (⋯ menu on a site → “Install as web app”). Removing one deletes its launcher entry, icon, and app profile storage, and closes its window if open.</p>
        {(browser.webApps ?? []).length > 0
          ? <ul className="start-shortcut-list">
              {(browser.webApps ?? []).map(app => <li key={app.slug}>
                <span className="start-shortcut-main">
                  <span className="page-row-title">{app.name}</span>
                  <span className="page-row-url">{app.url}</span>
                </span>
                <Button size="sm" aria-label={`Remove ${app.name}`}
                  {...confirmAction(`webapp-${app.slug}`, 'Remove', () => bridge.dispatch({type: 'removeWebApp', slug: app.slug}), 'Remove app?')} />
              </li>)}
            </ul>
          : <p className="settings-note">No web apps installed yet.</p>}
      </section>}
      {native && <section className="settings-section" aria-label="History">
        <h2>History</h2>
        <div className="setting"><span>Browsing history</span>
          <span className="actions">
            <Button size="sm" onClick={() => openFullPage('history')}>Open history</Button>
            <Button size="sm" aria-label="Clear history" disabled={!browser.history?.length}
              {...confirmAction('clear-history-settings', 'Clear', () => bridge.dispatch({type: 'clearHistory'}))} />
          </span></div>
      </section>}
      <section className="settings-section" aria-label="Shortcuts">
        <h2>Shortcuts</h2>
        <ul className="shortcuts">
          {SHORTCUTS.filter(def => !def.nativeOnly || native).map(def => (
            <li key={def.id}>
              <span className="shortcut-label">{def.label}</span>
              <span className="shortcut-keys">
                {formatCombo(bindings[def.id]).map((token, index) =>
                  <span key={`${token}-${index}`}>{index > 0 && ' + '}<kbd>{token}</kbd></span>)}
              </span>
              <Button size="sm" aria-label={`Change shortcut for ${def.label}`} aria-pressed={capturing === def.id}
                onClick={() => {
                  setCapturing(capturing === def.id ? null : def.id);
                  setShortcutError('');
                }}>{capturing === def.id ? 'Press keys…' : 'Change'}</Button>
            </li>
          ))}
          <li><span className="shortcut-label">Close panels</span><span className="shortcut-keys"><kbd>Escape</kbd></span><span aria-hidden="true" className="shortcut-change-spacer" /></li>
        </ul>
        <p className="settings-note" role="status">
          {shortcutError || (capturing
            ? 'Press a key combination; Escape cancels.'
            : 'Shortcuts apply to the browser chrome. Find and Reader also work while a page has focus.')}
        </p>
        <div className="shortcuts-actions"><Button size="sm" onClick={resetShortcuts}>Reset shortcuts</Button></div>
      </section>
      <section className="settings-section" aria-label="About">
        <h2>About</h2>
        <div className="setting"><span>First-launch setup</span>
          <Button size="sm" onClick={() => { setSettingsOpen(false); setSetupOpen(true); }}>Run setup again</Button></div>
        <p className="settings-note">
          Browsella — private reading and browsing on a pinned Chromium Embedded Framework{/Chrome\/(\d+)/.exec(navigator.userAgent)?.[1].replace(/^/, ' ')} (official, checksum-verified Linux x64 binaries; no Chromium source).
          <br />Mode: {native ? 'native (CEF chrome window — reader, downloads, history, find, start page)' : 'preview (mock bridge, no external requests)'}
        </p>
      </section>
    </>;
  }

  const finishSetup = () => { localStorage.setItem('setup-done', '1'); setSetupOpen(false); };
  const setupSwitch = (id: string, label: string, checked: boolean, onChange: (next: boolean) => void) =>
    <div className="setting"><span id={id}>{label}</span>
      <span className="setting-switch"><span className="setting-state">{checked ? 'On' : 'Off'}</span>
      <Switch aria-labelledby={id} checked={checked} onCheckedChange={onChange} /></span></div>;
  const setupSteps: SetupStep[] = [
    {title: 'Look', intro: 'Pick a theme and an accent colour. Settings → Themes and Liquid Glass have the rest.',
      body: <ThemePanel theme={theme} accent={appearance.accent} onTheme={setTheme} onAccent={accent => setAppearance(value => ({...value, accent}))} />},
    {title: 'Search', intro: 'Words typed in the address bar search with this engine. Bangs such as !wikipedia search elsewhere for one query.',
      body: <div className="setting"><span>Search engine</span>
        <GlassSelect label="Search engine" value={engine} onChange={id => { setEngine(id); localStorage.setItem('search-engine', id); }}
          options={allEngines(customEngines).map(e => ({value: e.id, label: e.label}))} /></div>},
    ...(native ? [{title: 'Import', intro: 'Bring bookmarks and history from another browser on this computer. Cookies and passwords are separate choices, both off unless you turn them on.',
      body: browser.importSources?.length ? <>
        <div className="setting"><span id="setup-import-source">Browser profile</span>
          <GlassSelect labelledBy="setup-import-source" value={importSource} onChange={setImportSource}
            options={browser.importSources.map(source => ({value: source.id, label: source.label}))} /></div>
        {setupSwitch('setup-cookies', 'Also import cookies (keeps you signed in to sites)', setupCookies, setSetupCookies)}
        {setupSwitch('setup-passwords', 'Also import saved passwords', setupPasswords, setSetupPasswords)}
        <div className="setting"><span>Bookmarks and history{setupCookies ? ', cookies' : ''}{setupPasswords ? ', passwords' : ''}</span>
          <Button size="sm" disabled={!importSource || importing}
            onClick={() => { setImporting(true); bridge.dispatch({type: 'importFromBrowser', source: importSource, cookies: setupCookies, passwords: setupPasswords}); }}>{importing ? 'Importing…' : 'Import'}</Button></div>
        {browser.importResult && <p className="settings-note import-result" role="status">{browser.importResult}</p>}
      </> : <p className="settings-note">No Chromium or Firefox profiles found on this computer. Settings → Import can try again later.</p>}] : []),
    {title: 'Privacy', intro: 'Browsella blocks ads and trackers with its built-in lists. You can turn it off for one site from the shield in the address bar.',
      body: setupSwitch('setup-blocking', 'Block ads and trackers', browser.blockingEnabled ?? true, enabled => bridge.dispatch({type: 'setBlocking', enabled}))},
    {title: 'Start-up', intro: 'Choose what a new launch opens.',
      body: setupSwitch('setup-restore', 'Reopen the tabs from last time', !!browser.restoreTabs, enabled => bridge.dispatch({type: 'setRestoreTabs', enabled}))},
    ...(native ? [{title: 'Default browser', intro: 'Links opened from other apps go to the default browser. On Linux each desktop keeps this choice itself: Browsella sets it through xdg-settings for web links, and some desktops (KDE Plasma, for one) also show it in their own System Settings under Default Applications.',
      body: <DefaultBrowserSetting embedded />}] : []),
  ];
  const menuTab = tabMenuId === null ? null : browser.tabs.find(t => t.id === tabMenuId) ?? null;
  const quickLinks: {url: string; title: string}[] = [];
  for (const item of [...(browser.bookmarks ?? []), ...(browser.history ?? [])]) {
    if (!item.url || quickLinks.some(existing => existing.url === item.url)) continue;
    let host = item.url;
    try { host = new URL(item.url).hostname; } catch { /* keep the raw url as the label */ }
    quickLinks.push({url: item.url, title: item.title || host});
    if (quickLinks.length >= 6) break;
  }
  const bg = backgroundLayers(background, customBackground);
  const backgroundStyle = {
    '--bg-image': bg.image, '--bg-solid': bg.solid, '--bg-filter': bg.filter,
    '--bg-size': bg.size, '--bg-position': bg.position, '--bg-dim': bg.dim,
  } as CSSProperties;
  const backgroundLayer = background.mode === 'none' ? null
    : <div className="app-background" data-glisse-backdrop="" aria-hidden="true" style={backgroundStyle}>
        <div className="app-background-image" />
        <div className="app-background-dim" />
      </div>;
  // Native chrome: draw the chosen background inside the toolbar and
  // sidebar strips (clipped to them) so the glass has real pixels to blur.
  // This is the bars' own background on EVERY tab (start page, web pages,
  // search results alike), not only over the start page. Each strip offsets
  // the window-sized photo by its own position.
  // Not in tall-page mode (Settings/full pages): the chrome photo strips
  // are sized by --header-h, which is the full window height there, so they
  // would paint over the settings workspace. Settings already draws the
  // background via its own workspace layer.
  const photoGlass = native && !isSurface && !tallPage && background.mode !== 'none' && !zen;
  // Under the photo until it is decoded, else the theme's near-black shows at every start.
  const photoAverage = background.mode === 'image' && (background.fit === 'cover' || background.fit === 'stretch')
    ? BUILTIN_BACKGROUNDS.find(item => item.id === background.builtin)?.average : undefined;
  const wallStyle = {
    ...backgroundStyle, ...(photoAverage && { '--bg-solid': photoAverage }),
    '--win-w': `${windowSize.width}px`, '--win-h': `${windowSize.height}px`,
  } as CSSProperties;
  // The sidebar copy must continue the PAGE's photo across the sidebar/page
  // edge, so it cannot use `cover` on its own (full-window) box — that
  // scales differently from the start page's page-viewport box. Compute the
  // page img box's displayed size/position (start page img: page viewport
  // inset by the sidebar/header+header, with a -32px bleed) and place the
  // same displayed image at the same window coordinates in the sidebar:
  // sidebar img box origin is window (-32,-32), page img origin is
  // (pageX-32, headerH-32), hence position = (pageX, headerH) + %-offset.
  // The top bar keeps its existing full-window `cover` rendering untouched.
  const builtinImgSize: [number, number] = [3840, 2160];
  const sidebarImgSize = background.mode === 'image' ? builtinImgSize
    : background.mode === 'custom' ? customImgSize : null;
  // Displayed image size/position percentages for a given img box (the box
  // the start page's cover/contain/stretch/center would use).
  const dispFor = (boxW: number, boxH: number, quantize = true) => {
    const [iw, ih] = sidebarImgSize!;
    return quantizedDisp(background.fit, bg.position, iw, ih, boxW, boxH, quantize);
  };
  let sidebarWallImgStyle: CSSProperties | undefined;
  if (sidebarImgSize && headerH > 0 && windowSize.width > 0 && windowSize.height > headerH) {
    const sideW = sidebarMounted ? appearance.ui.sidebarWidth : 0;
    const boxW = windowSize.width - sideW + 64;
    const boxH = windowSize.height - headerH + 64;
    const {dispW, dispH, pctX, pctY} = dispFor(boxW, boxH);
    sidebarWallImgStyle = {
      backgroundSize: `${dispW.toFixed(1)}px ${dispH.toFixed(1)}px`,
      backgroundPosition: `${(sideW + (boxW - dispW) * pctX / 100).toFixed(1)}px ${(headerH + (boxH - dispH) * pctY / 100).toFixed(1)}px`,
    };
  }
  // Top-strip copy: same full-window displayed image as the top bar's copy,
  // whose img box shares the sidebar img box's window origin (-32,-32).
  let topwallImgStyle: CSSProperties | undefined;
  if (sidebarImgSize && windowSize.width > 0 && windowSize.height > 0) {
    const boxW = windowSize.width + 64;
    const boxH = windowSize.height + 64;
    const {dispW, dispH, pctX, pctY} = dispFor(boxW, boxH, false);
    topwallImgStyle = {
      backgroundSize: `${dispW.toFixed(1)}px ${dispH.toFixed(1)}px`,
      backgroundPosition: `${((boxW - dispW) * pctX / 100).toFixed(1)}px ${((boxH - dispH) * pctY / 100).toFixed(1)}px`,
    };
  }
  const wallStrip = (inSidebar = false) => inSidebar
    ? <>
        <div className="glass-wall" aria-hidden="true" style={wallStyle}>
          <div className="app-background-image" data-glisse-backdrop="" style={sidebarWallImgStyle} />
          <div className="app-background-dim" data-glisse-backdrop="" />
        </div>
        {/* Top-strip copy with the header's full-window geometry (see
            .sidebar-topwall); the copy above carries page geometry. */}
        <div className="glass-wall sidebar-topwall" aria-hidden="true" style={wallStyle}>
          <div className="app-background-image" data-glisse-backdrop="" style={topwallImgStyle} />
          <div className="app-background-dim" data-glisse-backdrop="" />
        </div>
        <div className="wall-veil" data-glisse-backdrop="" aria-hidden="true" />
      </>
    // Header copy clipped by a scissor wrapper to the chrome rect (see
    // .wall-clip); its own full-window box/geometry are unchanged.
    : <div className="wall-clip" aria-hidden="true">
        <div className="glass-wall" aria-hidden="true" style={wallStyle}>
          <div className="app-background-image" data-glisse-backdrop="" />
          <div className="app-background-dim" data-glisse-backdrop="" />
        </div>
        <div className="wall-veil" data-glisse-backdrop="" aria-hidden="true" />
      </div>;

  return <div className={native ? 'browser native' : 'browser'} data-reduced={reduced} data-layout={layout} data-card-open={cardOpen ? 'true' : undefined} data-zen={zen} data-wallpaper={photoGlass ? 'true' : undefined} data-sidebar={sidebarMounted && !zen ? 'true' : undefined} data-sidebar-side={sidebarRight ? 'right' : undefined}>
    {zen && <button type="button" className="zen-exit" aria-label="Exit Zen mode" onClick={() => { setZen(false); localStorage.setItem('zen', 'false'); }}>Exit Zen</button>}
    {sidebarMounted && !zen && !appMode && <Sidebar opening={sidebarOpening} closing={sidebarClosing} count={orderedTabs.length} label={spaceChip || undefined} newTab={newTab}
      onClosed={() => { setSidebarMounted(false); setSidebarClosing(false); }} backdrop={photoGlass && wallStrip(true)}
      right={sidebarRight} rail={sidebarRail} onRail={next => { setSidebarRail(next); localStorage.setItem('sidebar-rail', String(next)); }}
      width={appearance.ui.sidebarWidth} onWidth={sidebarWidth => setAppearance(current => ({...current, ui: {...current.ui, sidebarWidth}}))}>{tabs(true)}
      {sidebarSections.length > 0 && !sidebarRail && <SidebarSections sections={sidebarSections} browser={browser} bridge={bridge} openAll={openFullPage}
        open={url => navigate(() => bridge.dispatch({type: 'navigate', input: url}))} />}</Sidebar>}
    <div className="main-col">
    <header className="chrome">
      {photoGlass && wallStrip()}
      <div className="title-row">
        {appMode ? <div className="app-title">
          {/* App windows have no toolbar: keep Back and Reload reachable
              (minimal-ui), and show tabs only when a link or sign-in popup
              opened a second one, so nothing is stranded out of view. */}
          <Tool label="Back" icon={<ArrowLeft />} disabled={!browser.canGoBack} onClick={() => bridge.dispatch({type: 'back'})} />
          <Tool label={active.loading ? 'Stop' : 'Reload'} icon={active.loading ? <X /> : <RotateCw />}
            onClick={() => bridge.dispatch({type: active.loading ? 'stop' : 'reload'})} />
          {browser.appIcon ? <img className="app-icon" src={browser.appIcon} alt="" /> : <AppWindow size={16} aria-hidden="true" />}
          <span className="app-name">{appTitle}</span>
          {browser.tabs.length > 1 && <Glass className="tab-row app-tab-row" variant="regular">{tabs()}</Glass>}
        </div> : layout === 'separate' ? <div className="window-drag" aria-hidden="true" /> : <Glass className="tab-row" variant="regular">
          {!sidebarMounted && spaceChip}
          {!sidebarMounted && tabs()}
          {!sidebarMounted && <Tool label="New tab" hint={combo('newTab')} icon={<Plus />} onClick={newTab} />}
        </Glass>}
        {native && browser.isPrivate && <span className="private-pill" title="Private window (ephemeral profile)"><EyeOff aria-hidden="true" /> Private</span>}
        {browser.customFrame && <>
          <div className="window-drag" aria-hidden="true" />
          <div className="window-controls" aria-label="Window controls" role="group">
            <button type="button" aria-label="Minimize window" title="Minimize" onClick={() => bridge.dispatch({type: 'minimizeWindow'})}><Minus /></button>
            <button type="button" aria-label={browser.maximized ? 'Restore window' : 'Maximize window'}
              title={browser.maximized ? 'Restore' : 'Maximize'}
              onClick={() => bridge.dispatch({type: 'toggleMaximizeWindow'})}>{browser.maximized ? <Copy /> : <Square />}</button>
            <button type="button" className="window-close" aria-label="Close window" title="Close"
              onClick={() => bridge.dispatch({type: 'closeWindow'})}><X /></button>
          </div>
        </>}
      </div>
      {!appMode && !zen && layout === 'separate' && !sidebarMounted && <Glass className="tab-row" variant="regular">
        {spaceChip}
        {tabs()}
        <Tool label="New tab" hint={combo('newTab')} icon={<Plus />} onClick={newTab} />
      </Glass>}
      {!appMode && <div className="browser-toolbar">
        <Toolbar className="nav-group" aria-label="Navigation" items={[[
          {label: 'Back', icon: <ArrowLeft />, disabled: !browser.canGoBack, onSelect: () => navigate(() => bridge.dispatch({type: 'back'}))},
          {label: 'Forward', icon: <ArrowRight />, disabled: !browser.canGoForward, onSelect: () => navigate(() => bridge.dispatch({type: 'forward'}))},
          {label: active.loading ? 'Stop' : 'Reload', icon: active.loading ? <X /> : <RotateCw />,
            disabled: isStartUrl(active.url) && !active.loading,
            onSelect: () => { if (active.loading) bridge.dispatch({type: 'stop'}); else reload(); }},
        ]]} />
          <form className="omnibox-form" onSubmit={event => {
            event.preventDefault();
            if (omniOpen && omniIndex >= 0 && omniIndex < suggestions.length) {
              suggestions[omniIndex].run();
              return;
            }
            const input = editText.trim();
            if (/^@tabs?$|^@tabs\s/i.test(input)) { suggestions[0]?.run(); return; }
            addressTyped.current = false;
            if (!input) return;
            const band = resolveBang(input, customEngines);
            if (!band && /^![^\s]+$/.test(input)) {
              // A bare or partial bang ("!g", "!google") has nothing to search
              // yet: complete it to the first matching trigger instead of
              // searching for the literal text.
              const typed = input.toLowerCase();
              const match = [...BANG_DATA.map(b => b.trigger), ...customEngines.map(c => `!${c.id}`)]
                .find(trigger => trigger.startsWith(typed));
              if (match) {
                addressTyped.current = true; setEditText(`${match} `); address.current?.focus();
                setOmniQuery(`${match} `);
                setOmniOpen(true); setOmniIndex(-1);
                return;
              }
            }
            let target = band ?? input;
            if (!band) {
              const looksUrl = looksLikeUrl(input);
              target = looksUrl ? input : searchUrl(input, engine, customEngines);
            }
            setOmniOpen(false);
            setSetupOpen(false);
            navigate(() => bridge.dispatch({type: 'navigate', input: target}));
            address.current?.blur();
          }}>
            <Input ref={address} className="address-field" type="text" size={appearance.ui.omniboxHeight <= 33 ? 'md' : 'lg'} clearable={false}
              value={editText}
              onValueChange={value => {
                // Typing forward at the end fills in the rest of a visited site, selected so the next key replaces it.
                const field = address.current;
                const grew = value.length > typedAddress.current.length && field?.selectionStart === value.length;
                typedAddress.current = value;
                const completed = grew ? inlineCompletion(value, visitedSites()) : null;
                completionSelect.current = completed ? [value.length, completed.length] : null;
                if (completed) setCompletionTick(n => n + 1);
                addressTyped.current = true; setEditText(completed ?? value); setOmniQuery(value); setOmniOpen(true); setOmniIndex(-1); captureOmniRect();
              }}
              // No site badge for an address whose page has not arrived.
              icon={isStartUrl(active.url) || active.pendingUrl ? <Search aria-hidden="true" />
                : <button type="button" className={`site-shield${active.url.startsWith('http://') ? ' http' : ''}`} aria-label="Site information"
                    aria-expanded={showSiteInfo} aria-controls="popover-siteinfo"
                    title={`${active.url} · ${browser.blockedRequests ?? 0} ${(browser.blockedRequests ?? 0) === 1 ? 'request' : 'requests'} blocked`}
                    // Keep focus off the address field: its focus handler
                    // closes popovers, which shut this one as it opened.
                    onPointerDown={event => event.stopPropagation()}
                    onMouseDown={event => { event.preventDefault(); event.stopPropagation(); }}
                    onClick={event => { event.stopPropagation(); captureOmniRect(); setShowSiteInfo(value => !value); setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); }}>
                    {active.url.startsWith('http://') || active.failedUrl ? <ShieldAlert aria-hidden="true" /> : <ShieldCheck aria-hidden="true" />}
                  </button>}
              trailing={<>
                {!native && browser.readable && <Tool label="Reader" hint={combo('reader')} icon={<BookOpen />} pressed={reader} onClick={() => setReader(!reader)} />}
                {/* Adaptive shortcuts: only when the page offers them (shell probes each load). */}
                {native && browser.pictureInPicture && <Tool label="Picture in picture" icon={<PictureInPicture2 />}
                  onClick={() => bridge.dispatch({type: 'pictureInPicture'})} />}
                {native && browser.article && <Tool label="Reader view" hint={combo('reader')} icon={<BookOpen />}
                  pressed={browser.readerOpenTab === active.id} onClick={() => bridge.dispatch({type: 'openReader'})} />}
                {native && !appMode && (browser.installable || appInstalled || browser.appInstall?.state === 'installing') &&
                  <Tool label={browser.appInstall?.state === 'installing' ? `Installing ${browser.appInstall.text}…`
                    : browser.appInstall?.state === 'error' ? browser.appInstall.text
                    : appInstalled ? 'Open app window' : 'Install app'}
                    icon={<AppWindow />} disabled={browser.appInstall?.state === 'installing'} onClick={() => bridge.dispatch({type: 'installWebApp'})} />}
                {(browser.logins ?? []).length > 0 && <Tool label="Saved logins" icon={<KeyRound />} popupKind="dialog" expanded={showSiteInfo} controlsId="popover-siteinfo"
                  onClick={event => {
                    // The card opens under the key, not at the field's start.
                    const key = event.currentTarget.getBoundingClientRect();
                    lastOmniRect.current = '';
                    if (native) bridge.dispatch({type: 'popoverPlace', x: Math.max(0, Math.round(key.right - 350 * UI_SCALE)), width: Math.round(350 * UI_SCALE), y: Math.round(key.bottom + 10 * UI_SCALE)});
                    setShowSiteInfo(value => !value); setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false);
                  }} />}
                {!isStartUrl(active.url) && /^https?:\/\//.test(active.url) &&
                  <Tool label={isBookmarked ? 'Remove bookmark' : 'Bookmark page'} hint={combo('bookmark')}
                    icon={<Star className={isBookmarked ? 'bookmarked-star' : undefined} />} pressed={isBookmarked} onClick={toggleBookmarkActive} />}
                {native && (browser.zoomPercent ?? 100) !== 100 &&
                  <Button size="sm" className="zoom-pill" aria-label="Reset zoom" title="Reset zoom to 100%"
                    onClick={() => { pendingZoom.current = 100; bridge.dispatch({type: 'setZoom', percent: 100}); }}>{browser.zoomPercent}%</Button>}
              </>}
              aria-label="Smart Search" autoComplete="off" spellCheck={false}
              role="combobox" aria-autocomplete="list" aria-expanded={omniOpen} aria-controls="popover-suggestions"
              aria-activedescendant={omniIndex >= 0 ? `suggestion-${omniIndex}` : undefined}
              placeholder={native && !active.id ? '' : 'Search or enter a website'}
              onPointerDown={() => { focusedAtDown.current = document.activeElement === address.current; if (native) bridge.dispatch({type: 'chromeFocus', owned: true}); }}
              onFocus={event => {
                // Focusing the omnibox dismisses other popovers (their kind
                // otherwise outranks suggestions and blocks the dropdown).
                setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowSiteInfo(false);
                if (native) setFinding(false);
                // Glisse focuses the inner input itself when the field's padding is
                // clicked (no pointerdown reaches it): claim chrome focus here too.
                if (native) bridge.dispatch({type: 'chromeFocus', owned: true});
                // Keep a half-typed query when focus returns (window refocus, CEF focus
                // moves): selecting it all made the next keystroke wipe it.
                if (!addressTyped.current) event.currentTarget.select();
                typedAddress.current = event.currentTarget.value;
                setOmniQuery(event.currentTarget.value); setOmniOpen(true); setOmniIndex(-1); captureOmniRect();
              }}
              onBlur={() => {
                // A blur immediately followed by a refocus is CEF moving
                // keyboard focus into this view, not the user leaving the
                // field; only report a real blur.
                if (native) setTimeout(() => {
                  if (document.activeElement !== address.current) bridge.dispatch({type: 'chromeFocus', owned: false});
                }, 0);
                setTimeout(() => {
                  if (document.activeElement === address.current) return;
                  setOmniOpen(false);
                  // Leaving the field without committing shows the page URL again.
                  addressTyped.current = false; setEditText(shownUrlRef.current);
                }, 120);
              }}
              onKeyDown={event => {
                if (event.key === 'Escape') {
                  event.preventDefault(); event.stopPropagation();
                  // Nothing left to undo: the page gets the keyboard back.
                  if (native && !omniOpen && !isStartUrl(active.url) && event.currentTarget.value === shownUrlRef.current) {
                    event.currentTarget.blur();
                    bridge.dispatch({type: 'focusPage', id: active.id});
                    return;
                  }
                  setOmniOpen(false); setOmniIndex(-1);
                  if (!isStartUrl(active.url)) {
                    setEditText(active.failedUrl ?? active.url);
                    setOmniQuery(active.failedUrl ?? active.url);
                  }
                  return;
                }
                // Tab (or Right at the end) accepts the filled-in rest and leaves the caret after it.
                const field = event.currentTarget;
                const completing = field.selectionEnd === field.value.length && (field.selectionStart ?? 0) < field.value.length && field.value !== typedAddress.current;
                if (completing && (event.key === 'Tab' || event.key === 'ArrowRight' || event.key === 'End') && !event.shiftKey) {
                  event.preventDefault();
                  field.setSelectionRange(field.value.length, field.value.length);
                  typedAddress.current = field.value;
                  setOmniQuery(field.value); setOmniIndex(-1);
                  return;
                }
                if (event.key === 'ArrowDown' && !omniOpen) { setOmniOpen(true); setOmniIndex(0); return; }
                if (!suggestions.length) return;
                if (event.key === 'ArrowDown') { event.preventDefault(); setOmniIndex(i => (i + 1) % suggestions.length); }
                else if (event.key === 'ArrowUp') { event.preventDefault(); setOmniIndex(i => (i <= 0 ? suggestions.length - 1 : i - 1)); }
              }}
              onClick={event => { if (!focusedAtDown.current) event.currentTarget.select(); }} />
          </form>
        {native && pinnedExtensions.length > 0 && <div className="pinned-strip" role="group" aria-label="Pinned extensions">
          {pinnedExtensions.slice(0, 3).map(ext =>
            <span key={ext.dir} className="ext-toggle-slot" data-ext-popup-toggle="true"
              onPointerEnter={() => { if (ext.popup && ext.loaded && ext.enabled) bridge.dispatch({type: 'warmExtensionPopup', dir: ext.dir}); }}>
              <Button size="md" variant="glass" aria-label={ext.name} title={`${ext.name}${ext.version ? ` v${ext.version}` : ''}`}
                aria-pressed={(browser.extPopupDir ?? extPopupDir) === ext.dir && !!browser.extPopupOpen}
                icon={ext.icon ? <img src={ext.icon} alt="" className="ext-icon" onError={event => { event.currentTarget.style.display = 'none'; }} /> : <Puzzle />}
                onClick={event => {
                  setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowMore(false);
                  if (!ext.loaded || !ext.enabled) {
                    openFullPage('extensions');
                  } else if (ext.popup) {
                    setExtPopupDir(ext.dir);
                    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
                    bridge.dispatch({type: 'openExtensionPopup', dir: ext.dir, x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.bottom + 6 * UI_SCALE)});
                  } else if (ext.options && ext.loaded) {
                    bridge.dispatch({type: 'openExtensionOptions', dir: ext.dir});
                  } else {
                    setShowExtensions(true);
                  }
                }} />
            </span>)}
        </div>}
        <Toolbar className="shortcuts-group" aria-label="Library and tools" items={[[
          {label: 'Show bookmarks', icon: <BookmarkIcon />, pressed: showBookmarks,
            onSelect: () => { setShowBookmarks(value => !value); setShowHistory(false); setShowDownloads(false); setShowExtensions(false); setShowMore(false); }},
          ...(native && toolbarExtras.includes('history') ? [{label: 'History', icon: <History />, pressed: showHistory,
            onSelect: () => { setShowHistory(value => !value); setShowBookmarks(false); setShowDownloads(false); setShowExtensions(false); setShowMore(false); }}] : []),
          ...(native && (downloadsShortcut || toolbarExtras.includes('downloads')) ? [{label: 'Downloads', icon: <Download />, pressed: showDownloads,
            onSelect: () => { setDownloadsSeen(browser.downloads?.length ?? 0); setShowDownloads(value => !value); setShowHistory(false); setShowBookmarks(false); setShowExtensions(false); setShowMore(false); }}] : []),
          ...(native ? [{label: 'Extensions', icon: browser.extensionInstall
            ? <span className="extension-job"><Puzzle /><span aria-hidden="true" /></span> : <Puzzle />,
            pressed: showExtensions || fullPage === 'extensions',
            onSelect: () => {
              if (fullPage === 'extensions') { setFullPage(null); return; }
              if (browser.extensionInstall) { openFullPage('extensions'); return; }
              setShowExtensions(value => !value); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setShowMore(false); }}] : []),
          ...(native && toolbarExtras.includes('split') ? [{label: browser.splitId ? 'Close split view' : 'Split view', icon: <Columns2 />, pressed: !!browser.splitId,
            onSelect: () => bridge.dispatch({type: 'splitView'})}] : []),
          ...(native && toolbarExtras.includes('sidebar') ? [{label: 'Toggle tab sidebar', icon: <PanelLeft />, pressed: isSidebar, onSelect: toggleSidebar}] : []),
          ...(native && toolbarExtras.includes('private') ? [{label: 'New private window', icon: <EyeOff />, onSelect: () => bridge.dispatch({type: 'newPrivateWindow'})}] : []),
          ...(native && toolbarExtras.includes('settings') ? [{label: settings ? 'Close settings' : 'Settings', icon: <Settings />, pressed: settings,
            onSelect: () => settings ? setSettingsOpen(false) : bridge.dispatch({type: 'openSettings'})}] : []),
          // The preview has no native More card: keep its old entry points.
          ...(!native ? [
            {label: isSidebar ? 'Hide tab sidebar' : 'Show tab sidebar', icon: <PanelLeft />, pressed: isSidebar, onSelect: toggleSidebar},
            {label: 'Settings', icon: <Settings />, pressed: settings, onSelect: () => {
              if (!settings) { setShowMore(false); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); setFullPage(null); }
              setSettingsOpen(!settings);
            }},
          ] : []),
        ]]} />
        {native && <Button size="md" className="more-button" icon={<MoreHorizontal />} aria-label="More actions" title="More actions"
          aria-expanded={showMore} aria-haspopup="menu" aria-controls="popover-more"
          onClick={() => { setShowMore(value => !value); setShowExtensions(false); setShowBookmarks(false); setShowHistory(false); setShowDownloads(false); }} />}
      </div>}
      {cardShown('more', morePopover) && native && !zen && <Glass id="popover-more" className={`chrome-popover more-popover${cardClosing(morePopover) ? ' closing' : ''}`} variant="regular" role="menu" aria-label="More actions" style={{position: 'fixed'}}
        onKeyDown={event => {
          if (moreSub && (event.key === 'Escape' || event.key === 'ArrowLeft')) {
            event.preventDefault(); event.stopPropagation();
            moreReturn.current = moreSub; setMoreSub(null);
            return;
          }
          if (event.key === 'ArrowRight' && (document.activeElement as HTMLElement | null)?.dataset.sub) {
            event.preventDefault();
            moreReturn.current = null; setMoreSub((document.activeElement as HTMLElement).dataset.sub as MoreSub);
            return;
          }
          if (event.key === 'Escape') {
            event.preventDefault(); event.stopPropagation();
            setShowMore(false);
            document.querySelector<HTMLElement>('[aria-controls="popover-more"]')?.focus();
            return;
          }
          if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
          event.preventDefault();
          const items = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('button:not(:disabled)')];
          const index = items.indexOf(document.activeElement as HTMLElement);
          const next = event.key === 'ArrowDown'
            ? items[(index + 1) % items.length]
            : items[(index - 1 + items.length) % items.length];
          next?.focus();
        }}>
        {moreSub === null && <>
        {/* The shell closes the card and the toolbar opens Find: closing here too reached the shell late and shut Find. */}
        <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'focusFind'}); if (!isSurface) setShowMore(false); }}>
          <Search size={14} aria-hidden="true" /> Find in page <span className="more-hint">{combo('find')}</span>
        </button>
        <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'splitView'}); setShowMore(false); }}>
          <Columns2 size={14} aria-hidden="true" /> {browser.splitId ? 'Close split view' : 'Split view'}
        </button>
        <button type="button" role="menuitem" aria-haspopup="menu" data-sub="page" onClick={() => { moreReturn.current = null; setMoreSub('page'); }}>
          <AppWindow size={14} aria-hidden="true" /> Page actions <ChevronRight size={14} aria-hidden="true" className="more-hint" />
        </button>
        <div className="more-group" role="presentation" />
        <button type="button" role="menuitem" aria-haspopup="menu" data-sub="library" onClick={() => { moreReturn.current = null; setMoreSub('library'); }}>
          <History size={14} aria-hidden="true" /> Library <ChevronRight size={14} aria-hidden="true" className="more-hint" />
        </button>
        {!appMode && <button type="button" role="menuitem" aria-haspopup="menu" data-sub="spaces" onClick={() => { moreReturn.current = null; setMoreSub('spaces'); }}>
          <Layers size={14} aria-hidden="true" /> Workspaces <ChevronRight size={14} aria-hidden="true" className="more-hint" />
        </button>}
        <button type="button" role="menuitem" onClick={() => { setShowExtensions(true); setShowMore(false); }}>
          <Puzzle size={14} aria-hidden="true" /> Extensions
        </button>
        <div className="more-group" role="presentation" aria-label="Browser" />
        <button type="button" role="menuitem" onClick={() => {
          setShowMore(false);
          if (native) bridge.dispatch({type: 'openSettings'});
          else setSettingsOpen(true);
        }}>
          <Settings size={14} aria-hidden="true" /> Settings
        </button>
        <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'toggleSidebar'}); setShowMore(false); }}>
          <PanelLeft size={14} aria-hidden="true" /> Toggle tab sidebar <span className="more-hint">{combo('sidebar')}</span>
        </button>
        <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'newPrivateWindow'}); setShowMore(false); }}>
          <EyeOff size={14} aria-hidden="true" /> New private window
        </button>
        {browser.canReopenClosed && <button type="button" role="menuitem" onClick={() => { navigate(() => bridge.dispatch({type: 'reopenClosedTab'})); setShowMore(false); }}>
          <RotateCw size={14} aria-hidden="true" /> Reopen closed tab ({combo('reopenTab')})
        </button>}
        <button type="button" role="menuitem" onClick={() => {
          setShowMore(false);
          if (native) bridge.dispatch({type: 'openSettings', section: 'shortcuts'});
          else {
            setSettingsOpen(true);
            window.setTimeout(() => scrollToSettings('Shortcuts'), 80);
          }
        }}>
          <Keyboard size={14} aria-hidden="true" /> Keyboard shortcuts
        </button>
        </>}
        {moreSub === 'page' && <>
        <button type="button" role="menuitem" className="more-back" onClick={() => { moreReturn.current = 'page'; setMoreSub(null); }}>
          <ChevronLeft size={14} aria-hidden="true" /> More
        </button>
        {browser.splitId != null && <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'swapSplit'}); setShowMore(false); }}>
          <ArrowLeftRight size={14} aria-hidden="true" /> Swap split panes
        </button>}
        <button type="button" role="menuitem" disabled={isStartUrl(active.url)} onClick={() => { navigate(() => bridge.dispatch({type: 'navigate', input: 'browsella://start'})); setShowMore(false); }}>
          <Home size={14} aria-hidden="true" /> Home
        </button>
        {browser.readable && <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'openReader'}); setShowMore(false); }}>
          <BookOpen size={14} aria-hidden="true" /> Reader view <span className="more-hint">{combo('reader')}</span>
        </button>}
        {!isStartUrl(active.url) && /^https?:\/\//.test(active.url) && <button type="button" role="menuitem" onClick={() => { toggleBookmarkActive(); setShowMore(false); }}>
          <Star size={14} aria-hidden="true" className={isBookmarked ? 'bookmarked-star' : undefined} /> {isBookmarked ? 'Remove bookmark' : 'Bookmark page'} <span className="more-hint">{combo('bookmark')}</span>
        </button>}
        {!isStartUrl(active.url) && <button type="button" role="menuitem" onClick={() => { void copyText(active.url); setShowMore(false); }}>
          <Copy size={14} aria-hidden="true" /> Copy page link
        </button>}
        {(browser.zoomPercent ?? 100) !== 100 && <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'setZoom', percent: 100}); setShowMore(false); }}>
          <Search size={14} aria-hidden="true" /> Reset zoom ({browser.zoomPercent}%)
        </button>}
        <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'print'}); setShowMore(false); }}>
          <Printer size={14} aria-hidden="true" /> Print page <span className="more-hint">{combo('print')}</span>
        </button>
        {/^https?:/.test(active.url) && (() => {
          const listed = (browser.bookmarks ?? []).find(b => b.url === active.url && b.folder === 'Reading list');
          return <button type="button" role="menuitem" onClick={() => {
            if (listed) bridge.dispatch({type: 'removeBookmark', url: active.url});
            else {
              if (!(browser.bookmarks ?? []).some(b => b.url === active.url)) bridge.dispatch({type: 'toggleBookmark', url: active.url, title: tabLabel(active)});
              bridge.dispatch({type: 'editBookmark', url: active.url, folder: 'Reading list'});
            }
            setShowMore(false);
          }}>
            <BookOpen size={14} aria-hidden="true" /> {listed ? 'Remove from reading list' : 'Add to reading list'}
          </button>;
        })()}
        {!isStartUrl(active.url) && <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'savePage'}); setShowMore(false); }}>
          <Download size={14} aria-hidden="true" /> Save page as… <span className="more-hint">Ctrl+S</span>
        </button>}
        {!isStartUrl(active.url) && <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'screenshot'}); setShowMore(false); }}>
          <Camera size={14} aria-hidden="true" /> Screenshot
        </button>}
        {!appMode && <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'devTools'}); setShowMore(false); }}>
          <Code2 size={14} aria-hidden="true" /> Developer tools <span className="more-hint">F12</span>
        </button>}
        {!appMode && browser.appInstall?.state === 'error' && <p className="more-note" role="alert">{browser.appInstall.text}</p>}
        {!appMode && browser.appInstall?.state === 'warning' && <p className="more-note" role="status">{browser.appInstall.text}</p>}
        {!appMode && !isStartUrl(active.url) && /^https?:\/\//.test(active.url) && <button type="button" role="menuitem"
          disabled={browser.appInstall?.state === 'installing'} onClick={() => { bridge.dispatch({type: 'installWebApp'}); setShowMore(false); }}>
          {/* Honest labelling: a page without a usable manifest becomes an
              app from its title and icons, not a "web app" it never declared. */}
          <AppWindow size={14} aria-hidden="true" /> {browser.appInstall?.state === 'installing' ? `Installing ${browser.appInstall.text}…`
            : appInstalled ? 'Open app window' : browser.installable ? 'Install as web app' : 'Create app from this page'}
        </button>}
        </>}
        {moreSub === 'spaces' && <>
        <button type="button" role="menuitem" className="more-back" onClick={() => { moreReturn.current = 'spaces'; setMoreSub(null); }}>
          <ChevronLeft size={14} aria-hidden="true" /> More
        </button>
        <WorkspaceMenu spaces={spaceList} current={space} tabs={browser.tabs} bridge={bridge} close={() => setShowMore(false)} />
        </>}
        {moreSub === 'library' && <>
        <button type="button" role="menuitem" className="more-back" onClick={() => { moreReturn.current = 'library'; setMoreSub(null); }}>
          <ChevronLeft size={14} aria-hidden="true" /> More
        </button>
        <button type="button" role="menuitem" onClick={() => { setShowHistory(true); setShowMore(false); }}>
          <History size={14} aria-hidden="true" /> History
        </button>
        <button type="button" role="menuitem" onClick={() => { setShowBookmarks(true); setShowMore(false); }}>
          <BookmarkIcon size={14} aria-hidden="true" /> Bookmarks
        </button>
        <button type="button" role="menuitem" onClick={() => { setShowDownloads(true); setShowMore(false); }}>
          <Download size={14} aria-hidden="true" /> Downloads
        </button>
        <button type="button" role="menuitem" onClick={() => openFullPage('performance')}>
          <Gauge size={14} aria-hidden="true" /> Performance
        </button>
        </>}
      </Glass>}
      {!native && suggestions.length > 0 && !zen && <Glass id="popover-suggestions" className="omnibox-suggestions" variant="regular" role="listbox" aria-label="Omnibox suggestions"
        style={omniRect ? {left: omniRect.left / UI_SCALE, width: omniRect.width / UI_SCALE, top: omniRect.top / UI_SCALE} : undefined}>
        {suggestions.map((item, idx) => <button key={item.key} id={`suggestion-${idx}`} type="button" role="option" aria-selected={idx === omniIndex}
          data-kind={item.kind} title={item.title}
          className={idx === omniIndex || (omniIndex < 0 && idx === 0 && (item.kind === 'search' || item.key === 'complete')) ? 'suggestion active' : 'suggestion'}
          onMouseEnter={() => setOmniIndex(idx)}
          onMouseDown={event => { event.preventDefault(); item.run(); }}>
          {item.kind === 'bookmark' ? <Star size={14} aria-hidden="true" /> : item.kind === 'history' ? <History size={14} aria-hidden="true" /> : item.kind === 'tab' ? <ArrowRight size={14} aria-hidden="true" /> : <Search size={14} aria-hidden="true" />}
          <span className="suggestion-label" title={item.label}>{item.label}</span>
          <span className="suggestion-detail" title={item.detail}>{item.detail}</span>
        </button>)}
      </Glass>}
      {/* Pixels behind the card, from the shell: the glass's backdrop. */}
      {isSurface && <div className="popover-backdrop" data-glisse-backdrop="" aria-hidden="true" />}
      {/* The view opens at its full height and never resizes while typing (a
          growing view shows a blank strip); the shell shows only the card's part. */}
      {cardShown('suggestions', suggestionsPopover) && isSurface && suggestions.length > 0 && <div className="suggestions-room" aria-hidden="true" />}
      {cardShown('suggestions', suggestionsPopover) && isSurface && suggestions.length > 0 && <Glass id="popover-suggestions" className={`chrome-popover omnibox-suggestions omnibox-suggestions-card${cardClosing(suggestionsPopover) ? ' closing' : ''}`} variant="regular" role="listbox" aria-label="Omnibox suggestions" style={{position: 'fixed', '--rows': suggestions.length} as CSSProperties}>
        {suggestions.map((item, idx) => <button key={item.key} id={`suggestion-${idx}`} type="button" role="option" aria-selected={idx === omniIdx}
          data-kind={item.kind} title={item.title}
          className={idx === omniIdx || (omniIdx < 0 && idx === 0 && (item.kind === 'search' || item.key === 'complete')) ? 'suggestion active' : 'suggestion'}
          onMouseEnter={() => bridge.dispatch({type: 'omniQuery', query: browser.omni?.query ?? '', open: true, index: idx})}
          onMouseDown={event => { event.preventDefault(); bridge.dispatch({type: 'suggestionRun', index: idx}); }}>
          {item.kind === 'bookmark' ? <Star size={14} aria-hidden="true" /> : item.kind === 'history' ? <History size={14} aria-hidden="true" /> : item.kind === 'tab' ? <ArrowRight size={14} aria-hidden="true" /> : <Search size={14} aria-hidden="true" />}
          <span className="suggestion-label" title={item.label}>{item.label}</span>
          <span className="suggestion-detail" title={item.detail}>{item.detail}</span>
        </button>)}
      </Glass>}
      {cardShown('siteinfo', siteinfoPopover) && <Glass id="popover-siteinfo" className={`chrome-popover siteinfo-popover${cardClosing(siteinfoPopover) ? ' closing' : ''}`} variant="regular" role="dialog" aria-label="Site information" style={{position: 'fixed'}}>
        <div className="extensions-head"><strong>Site information</strong></div>
        {(browser.logins ?? []).map(username => <div key={username} className="setting login">
          <span>{username || 'No username'}</span>
          <Button size="sm" aria-label={`Fill login ${username}`} onClick={() => {
            bridge.dispatch({type: 'fillLogin', origin: new URL(active.url).origin, username});
            setShowSiteInfo(false);
          }}>Fill</Button>
        </div>)}
        <p className="settings-note">{active.url}</p>
        <p className="settings-note">{active.url.startsWith('https://') ? 'Secure connection (HTTPS).' : active.url.startsWith('http://') ? 'Not secure (HTTP) — this site is served over plain HTTP.' : 'Internal or non-web page.'}</p>
        <p className="settings-note">{browser.blockedRequests ?? 0} {(browser.blockedRequests ?? 0) === 1 ? 'request' : 'requests'} blocked on this page.</p>
        {(browser.blockingEnabled ?? true) && /^https?:\/\//.test(active.url) && <div className="setting">
          <span id="site-blocking">Block ads and trackers on this site</span>
          <Switch aria-labelledby="site-blocking" checked={!browser.blockingAllowedHere}
            onCheckedChange={on => bridge.dispatch({type: 'setBlockingAllowed', allowed: !on})} />
        </div>}
        {(/^https?:\/\//.test(active.url)) && <>
          {(Object.keys(SITE_PERMISSIONS) as (keyof typeof SITE_PERMISSIONS)[]).filter((kind, at) => at < 4 || browser.sitePermissions?.[kind] || shownPermissions.current.has(kind)).map(kind => {
            shownPermissions.current.add(kind);
            const current = browser.sitePermissions?.[kind] ?? null;
            return <div key={kind} className="setting">
              <span>{SITE_PERMISSIONS[kind][0]}</span>
              <span className="actions">
                {(['allow', 'deny', null] as const).map(decision => <Button key={decision ?? 'ask'} size="sm"
                  aria-pressed={current === decision}
                  onClick={() => bridge.dispatch({type: 'setSitePermission', kind, decision})}>{decision === 'allow' ? 'Allow' : decision === 'deny' ? 'Block' : 'Ask'}</Button>)}
              </span>
            </div>;
          })}
          {(Object.keys(SITE_SETTINGS) as (keyof typeof SITE_SETTINGS)[]).map(kind => {
            const allowed = (browser.sitePermissions?.[kind] ?? (SITE_SETTINGS[kind][1] ? 'allow' : 'deny')) === 'allow';
            return <div key={kind} className="setting">
              <span>{SITE_SETTINGS[kind][0]}</span>
              <span className="actions">
                {(['allow', 'deny'] as const).map(decision => <Button key={decision} size="sm" aria-pressed={allowed === (decision === 'allow')}
                  onClick={() => bridge.dispatch({type: 'setSitePermission', kind, decision})}>{decision === 'allow' ? 'Allow' : 'Block'}</Button>)}
              </span>
            </div>;
          })}
        </>}
      </Glass>}
      {ask && cardShown('ask', {present: true}) && <AskCard key={ask.id} ask={ask} closing={surfacePresence.closing} bridge={bridge} focus={autoFocus} />}
      {(() => {
        const id = isSurface ? Number(surfacePreview?.split(':')[1]) : preview?.id;
        const tab = browser.tabs.find(t => t.id === id);
        if (!tab || zen || (isSurface ? !cardShown('tabpreview', {present: true}) : native)) return null;
        return <TabPreviewCard tab={tab} active={tab.id === browser.activeId} bridge={bridge} surface={isSurface} noPicture={!!browser.performanceSaver}
          style={isSurface ? {position: 'fixed'} : {position: 'fixed', left: preview!.x / UI_SCALE, top: preview!.y / UI_SCALE}} />;
      })()}
      {menuTab && !zen && (isSurface ? cardShown('tabmenu', {present: true}) : !native) &&
        <Glass className={`tab-menu${isSurface ? ' chrome-popover' : ''}`} variant="regular" role="menu" aria-label="Tab actions"
        style={isSurface ? {position: 'fixed'} : tabMenuPos ? {left: tabMenuPos.x / UI_SCALE, top: tabMenuPos.y / UI_SCALE} : undefined}
        onKeyDown={event => {
          if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeTabMenu(true); return; }
          if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
          event.preventDefault();
          const items = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('button')];
          const index = items.indexOf(document.activeElement as HTMLElement);
          const next = event.key === 'ArrowDown'
            ? items[(index + 1) % items.length]
            : items[(index - 1 + items.length) % items.length];
          next?.focus();
        }}>
        <button type="button" role="menuitem" onClick={() => { pinTab(menuTab); closeTabMenu(true); }}>
          {menuTab.pinned ? 'Unpin tab' : 'Pin tab'}
        </button>
        <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'setMuted', id: menuTab.id, muted: !menuTab.muted}); closeTabMenu(true); }}>
          {menuTab.muted ? 'Unmute tab' : 'Mute tab'}
        </button>
        <button type="button" role="menuitem" onClick={() => { navigate(() => bridge.dispatch({type: 'duplicateTab', id: menuTab.id})); closeTabMenu(); }}>
          Duplicate tab
        </button>
        {!menuTab.pinned && <TabGroupMenu tab={menuTab} groups={(browser.groups ?? []).filter(g => orderedTabs.some(t => t.group === g.id))} bridge={bridge} close={() => closeTabMenu(true)} />}
        {native && menuTab.id !== active.id && <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'splitView', id: menuTab.id}); closeTabMenu(); }}>
          {browser.splitId === menuTab.id ? 'Unsplit tab' : 'Split with active tab'}
        </button>}
        {spaces.length > 0 && <div className="tab-menu-group">
          {spaceList.filter(w => w.id !== (menuTab.workspace ?? 0)).map(w => <button key={w.id} type="button" role="menuitem"
            onClick={() => { navigate(() => bridge.dispatch({type: 'moveToWorkspace', tab: menuTab.id, workspace: w.id})); closeTabMenu(); }}>
            Move to {w.name}
          </button>)}
        </div>}
        {browser.canReopenClosed && <button type="button" role="menuitem" onClick={() => { navigate(() => bridge.dispatch({type: 'reopenClosedTab'})); closeTabMenu(); }}>
          Reopen closed tab
        </button>}
        <div className="tab-menu-group">
          {orderedTabs.length > 1 && <button type="button" role="menuitem" onClick={() => { navigate(() => bridge.dispatch({type: 'closeOthers', id: menuTab.id})); closeTabMenu(); }}>
            Close other tabs
          </button>}
          <button type="button" role="menuitem" onClick={() => { navigate(() => bridge.dispatch({type: 'close', id: menuTab.id})); closeTabMenu(); }}>
            Close tab
          </button>
        </div>
      </Glass>}
      {finding && !native && <Glass className="find-bar" variant="regular" role="search">
        {findBody()}
      </Glass>}
      {active.crashed && !native && <Glass className="chrome-prompt" variant="regular" role="alert" aria-label="Page stopped working">
        <span>This page stopped working.</span>
        <Button size="sm" onClick={() => bridge.dispatch({type: 'reload'})}>Reload</Button>
      </Glass>}
      {/* Always present, so screen readers announce a prompt when its text arrives. */}
      <div className="visually-hidden" role="status" aria-live="polite">{permission ? `${permission.origin} asks for permission: ${permission.kind}. Choose Allow or Block.` : ''}</div>
      {permission && !(native && permission.card) && <Glass className="chrome-prompt" variant="regular" role="region" aria-label="Site permission">
        <span><strong>{permission.origin}</strong> wants to {permissionText(permission.kind)}.</span>
        <Button size="sm" onClick={() => bridge.dispatch({type: 'resolvePermission', id: permission.id, allow: false})}>Block</Button>
        <Button size="sm" onClick={() => bridge.dispatch({type: 'resolvePermission', id: permission.id, allow: true})}>Allow</Button>
      </Glass>}
      {cardShown('extensions', extensionsPopover) && <Glass id="popover-extensions" className={`chrome-popover download-list${cardClosing(extensionsPopover) ? ' closing' : ''}`} variant="regular" role="region" aria-label="Extensions" style={{position: 'fixed'}}>
        <div className="extensions-head">
          <strong>Extensions</strong>
          <div className="actions">
            {browser.extensionsDir && <Button size="sm" onClick={() => bridge.dispatch({type: 'openExtensionsDir'})}>Show extensions folder</Button>}
            <Button size="sm" onClick={() => {
              setShowExtensions(false);
              navigate(() => {
                bridge.dispatch({type: 'newTabAt'});
                bridge.dispatch({type: 'navigate', input: 'https://chromewebstore.google.com/'});
              });
            }}>Web Store</Button>
            <Button size="sm" onClick={() => {
              setShowExtensions(false);
              if (native) bridge.dispatch({type: 'openSettings', section: 'extensions'});
              else setSettingsOpen(true);
            }}>Settings</Button>
          </div>
        </div>
        {extensionInstallBox()}
        {browser.extensions && browser.extensions.length > 0 ? <ul>
          {[...browser.extensions].sort((a, b) => Number(b.pinned) - Number(a.pinned)).map(ext => <li key={ext.dir} className={ext.enabled ? undefined : 'ext-disabled'}>
            <button type="button" className={`ext-item-btn${(ext.popup || ext.options) && ext.enabled && ext.loaded ? '' : ' ext-row-inert'}`} title={`${ext.name}${ext.version ? ` v${ext.version}` : ''} — ${ext.dir}${(ext.popup || ext.options) && ext.enabled && ext.loaded ? '' : ' — ' + (ext.enabled && !ext.loaded ? 'Loads after restart' : 'Unavailable')}`}
              disabled={!(ext.popup || ext.options) || !ext.enabled || !ext.loaded}
              onClick={() => {
                if (ext.popup && ext.enabled && ext.loaded) {
                  setShowExtensions(false);
                  setExtPopupDir(ext.dir);
                  bridge.dispatch({type: 'openExtensionPopup', dir: ext.dir});
                } else if (ext.options && ext.enabled && ext.loaded) {
                  setShowExtensions(false);
                  bridge.dispatch({type: 'openExtensionOptions', dir: ext.dir});
                }
              }}>
              {ext.icon ? <img src={ext.icon} alt="" className="ext-icon" onError={event => { event.currentTarget.style.display = 'none'; }} /> : <Puzzle size={16} aria-hidden="true" />}
              <span>{ext.name}{ext.version ? ` v${ext.version}` : ''}</span>
            </button>
            <div className="actions">
              {ext.options && ext.enabled && ext.loaded &&
                <Button size="sm" onClick={() => { setShowExtensions(false); bridge.dispatch({type: 'openExtensionOptions', dir: ext.dir}); }}>Options</Button>}
              {ext.unapproved
                ? <span className="ext-unapproved" title="This install still needs its permissions review. Remove it and reinstall from the Web Store to enable it.">Needs permission review</span>
                : <Button size="sm" aria-label={`${ext.enabled ? 'Disable' : 'Enable'} ${ext.name}`}
                    onClick={() => bridge.dispatch({type: 'setExtensionEnabled', dir: ext.dir, enabled: !ext.enabled})}>
                    {ext.enabled ? 'Disable' : 'Enable'}
                  </Button>}
              <Button size="sm" aria-label={`${ext.pinned ? 'Unpin' : 'Pin'} ${ext.name}`}
                onClick={() => bridge.dispatch({type: 'pinExtension', dir: ext.dir, pinned: !ext.pinned})}>
                {ext.pinned ? 'Unpin' : 'Pin'}
              </Button>
              <Button size="sm" aria-label={`Remove ${ext.name}`}
                {...confirmAction(`remove-ext-${ext.dir}`, 'Remove', () => bridge.dispatch({type: 'removeExtension', dir: ext.dir}), 'Delete files?')} />
            </div>
          </li>)}
        </ul> : <p className="page-empty">No extensions installed yet. Install one from the Web Store or an unpacked folder below.</p>}
        <p className="ext-form-label">From the Web Store</p>
        <form className="setting-form ext-inline-form" onSubmit={event => {
          event.preventDefault();
          const form = event.currentTarget as HTMLFormElement;
          const input = form.querySelector('input')!;
          const id = chromeWebStoreId(input.value);
          if (!id) { setWebStoreError('Paste a Chrome Web Store URL or 32-letter extension id.'); return; }
          setWebStoreError('');
          bridge.dispatch({type: 'installWebStoreExtension', id});
          openFullPage('extensions');
          input.value = '';
        }}>
          <input className="dir-input" aria-label="Install Web Store extension" placeholder="Web Store URL or ID" maxLength={512} />
          <Button size="sm" type="submit">Install from Web Store</Button>
        </form>
        {webStoreError && <p className="settings-note settings-error" role="alert">{webStoreError}</p>}
        <p className="ext-form-label">Unpacked folder</p>
        <form className="setting-form ext-inline-form" onSubmit={event => {
          event.preventDefault();
          const input = (event.currentTarget as HTMLFormElement).querySelector('input')!;
          const dir = input.value.trim();
          if (!dir) { setExtPathError(''); return; }
          if (!dir.startsWith('/')) { setExtPathError('Use an absolute path to the extension folder.'); return; }
          setExtPathError('');
          // Keep the typed path until the extension appears in the list:
          // an unaccepted path must not silently vanish.
          bridge.dispatch({type: 'addExtension', dir});
        }}>
          <input className="dir-input" aria-label="Add unpacked extension directory" placeholder="/absolute/path/to/unpacked-extension" maxLength={512} />
          <Button size="sm" type="submit">Install unpacked</Button>
        </form>
        {extPathError ? <p className="settings-note settings-error" role="alert">{extPathError}</p>
          : <p className="settings-note">Paste an absolute path to a folder containing manifest.json.</p>}
        {browser.needsRestart && browser.extensionInstall?.stage !== 'done' && <div className="ext-restart-banner" role="status">
          <span>Restart Browsella to apply extension changes.</span>
          <Button size="sm" onClick={() => bridge.dispatch({type: 'restart'})}>Restart Browsella</Button>
        </div>}
      </Glass>}
      {cardShown('bookmarks', bookmarksPopover) && <Glass id="popover-bookmarks" className={`chrome-popover download-list${cardClosing(bookmarksPopover) ? ' closing' : ''}`} variant="regular" role="region" aria-label="Bookmarks" style={{position: 'fixed'}}>
        <div className="extensions-head">
          <strong>Bookmarks</strong>
          <Button size="sm" onClick={() => openFullPage('bookmarks')}>Show all</Button>
        </div>
        {!browser.bookmarks?.length ? <p className="page-empty">No bookmarks yet — open a website, then click the star at the right end of the address bar to bookmark it.</p> :
        <ul>{browser.bookmarks.map(item => <li key={item.url}>
          <button type="button" className={`history-link${item.title ? '' : ' rtl-link'}`} title={item.url} onClick={() => {
            navigate(() => bridge.dispatch({type: 'navigate', input: item.url}));
            setShowBookmarks(false);
          }}>{item.title || item.url}</button>
          <button type="button" className={armedDelete === `bm:${item.url}` ? 'dl-copy armed' : 'dl-copy'}
            aria-label={armedDelete === `bm:${item.url}` ? `Click again to remove ${item.title || item.url}` : `Remove bookmark ${item.title || item.url}`}
            title={armedDelete === `bm:${item.url}` ? 'Click again to remove' : 'Remove bookmark'}
            onClick={() => armDelete(`bm:${item.url}`, () => bridge.dispatch({type: 'removeBookmark', url: item.url}))}><X aria-hidden="true" /></button>
        </li>)}</ul>}
      </Glass>}
      {isSurface && cardShown('find', findPopover) && <Glass id="popover-find" className={`chrome-popover find-card${cardClosing(findPopover) ? ' closing' : ''}`} variant="regular" role="search" aria-label="Find in page" style={{position: 'fixed'}}>
        {findBody()}
      </Glass>}
      {cardShown('history', historyPopover) && <Glass className={`chrome-popover download-list${cardClosing(historyPopover) ? ' closing' : ''}`} variant="regular" role="region" aria-label="Browsing history" style={{position: 'fixed'}}>
        <div className="extensions-head">
          <strong>History</strong>
          <div className="actions">
            <Button size="sm" onClick={() => openFullPage('history')}>Show all</Button>
            <Button size="sm" disabled={!browser.history?.length}
              {...confirmAction('clear-history-popover', 'Clear', () => bridge.dispatch({type: 'clearHistory'}))} />
          </div>
        </div>
        {!browser.history?.length && <p className="settings-note">No browsing history yet — sites you visit will appear here.</p>}
        <ul>{browser.history?.map(visit => <li key={visit.url}>
          <button type="button" className="history-link" title={visit.title ? `${visit.title} — ${visit.url}` : visit.url} onClick={() => {
            navigate(() => bridge.dispatch({type: 'navigate', input: visit.url}));
            setShowHistory(false);
          }}>{visit.title || visit.url}</button>
        </li>)}</ul>
      </Glass>}
      {cardShown('downloads', downloadsPopover) && <Glass id="popover-downloads" className={`chrome-popover download-list${cardClosing(downloadsPopover) ? ' closing' : ''}`} variant="regular" role="region" aria-label="Downloads" style={{position: 'fixed'}}>
        <div className="extensions-head">
          <strong>Downloads</strong>
          <div className="actions">
            <Button size="sm" onClick={() => openFullPage('downloads')}>Show all</Button>
            <Button size="sm" disabled={!browser.downloads?.length}
              {...confirmAction('clear-downloads', 'Clear', () => bridge.dispatch({type: 'clearDownloads'}))} />
          </div>
        </div>
        {!browser.downloads?.length && <p className="page-empty">No downloads yet.</p>}
        <ul>{browser.downloads?.map(item => <li key={item.id}>
          <span className="dl-text">
            <span className="dl-name" title={item.url ? `${item.name} — ${item.url}` : item.name}>{item.name}</span>
            <span className={`dl-state${item.state === 'failed' ? ' dl-state-failed' : ''}`} title={dlStateLabel(item)}>{dlStateLabel(item)}</span>
          </span>
          <span className="dl-actions"><DownloadActions item={item} bridge={bridge} copy={copyText} /></span>
        </li>)}</ul>
      </Glass>}
    </header>
    <div className="workspace" data-settings={tallPage ? 'true' : 'false'}>
      {tallPage && backgroundLayer}
      {fullPage ? <main className="settings-page full-page" aria-label={fullPage}>
        <div className="settings-header">
          <div className="settings-title">
            <button type="button" className="settings-back" aria-label="Back to browser" title="Back to browser" onClick={() => setFullPage(null)}>
              <ChevronLeft size={16} aria-hidden="true" /><span>Back</span>
            </button>
            <h1>{fullPage === 'history' ? 'History' : fullPage === 'downloads' ? 'Downloads' : fullPage === 'bookmarks' ? 'Bookmarks' : fullPage === 'performance' ? 'Performance' : 'Extensions'}</h1>
          </div>
          {fullPage === 'extensions' && <div className="actions">
            {browser.extensionsDir && <Button size="sm" onClick={() => bridge.dispatch({type: 'openExtensionsDir'})}>Show extensions folder</Button>}
            <Button size="sm" onClick={() => {
              navigate(() => {
                bridge.dispatch({type: 'newTabAt'});
                bridge.dispatch({type: 'navigate', input: 'https://chromewebstore.google.com/'});
              });
            }}>Chrome Web Store</Button>
          </div>}
        </div>
        {fullPage === 'extensions' ? extensionsSection(false) : fullPage === 'performance' ? <PerformancePage bridge={bridge} tabs={browser.tabs} /> : <LibraryPage key={fullPage} page={fullPage} browser={browser} bridge={bridge}
          open={url => { setFullPage(null); navigate(() => bridge.dispatch({type: 'navigate', input: url})); }} copy={copyText}
          confirmAction={confirmAction} armedDelete={armedDelete} armDelete={armDelete}
          isBookmarked={isBookmarked} onToggleBookmark={isStartUrl(active.url) ? undefined : toggleBookmarkActive} />}
      </main> : !settings && setupOpen ? <SetupPage steps={setupSteps} onDone={finishSetup} />
      : settings ? <main className="settings-page v2" aria-label="Settings">
          <div className="settings-header">
            <div className="settings-title">
              <button type="button" className="settings-back" aria-label="Back to browser" title="Back to browser" onClick={() => setSettingsOpen(false)}>
                <ChevronLeft size={16} aria-hidden="true" /><span>Back</span>
              </button>
              <h1>Settings</h1>
            </div>
          </div>
          <div className="settings-layout" data-empty={settingsEmpty}>
            <nav className="settings-nav" aria-label="Settings sections"
              // In a narrow window the list is one row: a vertical wheel scrolls it sideways, like the tabs.
              onWheel={event => { if (!event.ctrlKey && !event.deltaX) event.currentTarget.scrollLeft += event.deltaY; }}>
              {SETTINGS_NAV.map(label => <button type="button" key={label}
                aria-current={settingsNav === label ? 'true' : undefined}
                onClick={() => scrollToSettings(label)}>{label}</button>)}
            </nav>
            <ScrollArea ref={settingsScroll} foot={80} className="settings-scroll" onScroll={event => {
              const el = event.currentTarget;
              const top = el.getBoundingClientRect().top + 14 * UI_SCALE;
              if (performance.now() - settingsNavClickAt.current < 400) return;
              let current = '';
              // At the very bottom the last sections can't reach the top line: pick the last one.
              const atEnd = el.scrollTop + el.clientHeight >= el.scrollHeight - 2;
              el.querySelectorAll<HTMLElement>('.settings-section').forEach(section => {
                if (!section.hidden && (atEnd || section.getBoundingClientRect().top <= top)) current = section.getAttribute('aria-label') ?? current;
              });
              if (current && (SETTINGS_NAV as readonly string[]).includes(current)) setSettingsNav(current);
            }}>
              <div className="settings-content">
                {settingsContent()}
                {settingsEmpty && <p className="settings-empty" role="status">No settings match “{settingsQuery.trim()}”.</p>}
              </div>
            </ScrollArea>
          </div>
        <SearchField ref={settingsSearch} className="settings-search" size="lg"
          aria-label="Search settings" placeholder="Search settings" autoComplete="off"
          value={settingsQuery} onValueChange={searchSettings}
          onKeyDown={event => {
            if (event.key === 'Escape' && settingsQuery) {
              event.preventDefault();
              event.stopPropagation();
              searchSettings('');
            }
          }} />
      </main> : <>
        {!native && (reader && browser.readable ? <ReaderDisplay article={article} appTheme={theme} /> : <main className="page">
          {isStartUrl(active.url) ? <section className="landing hero">
            {backgroundLayer}
            <div className="hero-clock">
              <div className="clock-time">{now.toLocaleTimeString([], {hour: '2-digit', minute: '2-digit'})}</div>
              <div className="clock-date">{now.toLocaleDateString([], {weekday: 'long', month: 'long', day: 'numeric'})}</div>
            </div>
            <img className="landing-logo" src="logo.png" alt="" />
            <h1 className="landing-wordmark">Browsella</h1>
            <p className="landing-tagline">A calm, private browser.</p>
            <div className="landing-search-hint">
              <Search size={16} aria-hidden="true" />
              <span>Search or enter a website</span>
              <span className="quick-hint" style={{marginLeft: 'auto'}}><kbd>Ctrl</kbd> <kbd>L</kbd></span>
            </div>
            <div className="quick-grid">
              {quickLinks.map(link => <button type="button" key={link.url} className="quick-tile"
                title={link.url} onClick={() => navigate(() => bridge.dispatch({type: 'navigate', input: link.url}))}>
                <span className="quick-letter" aria-hidden="true">{(link.title || link.url).charAt(0).toUpperCase()}</span>
                <span>{link.title}</span>
              </button>)}
              <button type="button" className="quick-tile"
                onClick={() => navigate(() => bridge.dispatch({type: 'navigate', input: 'https://fieldnotes.example/the-tidal-forest'}))}>
                <span className="quick-letter" aria-hidden="true"><BookOpen size={14} /></span>
                <span>Reader demo</span>
              </button>
            </div>
            <p className="quick-hint">Type in the address bar above to search or open a site.</p>
          </section> : browser.readable ? <article className="sample">
            <p className="source">Field Notes</p><h1>The tidal forest</h1><p className="byline">Maya Chen</p>
            <p>At low tide, a narrow path crosses the eelgrass meadow. On winter mornings the water is clear enough to follow the marks left by crabs as they slip back into the channels.</p>
            <p>These shallow forests slow waves, shelter young fish, and hold carbon in roots threaded through the mud. Each incoming tide reshapes the quiet network of channels along the shore.</p>
          </article> : <section className="landing"><h1>Navigation preview</h1><p>{active.url}</p></section>}
        </main>)}
      </>}
    </div>
    </div>
  </div>;
}

// Browser UI size relative to the desktop scale: Chrome-like 34px tabs and
// 32px controls instead of the 28/26px design units. CSS zoom keeps every
// getBoundingClientRect() in device-independent px, which is what the shell
// lays out with; only CSS-derived lengths sent to it are scaled (see fit).
document.documentElement.style.setProperty('zoom', 'var(--ui-scale)');
scaleBreakpoints(UI_SCALE);
document.documentElement.style.setProperty('--ui-scale', String(UI_SCALE));
const surface: 'chrome' | 'popover' = document.documentElement.dataset.surface === 'popover' ? 'popover' : 'chrome';
const native = typeof window.cefQuery === 'function'
  && (location.href === 'browsella://chrome/' || location.href.startsWith('browsella://popover/'));
bindGlisseTheme();
if (native) noPageMenu();
createRoot(document.getElementById('root')!).render(
  <App bridge={native ? createCefBridge() : createMockBridge()} native={native} surface={surface} />);

/** More → Workspaces: switch, add, and rename or remove the one on screen. */
function WorkspaceMenu({spaces, current, tabs, bridge, close}: {spaces: readonly Workspace[]; current: number; tabs: readonly Tab[]; bridge: BrowserBridge; close: () => void}) {
  const [armed, setArmed] = useState(false);
  const field = (label: string, value: string, submit: (name: string) => void) =>
    <input key={label} className="tab-group-input" aria-label={label} placeholder={label} maxLength={40} defaultValue={value} spellCheck={false}
      onKeyDown={event => {
        if (event.key === 'Escape') return;
        event.stopPropagation(); // arrows move the caret here, not the menu
        const name = event.currentTarget.value.trim();
        if (event.key === 'Enter' && name) { event.preventDefault(); submit(name); close(); }
      }} />;
  return <>
    {spaces.map(w => <button key={w.id} type="button" role="menuitemradio" aria-checked={w.id === current}
      onClick={() => { bridge.dispatch({type: 'switchWorkspace', id: w.id}); close(); }}>
      {w.id === current ? <Check size={14} aria-hidden="true" /> : <Layers size={14} aria-hidden="true" />} {w.name}
      <span className="more-hint">{tabs.filter(tab => (tab.workspace ?? 0) === w.id).length}</span>
    </button>)}
    <div className="more-group" role="presentation" />
    {current !== 0 && field('Rename this workspace', spaces.find(w => w.id === current)?.name ?? '', name => bridge.dispatch({type: 'renameWorkspace', id: current, name}))}
    {spaces.length <= 16 && field('New workspace name', '', name => bridge.dispatch({type: 'newWorkspace', name}))}
    {/* Two clicks, like the other removals: the first only asks. */}
    {current !== 0 && <button type="button" role="menuitem" className={armed ? 'armed' : undefined}
      onClick={() => { if (!armed) { setArmed(true); return; } bridge.dispatch({type: 'deleteWorkspace', id: current}); close(); }}>
      <X size={14} aria-hidden="true" /> {armed ? 'Click again to remove' : 'Remove (tabs move to Main)'}
    </button>}
  </>;
}

/** The tab menu's group part: join a group, or name, colour and manage the tab's own. */
function TabGroupMenu({tab, groups, bridge, close}: {tab: Tab; groups: readonly TabGroup[]; bridge: BrowserBridge; close: () => void}) {
  const group = groups.find(g => g.id === tab.group);
  if (!group) return <div className="tab-menu-group">
    {/* Stays open: the new group's name field appears here. */}
    <button type="button" role="menuitem" onClick={() => bridge.dispatch({type: 'newGroup', id: tab.id})}>Add to new group</button>
    {groups.slice(0, 8).map(g => <button key={g.id} type="button" role="menuitem" className="tab-menu-join" data-color={g.color}
      onClick={() => { bridge.dispatch({type: 'setGroup', id: tab.id, group: g.id}); close(); }}>
      <span className="tab-group-dot" aria-hidden="true" />Add to {groupLabel(g)}
    </button>)}
  </div>;
  const rename = (name: string) => { if (name.trim() !== group.name) bridge.dispatch({type: 'updateGroup', group: group.id, name}); };
  return <div className="tab-menu-group tab-group-editor" data-color={group.color}>
    <input key={group.id} className="tab-group-input" aria-label="Group name" placeholder="Name this group" maxLength={40}
      defaultValue={group.name} autoFocus={!group.name} spellCheck={false}
      // Enter renames through the blur, once: closing the menu blurs the field too.
      onKeyDown={event => { if (event.key === 'Enter') { event.preventDefault(); event.currentTarget.blur(); close(); } }}
      onBlur={event => rename(event.currentTarget.value)} />
    <div className="tab-group-colors" role="radiogroup" aria-label="Group colour">
      {GROUP_COLORS.map(color => <button key={color} type="button" role="radio" className="tab-group-swatch" data-color={color}
        aria-checked={group.color === color} aria-label={color[0].toUpperCase() + color.slice(1)} title={color[0].toUpperCase() + color.slice(1)}
        onClick={() => bridge.dispatch({type: 'updateGroup', group: group.id, color})} />)}
    </div>
    <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'updateGroup', group: group.id, collapsed: !group.collapsed}); close(); }}>
      {group.collapsed ? 'Expand group' : 'Collapse group'}
    </button>
    <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'setGroup', id: tab.id}); close(); }}>Remove from group</button>
    <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'ungroup', group: group.id}); close(); }}>Ungroup</button>
    <button type="button" role="menuitem" onClick={() => { bridge.dispatch({type: 'closeGroup', group: group.id}); close(); }}>Close group</button>
  </div>;
}
