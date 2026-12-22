// SPDX-License-Identifier: GPL-3.0-or-later
/** What each site permission lets a site do, as the prompt says it. The shell knows the same kinds (`permission_setting`). */
export const SITE_PERMISSIONS = {
  notifications: ['Notifications', 'send you notifications'],
  location: ['Location', 'know your location'],
  camera: ['Camera', 'use your camera'],
  microphone: ['Microphone', 'use your microphone'],
  clipboard: ['Clipboard', 'read what you copied'],
  downloads: ['Several downloads', 'download several files'],
  midi: ['MIDI devices', 'control and reprogram your MIDI devices'],
  fonts: ['Fonts', 'see the fonts on your computer'],
  windows: ['Window placement', 'place windows on all your screens'],
  idle: ['Activity', 'know when you are away from your computer'],
  keyboard: ['Keyboard capture', 'capture all keyboard shortcuts'],
  pointer: ['Pointer capture', 'hide and capture your pointer'],
  network: ['Local network', 'reach other devices on your network'],
  computer: ['Apps on this computer', 'reach other apps and services on this computer'],
} as const;
/** Per-site switches with no prompt: allowed or blocked, default when unset. */
export const SITE_SETTINGS = {
  cookies: ['Cookies', true],
  javascript: ['JavaScript', true],
  sound: ['Sound', true],
  popups: ['Pop-ups', false],
} as const;
export type SitePermissionKind = keyof typeof SITE_PERMISSIONS | keyof typeof SITE_SETTINGS;
/** A page dialog or page menu the shell wants drawn and answered. */
export type Ask = { id: number } & (
  | { type: 'alert' | 'confirm' | 'prompt'; site: string; text: string; value: string }
  | { type: 'leave'; downloads?: number } | { type: 'reload' } | { type: 'repost' } | { type: 'hung' } | { type: 'crashed' }
  /** Something Browsella itself has to say (native Wayland didn't start): OK only. */
  | { type: 'notice'; title: string; text: string }
  /** A site or proxy asks for a username and password (HTTP authentication). */
  | { type: 'signIn'; site: string; realm: string | null; proxy: boolean }
  /** A page wants to open a link in another app (mailto: and the like): ok with item 1 opens it. */
  | { type: 'external'; site: string; scheme: string; app?: string }
  | { type: 'savePassword'; site: string; username: string; stored?: string; update?: boolean }
  /** A site asks for a permission: item 1 allows, item 0 blocks. */
  | { type: 'permission'; origin: string; kind: string }
  /** A sign-in page with saved logins: answer item N fills usernames[N-1]. */
  | { type: 'fillPassword'; site: string; usernames: readonly string[] }
  | { type: 'menu'; items: readonly ({ id: number; label: string; enabled: boolean } | null)[] });

export type PopoverKind = 'more' | 'extensions' | 'bookmarks' | 'history' | 'downloads' | 'suggestions' | 'siteinfo' | 'find'
  | `tabmenu:${number}:${number}:${number}` | `tabpreview:${number}:${number}:${number}` | `ask:${string}`;
/** A menu that any toolbar press closes, the empty tab strip included. Not questions, Find or hover previews. */
export const menuCard = (kind: PopoverKind | null): boolean =>
  kind !== null && kind !== 'find' && !kind.startsWith('tabpreview:') && !kind.startsWith('ask:');
export interface Tab {
  id: number;
  url: string;
  /** Where the user just sent the tab, until a page arrives. */
  pendingUrl?: string | null;
  title?: string;
  pinned?: boolean;
  muted?: boolean;
  /** Background tab frozen by the shell (page lifecycle "frozen"). */
  frozen?: boolean;
  loading?: boolean;
  favicon?: string | null;
  failedUrl?: string | null;
  /** The page's process ended; it shows its last picture until reloaded. */
  crashed?: boolean;
  /** Id of the tab group this tab is in. */
  group?: number | null;
  /** Id of its workspace (0 or absent: the main one). */
  workspace?: number;
}

/** A named set of tabs. The main one (id 0) is not listed. */
export interface Workspace { id: number; name: string; }

export const GROUP_COLORS = ['grey', 'blue', 'red', 'yellow', 'green', 'pink', 'purple', 'cyan', 'orange'] as const;
export interface TabGroup {
  id: number;
  name: string;
  color: typeof GROUP_COLORS[number];
  collapsed: boolean;
}

export interface Bookmark {
  url: string;
  title: string;
  /** Folder name; absent when not filed. */
  folder?: string;
}

export interface ExtensionInfo {
  dir: string;
  id?: string;
  name: string;
  version: string;
  icon?: string | null;
  popup?: string | null;
  options?: string | null;
  permissions?: readonly string[];
  pinned: boolean;
  enabled: boolean;
  loaded: boolean;
  unapproved?: boolean;
}

export interface ExtensionInstallProgress {
  id: string;
  name: string;
  icon?: string | null;
  stage: 'downloading' | 'verifying' | 'unpacking' | 'permissions' | 'done' | 'failed' | 'cancelled';
  receivedBytes: number;
  totalBytes?: number | null;
  error?: string | null;
  permissions: readonly string[];
  dir?: string | null;
}

export interface BrowserState {
  tabs: readonly Tab[];
  groups?: readonly TabGroup[];
  workspaces?: readonly Workspace[];
  /** The workspace on screen (0: the main one). */
  workspace?: number;
  activeId: number;
  canGoBack: boolean;
  canGoForward: boolean;
  readable: boolean;
  customFrame?: boolean;
  maximized?: boolean;
  zoomPercent?: number;
  findMatches?: readonly [number, number] | null;
  /** `card`: shown as a card in the popover layer, so the toolbar bar stays hidden. */
  permission?: { id: string; origin: string; kind: string; card?: boolean } | null;
  ask?: Ask | null;
  blockingEnabled?: boolean;
  /** Minutes a background tab stays hidden before it is frozen; 0 = never. */
  tabFreezeMinutes?: number;
  /** Performance-saving mode: sooner freezing, no hover pictures, plain surfaces. */
  performanceSaver?: boolean;
  /** Settings turned saving and filling passwords off. */
  passwordManagerOff?: boolean;
  /** The toolbar's Reduce glass, for the cards: they cannot read its storage. */
  reduceGlass?: boolean;
  /** Sites never frozen (hosts; each covers its subdomains). */
  tabFreezeExclusions?: readonly string[];
  omni?: { query: string; open: boolean; index: number };
  blockedRequests?: number;
  history?: readonly {url: string; title?: string | null; count?: number; at?: number}[];
  bookmarks?: readonly Bookmark[];
  extensions?: readonly ExtensionInfo[];
  extensionInstall?: ExtensionInstallProgress | null;
  needsRestart?: boolean;
  extensionsDir?: string | null;
  canReopenClosed?: boolean;
  splitId?: number | null;
  isPrivate?: boolean;
  downloads?: readonly { id: number; name: string; url?: string; state: string; percent: number; isPdf?: boolean; hasPath?: boolean;
    received?: number; total?: number; /** bytes per second */ speed?: number; reason?: string | null }[];
  askWhereToSave?: boolean;
  blockedTotal?: number;
  blockingAllowedHere?: boolean;
  blockingAllowedSites?: readonly string[];
  customFilters?: string;
  downloadsDir?: string | null;
  importSources?: readonly {id: string; label: string; bookmarks: boolean; history: boolean}[];
  importResult?: string | null;
  shortcuts?: Record<string, string>;
  startShortcuts?: readonly Bookmark[];
  extPopupOpen?: boolean;
  extPopupDir?: string | null;
  readerOpenTab?: number | null;
  /** The tab on screen plays a video (or has one in picture-in-picture). */
  pictureInPicture?: boolean;
  /** Page links a web app manifest (adaptive Install app button). */
  installable?: boolean;
  /** Page looks like an article (adaptive Reader button). */
  article?: boolean;
  appName?: string | null;
  appIcon?: string | null;
  webApps?: readonly {slug: string; name: string; url: string; scope?: string}[];
  /** Last web-app install outcome reported by the shell. */
  appInstall?: {state: 'installing' | 'installed' | 'warning' | 'error'; text: string} | null;
  /** Saved logins, names only (Settings asks for them); a password comes only from revealPassword. */
  passwords?: readonly {origin: string; username: string}[];
  neverSave?: readonly string[];
  /** keyring: encrypted with a key in the system keyring; no-keyring / keyring-locked: this session only. */
  passwordStore?: 'keyring' | 'no-keyring' | 'keyring-locked' | 'unavailable';
  /** The keyring is being tried again (`reopenVault`). */
  passwordStoreBusy?: boolean;
  /** Usernames saved for the active https site (never the passwords). */
  logins?: readonly string[];
  sitePermissions?: Partial<Record<SitePermissionKind, string | null>>;
  restoreTabs?: boolean;
  autoUpdate?: boolean;
  /** Settings → Use native Wayland, as stored; `wayland` is what this run uses. */
  nativeWayland?: boolean;
  wayland?: boolean;
  /** The desktop session is Wayland (the switch does nothing on X11). */
  waylandSession?: boolean;
  /** `--ozone-platform` on the command line chose the platform for this run. */
  platformForced?: boolean;
  waylandFailed?: boolean;
}

export type BrowserCommand =
  | { type: 'state' | 'newTab' | 'back' | 'forward' | 'reload' | 'stop' | 'minimizeWindow' | 'toggleMaximizeWindow' | 'closeWindow' | 'stopFind' | 'clearHistory' | 'openReader' | 'reopenClosedTab' | 'print' | 'devTools' | 'savePage' | 'screenshot' | 'clearDownloads' | 'swapSplit' | 'newPrivateWindow' | 'clearBrowsingData' | 'openExtensionsDir' | 'installWebApp' }
  | { type: 'splitView'; id?: number }
  | { type: 'setTheme'; theme: string }
  | { type: 'tabMenu'; open: boolean }
  | { type: 'setAppearanceVars'; vars: Record<string, string> }
  | { type: 'setStartAppearance'; appearance: {background: string; image: string; filter: string; size: string; position: string; overlay: number; searchAction: string; searchParam: string} }
  | { type: 'setStartShortcuts'; shortcuts: {url: string; title: string}[] }
  | { type: 'setStartGeometry'; size: string; position: string }
  | { type: 'chromeFocus'; owned: boolean }
  /** Gives the page the keyboard; does nothing if another tab is on screen by now (`activate` would switch back). */
  | { type: 'focusPage'; id: number }
  | { type: 'activate' | 'close' | 'duplicateTab' | 'closeOthers' | 'openDownload' | 'revealDownload' | 'endTab'; id: number }
  | { type: 'setMuted'; id: number; muted: boolean }
  | { type: 'addExtension' | 'removeExtension' | 'openExtensionOptions'; dir: string }
  | { type: 'approveExtensionInstall'; dir: string; restart?: boolean }
  | { type: 'pinExtension'; dir: string; pinned: boolean }
  | { type: 'setExtensionEnabled'; dir: string; enabled: boolean }
  | { type: 'warmExtensionPopup'; dir: string }
  | { type: 'openExtensionPopup'; dir: string; x?: number; y?: number }
  | { type: 'closeExtensionPopup' | 'cancelExtensionInstall' | 'dismissExtensionInstall' | 'restart' }
  | { type: 'removeWebApp'; slug: string }
  | { type: 'getPasswords' }
  /** A password was just copied: it leaves the clipboard after 30 s, unless something else was copied since. */
  | { type: 'clearCopiedPassword' }
  | { type: 'reopenVault'; fresh: boolean }
  | { type: 'fillLogin'; origin: string; username: string }
  | { type: 'setSitePermission'; kind: SitePermissionKind; decision: 'allow' | 'deny' | null }
  | { type: 'setRestoreTabs'; enabled: boolean }
  | { type: 'setAskWhereToSave'; enabled: boolean }
  | { type: 'setBlockingAllowed'; allowed: boolean; site?: string }
  | { type: 'setCustomFilters'; text: string }
  | { type: 'addPassword'; site: string; username: string; password: string }
  | { type: 'editPassword'; origin: string; username: string; newUsername?: string; password?: string }
  | { type: 'deletePassword'; origin: string; username: string }
  | { type: 'forgetNeverSave'; origin: string }
  | { type: 'pictureInPicture' }
  | { type: 'captureTab' }
  | { type: 'setAutoUpdate'; enabled: boolean }
  | { type: 'setNativeWayland'; enabled: boolean }
  | { type: 'navigate'; input: string }
  | { type: 'resize'; height: number; overlayHeight?: number; sidebarWidth?: number; sidebarRight?: boolean; /** The page follows the sidebar's edge and keeps its full width until it rests. */ sidebarSliding?: boolean }
  | { type: 'popover'; kind: PopoverKind | null }
  /** `secret`: the password typed on a sign-in card; nothing else sends one. */
  | { type: 'answer'; id: number; ok: boolean; text: string; item: number; secret?: string }
  | { type: 'popoverSize'; width: number; height: number; scale?: number; clip?: number }
  | { type: 'popoverGone' }
  | { type: 'popoverPlace'; x: number; width: number; y?: number }
  | { type: 'omniQuery'; query: string; open: boolean; index: number }
  | { type: 'suggestionRun'; index: number }
  | { type: 'focusFind' }
  | { type: 'toggleSidebar' }
  | { type: 'moveTab'; id: number; to: number }
  | { type: 'closeActive' }
  | { type: 'newGroup'; id: number }
  | { type: 'setGroup'; id: number; group?: number }
  | { type: 'updateGroup'; group: number; name?: string; color?: TabGroup['color']; collapsed?: boolean }
  | { type: 'ungroup' | 'closeGroup'; group: number }
  | { type: 'moveGroup'; group: number; to: number }
  | { type: 'newWorkspace'; name: string }
  | { type: 'switchWorkspace' | 'deleteWorkspace'; id: number }
  | { type: 'renameWorkspace'; id: number; name: string }
  | { type: 'moveToWorkspace'; tab: number; workspace: number }
  | { type: 'openSettings'; section?: string }
  | { type: 'installWebStoreExtension'; id: string }
  | { type: 'setZoom'; percent: number }
  | { type: 'setBlocking'; enabled: boolean }
  | { type: 'setTabFreezing'; minutes: number }
  | { type: 'setPerformanceSaver'; enabled: boolean }
  | { type: 'setPasswordManager'; enabled: boolean }
  | { type: 'setFreezeExclusion'; site: string; excluded: boolean }
  | { type: 'setDownloadsDir'; dir: string }
  | { type: 'find'; text: string; direction: 'initial' | 'next' | 'previous' }
  | { type: 'resolvePermission'; id: string; allow: boolean }
  | { type: 'resolveDownload'; id: number; allow: boolean }
  | { type: 'pauseDownload' | 'resumeDownload'; id: number }
  | { type: 'closeLeft' }
  | { type: 'newTabAt' }
  | { type: 'cycle'; direction: 'next' | 'prev' }
  | { type: 'pin'; id: number; pinned: boolean }
  | { type: 'setShortcuts'; bindings: Record<string, string> }
  | { type: 'toggleBookmark'; url: string; title?: string }
  | { type: 'removeBookmark'; url: string }
  | { type: 'editBookmark'; url: string; title?: string; folder?: string }
  | { type: 'moveBookmark'; url: string; by: -1 | 1 }
  | { type: 'deleteHistory'; urls: string[] }
  | { type: 'retryDownload'; url: string }
  | { type: 'openPage'; page: string }
  | { type: 'importFromBrowser'; source: string; cookies?: boolean; passwords?: boolean };

export interface PerformanceReading {
  processes: readonly {pid: number; kind: string; pssKib: number | null; rssKib: number | null; cpu: number | null}[];
  /** measured: the page has answered; jsHeapBytes stays null where it had no figure. */
  tabs: readonly {id: number; frozen: boolean; measured?: boolean; jsHeapBytes: number | null}[];
}
export interface BrowserBridge {
  snapshot(): BrowserState;
  subscribe(notify: () => void): () => void;
  dispatch(command: BrowserCommand): void;
  articleSource(): Promise<string | null>;
  /** One saved password, asked for when the user clicks Reveal or Copy. */
  revealPassword(origin: string, username: string): Promise<string | null>;
  /** The picture for tab `id`'s hover card, taken while it was last on screen. */
  tabPreview(id: number): Promise<string | null>;
  /** One reading for the Performance page (CPU shares need a previous reading). */
  performance(): Promise<PerformanceReading | null>;
}
