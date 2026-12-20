import { dlStateLabel } from '../src/download-row';
import { hexToHsl, hslToHex } from '../src/colour-field';
import { expect, test } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';
import { looksLikeUrl } from '../src/bangs';
import { menuCard } from '../src/bridge';

test('local tab state and navigation work without external requests', async ({page}) => {
  const external: string[] = [];
  await page.route('**/*', async route => {
    if (new URL(route.request().url()).hostname === '127.0.0.1') await route.continue();
    else {
      external.push(route.request().url());
      await route.abort();
    }
  });
  await page.goto('/');
  const search = page.getByRole('combobox', {name: 'Smart Search'});
  await page.getByRole('button', {name: 'New tab'}).click();
  await expect(search).toBeFocused();
  await search.fill('example.org');
  await search.press('Enter');
  await expect(page.getByRole('heading', {name: 'Navigation preview'})).toBeVisible();
  await page.getByRole('button', {name: 'Back', exact: true}).click();
  await expect(page.getByRole('heading', {name: 'Browsella', exact: true})).toBeVisible();
  await page.getByRole('button', {name: 'Forward', exact: true}).click();
  await expect(search).toHaveValue('example.org');
  await expect(page.getByRole('button', {name: 'Reader', exact: true})).toHaveCount(0);
  expect(external).toEqual([]);

  const strip = page.getByRole('navigation', {name: 'Tabs'});
  const firstWidth = await strip.locator('.tab').first().evaluate(tab => tab.getBoundingClientRect().width);
  for (let i = 0; i < 27; i++) await page.getByRole('button', {name: 'New tab'}).click();
  await expect(strip.locator('.tab')).toHaveCount(30);
  const geometry = await strip.evaluate(element => ({
    overflow: element.scrollWidth > element.clientWidth,
    firstWidth: element.firstElementChild!.getBoundingClientRect().width,
  }));
  expect(geometry.overflow).toBe(true);
  expect(geometry.firstWidth).toBeGreaterThanOrEqual(88);
  // Many tabs still close, with the strip scrolling rather than squishing tabs.
  await expect(strip.locator('.tab-close').first()).toBeVisible();
  await strip.locator('.tab-close').first().click();
  await expect(strip.locator('.tab')).toHaveCount(29);
});

test('Reader opens by keyboard, extracts content, and follows app theme', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings'}).click();
  await page.getByRole('group', {name: 'Theme'}).getByRole('button', {name: /^Sepia/}).click();
  await page.getByRole('button', {name: 'Back to browser'}).click();
  const reader = page.getByRole('button', {name: 'Reader', exact: true});
  await reader.focus();
  await page.keyboard.press('Control+Alt+r');
  await expect(page.getByText('Below the surface')).toBeVisible();
  await expect(page.getByRole('heading', {name: 'The tidal forest', exact: true})).toBeVisible();
  await expect(page.getByText('Maya Chen', {exact: true})).toBeVisible();
  await page.getByRole('button', {name: 'Reader appearance'}).click();
  await expect(page.getByRole('button', {name: 'sepia theme'})).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('main')).toHaveClass(/sepia/);
  // The font list opens outside the panel; choosing from it keeps the panel open.
  await page.getByRole('dialog', {name: 'Reader appearance'}).getByRole('button', {name: /Font/}).click();
  await page.getByRole('option', {name: 'Monospace'}).click();
  await expect(page.getByRole('dialog', {name: 'Reader appearance'})).toBeVisible();
  await expect(page.getByRole('dialog', {name: 'Reader appearance'}).getByRole('button', {name: /Monospace/})).toBeVisible();
  await page.reload();
  await page.getByRole('button', {name: 'Reader', exact: true}).click();
  await expect(page.locator('main')).toHaveClass(/sepia/);
});

test('keyboard hotkeys create and close tabs', async ({page}) => {
  await page.goto('/');
  const nav = page.getByRole('navigation', {name: 'Tabs'});
  await expect(nav.locator('.tab')).toHaveCount(2);
  await page.keyboard.press('Control+t');
  await expect(nav.locator('.tab')).toHaveCount(3);
  await page.keyboard.press('Control+w');
  await expect(nav.locator('.tab')).toHaveCount(2);
  // Ctrl+Tab cycles tabs; Ctrl+Shift+Tab cycles back; Ctrl+Shift+W closes tabs to the left
  await page.keyboard.press('Control+Tab');
  await expect(nav.locator('.tab[data-selected="true"]')).toHaveCount(1);
  const before = await nav.locator('.tab[data-selected="true"]').innerText();
  await page.keyboard.press('Control+Shift+Tab');
  await expect(nav.locator('.tab[data-selected="true"]')).toHaveCount(1);
  const after = await nav.locator('.tab[data-selected="true"]').innerText();
  expect(before).not.toBe(after);
  await page.keyboard.press('Control+Shift+W');
  const count = await nav.locator('.tab').count();
  expect(count).toBeLessThan(2);
});

test('zen mode hides the chrome header and exits cleanly', async ({page}) => {
  await page.goto('/');
  await expect(page.locator('header')).toBeVisible();
  await page.keyboard.press('Control+Alt+z');
  await expect(page.locator('header')).toBeHidden();
  await expect(page.getByRole('button', {name: 'Exit Zen mode'})).toBeVisible();
  await page.keyboard.press('Control+Alt+z');
  await expect(page.locator('header')).toBeVisible();
});

test('chrome and Reader pass axe with reduced effects', async ({page}) => {
  await page.emulateMedia({reducedMotion: 'reduce'});
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings'}).click();
  const layout = page.getByRole('button', {name: /^Layout:/});
  await layout.click();
  await expect(page.getByRole('option', {name: 'Compact', selected: true})).toBeFocused();
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await expect(layout).toHaveAccessibleName('Layout: Sidebar');
  await expect(layout).toBeFocused();
  await page.getByRole('switch', {name: 'Reduce glass'}).click();
  await expect(page.getByRole('navigation', {name: 'Tabs'})).toBeVisible();
  expect((await new AxeBuilder({page}).analyze()).violations).toEqual([]);
  await page.getByRole('button', {name: 'Settings'}).click();
  await page.getByRole('button', {name: 'Reader', exact: true}).click();
  await page.getByRole('button', {name: 'Reader appearance'}).click();
  await expect(page.getByText('Below the surface')).toBeVisible();
  expect((await new AxeBuilder({page}).analyze()).violations).toEqual([]);
});

test('the tab sidebar can sit on the right edge', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings'}).click();
  await page.getByRole('button', {name: /^Layout:/}).click();
  await page.getByRole('option', {name: 'Sidebar'}).click();
  await page.getByRole('button', {name: /^Sidebar side:/}).click();
  await page.getByRole('option', {name: 'Right'}).click();
  await expect(page.getByRole('button', {name: 'Sidebar side: Right'})).toBeVisible();
  await page.getByRole('button', {name: 'Settings'}).click();
  const sidebar = await page.locator('.sidebar').boundingBox();
  const main = await page.locator('.main-col').boundingBox();
  expect(sidebar!.x).toBeGreaterThan(main!.x);
  expect(await page.evaluate(() => localStorage.getItem('sidebar-side'))).toBe('right');
});

test('offline bangs resolve locally without external requests', async ({page}) => {
  const external: string[] = [];
  await page.route('**/*', async route => {
    if (new URL(route.request().url()).hostname === '127.0.0.1') await route.continue();
    else {
      external.push(route.request().url());
      await route.abort();
    }
  });
  await page.goto('/');
  const search = page.getByRole('combobox', {name: 'Smart Search'});
  await search.fill('!duck cats');
  await search.press('Enter');
  await expect(search).toHaveValue('https://duckduckgo.com/?q=cats');
  expect(external).toEqual([]);
});

test('shortcuts can be rebound, unbound, and persist', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings'}).click();
  const change = page.getByRole('button', {name: 'Change shortcut for History'});
  await change.click();
  await expect(change).toHaveText('Press keys…');
  await page.keyboard.press('Control+Shift+Y');
  // History opens as a full page now (not the popover).
  const history = page.getByRole('heading', {name: 'History'});
  await page.getByRole('button', {name: 'Back to browser'}).click();
  await page.keyboard.press('Control+Shift+y');
  await expect(history).toBeVisible();
  await page.keyboard.press('Control+Shift+y');
  await expect(history).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(history).toHaveCount(0);
  // The previous default no longer opens History.
  await page.keyboard.press('Control+h');
  await expect(history).toHaveCount(0);
  // The binding survives a reload.
  await page.reload();
  await page.getByRole('button', {name: 'Settings'}).click();
  const row = page.locator('.shortcuts li').filter({hasText: 'History'});
  await expect(row).toContainText('Y');
  await page.getByRole('button', {name: 'Back to browser'}).click();
  await page.keyboard.press('Control+Shift+y');
  await expect(history).toBeVisible();
});

test('bookmarks toggle via Ctrl+D and appear in the bookmarks popover', async ({page}) => {
  await page.goto('/');
  await expect(page.getByRole('button', {name: 'Bookmark page'})).toBeVisible();
  await page.keyboard.press('Control+d');
  await page.getByRole('button', {name: 'Show bookmarks'}).click();
  const region = page.getByRole('region', {name: 'Bookmarks'});
  await expect(region).toContainText('fieldnotes.example/the-tidal-forest');
  await expect(region.getByRole('button', {name: /^(Bookmark page|Remove current)$/})).toHaveCount(0);
  // The persistent bookmarks bar was removed: bookmarks live only in the
  // star-button popover (and the full Bookmarks page via Show all).
  await expect(page.getByRole('navigation', {name: 'Bookmarks bar'})).toHaveCount(0);
  await region.getByRole('button', {name: /Remove bookmark/}).first().click();
  // Per-row deletes are two-step: the first click arms, the second removes.
  await region.getByRole('button', {name: /Click again to remove/}).first().click();
  await expect(region).toContainText('No bookmarks yet');
});

test('omnibox suggests local bookmarks and custom search engines work', async ({page}) => {
  await page.goto('/');
  await expect(page.getByRole('button', {name: 'Bookmark page'})).toBeVisible();
  await page.keyboard.press('Control+d');
  await page.getByRole('button', {name: 'New tab'}).click();
  const search = page.getByRole('combobox', {name: 'Smart Search'});
  await search.fill('tidal');
  const listbox = page.getByRole('listbox', {name: 'Omnibox suggestions'});
  await expect(listbox).toBeVisible();
  await expect(listbox).toContainText('fieldnotes.example/the-tidal-forest');
  // The default search row now comes first; pick the bookmark suggestion.
  await listbox.getByRole('option').filter({hasText: 'fieldnotes.example/the-tidal-forest'}).first().dispatchEvent('mousedown');
  await expect(search).toHaveValue('https://fieldnotes.example/the-tidal-forest');

  await page.getByRole('button', {name: 'Settings'}).click();
  await page.getByLabel('Custom engine name').fill('Kagi');
  await page.getByLabel('Custom engine URL').fill('https://kagi.com/search?q=%s');
  await page.getByRole('button', {name: 'Add engine'}).click();
  await page.getByRole('button', {name: /^Default search engine:/}).click();
  await page.getByRole('listbox', {name: 'Default search engine'}).getByRole('option', {name: 'Kagi'}).click();
  await page.getByRole('button', {name: 'Back to browser'}).click();
  await search.fill('browsella');
  await search.press('Enter');
  await expect(search).toHaveValue('https://kagi.com/search?q=browsella');
});

test('reopen closed tab and tab context menu actions work', async ({page}) => {
  await page.goto('/');
  const nav = page.getByRole('navigation', {name: 'Tabs'});
  await expect(nav.locator('.tab')).toHaveCount(2);
  await page.keyboard.press('Control+w');
  await expect(nav.locator('.tab')).toHaveCount(1);
  await page.keyboard.press('Control+Shift+t');
  await expect(nav.locator('.tab')).toHaveCount(2);

  await nav.locator('.tab').first().click({button: 'right'});
  const menu = page.getByRole('menu', {name: 'Tab actions'});
  await expect(menu).toBeVisible();
  await menu.getByRole('menuitem', {name: 'Mute tab'}).click();
  await expect(nav.getByRole('button', {name: /Unmute/})).toBeVisible();

  await nav.locator('.tab').first().click({button: 'right'});
  await menu.getByRole('menuitem', {name: 'Duplicate tab'}).click();
  await expect(nav.locator('.tab')).toHaveCount(3);

  await nav.locator('.tab').first().click({button: 'right'});
  await menu.getByRole('menuitem', {name: 'Close other tabs'}).click();
  await expect(nav.locator('.tab')).toHaveCount(1);
});

test('Settings search draws a single focus ring around the whole field', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings'}).click();
  const field = page.locator('.settings-search');
  const input = field.locator('input');
  await input.focus();
  await expect(input).toHaveCSS('box-shadow', 'none');
  await expect(input).toHaveCSS('outline-style', 'none');
  await expect(field).toHaveCSS('outline-style', 'solid');
  // 2px at UI_SCALE 1.2 snaps to whole device pixels (reads 1.67px).
  expect(parseFloat(await field.evaluate(el => getComputedStyle(el).outlineWidth))).toBeGreaterThanOrEqual(1.5);
  // The Default Browser row only renders inside the CEF shell (native);
  // the preview build filters a section that always exists.
  await input.fill('liquid glass');
  await expect(page.locator('.settings-content > section[aria-label="Liquid Glass"]')).toBeVisible();
  await expect(page.locator('.settings-content > section[aria-label="Backgrounds"]')).toBeHidden();
});

test('Settings category buttons scroll within Settings on wide and narrow windows', async ({page}) => {
  for (const width of [1100, 620]) {
    await page.setViewportSize({width, height: 650});
    await page.goto('/');
    await page.getByRole('button', {name: 'Settings', exact: true}).click();
    const sidebar = page.getByRole('navigation', {name: 'Settings sections'});
    const scroll = page.locator('.settings-scroll > .lg-scroll-view');
    for (const category of ['Shortcuts', 'Appearance']) {
      await sidebar.getByRole('button', {name: category, exact: true}).click();
      await expect.poll(() => scroll.evaluate((viewport, label) => {
        const section = Array.from(viewport.querySelectorAll('section')).find(el => el.getAttribute('aria-label') === label)!;
        const {top, bottom} = viewport.getBoundingClientRect();
        const heading = section.querySelector('h2')!.getBoundingClientRect();
        return heading.top >= top && heading.bottom <= bottom && window.scrollY === 0;
      }, category)).toBe(true);
    }
  }
});

test('app windows keep Back and Reload and show tabs only when a second one opens', async ({page}) => {
  await page.goto('/?app=GitHub');
  const title = page.locator('.app-title');
  await expect(title.locator('.app-name')).toHaveText('GitHub');
  await expect(title.getByRole('button', {name: 'Back'})).toBeDisabled();
  await expect(title.getByRole('button', {name: 'Reload'})).toBeVisible();
  await expect(page.locator('.browser-toolbar')).toHaveCount(0);
  // The preview starts with two tabs: the strip shows; with one it goes.
  await expect(title.locator('.app-tab-row')).toHaveCount(1);
  await page.keyboard.press('Control+w');
  await expect(title.locator('.app-tab-row')).toHaveCount(0);
  const before = await page.evaluate(() => window.innerHeight);
  await page.keyboard.press('Control+t');
  await expect(title.locator('.app-tab-row')).toHaveCount(1);
  expect(await page.evaluate(() => window.innerHeight)).toBe(before);
});

test('opening a full page closes omnibox suggestions', async ({page}) => {
  await page.goto('/');
  const address = page.getByRole('combobox');
  // Shortcuts work once the app has rendered; the new tab then clears the field.
  await expect(address).toHaveValue(/fieldnotes/);
  await page.keyboard.press('Control+t');
  await expect(address).toHaveValue('');
  await address.fill('tidal');
  await expect(page.locator('.omnibox-suggestions')).toBeVisible();
  await page.keyboard.press('Control+h');
  await expect(page.getByRole('heading', {name: 'History'})).toBeVisible();
  await expect(page.locator('.omnibox-suggestions')).toHaveCount(0);
});

test('address bar tells URLs from searches like the shell does', () => {
  for (const input of ['example.com', 'example.com/path', 'localhost', 'localhost:3000', '192.168.1.1', 'https://a.b/', 'browsella://start/', 'file:///home/me/page.html', '/home/me/page.html', '~/page.html'])
    expect(looksLikeUrl(input), input).toBe(true);
  for (const input of ['todo: buy milk', 'about:blank', 'hello', 'chrome://settings', 'two words.com'])
    expect(looksLikeUrl(input), input).toBe(false);
});

test('tab groups: create, name, colour, collapse, ungroup; pinned tabs survive Ctrl+W and middle click', async ({page}) => {
  await page.goto('/');
  const nav = page.getByRole('navigation', {name: 'Tabs'});
  const menu = page.getByRole('menu', {name: 'Tab actions'});
  await nav.locator('.tab').first().click({button: 'right'});
  await menu.getByRole('menuitem', {name: 'Add to new group'}).click();
  const name = menu.getByRole('textbox', {name: 'Group name'});
  await expect(name).toBeFocused();
  await name.fill('Work');
  await name.press('Enter');
  const chip = nav.getByRole('button', {name: 'Work, 1 tab'});
  await expect(chip).toBeVisible();
  await expect(nav.locator('.tab[data-group]')).toHaveCount(1);

  await nav.locator('.tab').first().click({button: 'right'});
  await menu.getByRole('radio', {name: 'Green'}).click();
  await expect(nav.locator('.tab-group')).toHaveAttribute('data-color', 'green');
  await page.keyboard.press('Escape');

  // Collapsing hides the group's tabs, except the active one.
  await nav.locator('.tab').nth(1).locator('button').first().click();
  await chip.click();
  await expect(chip).toHaveAttribute('aria-expanded', 'false');
  await expect(nav.locator('.tab')).toHaveCount(1);
  await chip.click();
  await expect(nav.locator('.tab')).toHaveCount(2);

  await nav.locator('.tab').first().click({button: 'right'});
  await menu.getByRole('menuitem', {name: 'Ungroup'}).click();
  await expect(nav.locator('.tab-group')).toHaveCount(0);

  await nav.locator('.tab').first().click({button: 'right'});
  await menu.getByRole('menuitem', {name: 'Pin tab'}).click();
  const pinned = nav.locator('.tab[data-pinned="true"]');
  await pinned.locator('button').first().click();
  await page.keyboard.press('Control+w');
  await expect(nav.locator('.tab')).toHaveCount(2);
  await pinned.click({button: 'middle'});
  await expect(nav.locator('.tab')).toHaveCount(2);
});

test('download rows say progress, speed, time left and why a download failed', () => {
  expect(dlStateLabel({state: 'downloading', percent: 25, received: 1_000_000, total: 4_000_000, speed: 500_000}))
    .toBe('25% · 1.0 MB of 4.0 MB · 500 KB/s · 6 s left');
  expect(dlStateLabel({state: 'downloading', percent: 0, received: 1, total: 7191, speed: 1})).toContain('2 h 0 min left');
  expect(dlStateLabel({state: 'downloading', percent: -1, received: 0, total: 0, speed: 0})).toBe('Downloading');
  expect(dlStateLabel({state: 'failed', percent: 0, reason: 'Disk is full'})).toBe('Failed — Disk is full');
  expect(dlStateLabel({state: 'complete', percent: 100, total: 2_500_000_000})).toBe('Complete · 2.5 GB');
});

test('Settings → Passwords lists names, reveals one password on request, edits and deletes', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const section = page.getByRole('region', {name: 'Passwords'});
  await expect(section.getByText('reader@fieldnotes.example')).toBeVisible();
  await expect(section.getByText('tide-pool-42')).toHaveCount(0);
  await section.getByRole('button', {name: 'Show password for reader@fieldnotes.example at fieldnotes.example'}).click();
  await expect(section.getByText('tide-pool-42')).toBeVisible();
  await section.getByRole('button', {name: /^Hide password/}).click();
  await expect(section.getByText('tide-pool-42')).toHaveCount(0);
  // A second login with the same username on the site is refused, and the form stays.
  await section.getByRole('button', {name: 'Edit login for reader@fieldnotes.example at fieldnotes.example'}).click();
  const username = section.getByRole('list').getByRole('textbox', {name: 'Username'});
  await expect(username).toBeFocused();
  await username.fill('guest');
  await section.getByRole('button', {name: 'Save'}).click();
  await expect(section.getByRole('alert')).toHaveText('This site already has a login with that username.');
  await expect(username).toHaveAttribute('aria-invalid', 'true');
  await username.fill('tidewatcher');
  await section.getByRole('button', {name: 'Save'}).click();
  await expect(section.getByText('tidewatcher')).toBeVisible();
  await expect(section.getByRole('button', {name: 'Edit login for tidewatcher at fieldnotes.example'})).toBeFocused();
  for (const name of ['tidewatcher', 'guest']) {
    await section.getByRole('button', {name: `Delete login for ${name} at fieldnotes.example`}).click();
    await section.getByRole('button', {name: `Confirm: delete login for ${name} at fieldnotes.example`}).click();
  }
  await expect(section.getByText('No saved passwords yet.')).toBeVisible();
});

test('site information: a cleared permission row stays until the card closes', async ({page}) => {
  await page.goto('/?perms');
  const search = page.getByRole('combobox', {name: 'Smart Search'});
  await search.fill('https://one.example/'); await search.press('Enter');
  await page.getByRole('button', {name: 'Site information'}).click();
  const rows = page.locator('.setting').filter({has: page.getByRole('button', {name: 'Allow'})});
  const count = await rows.count();
  expect(count).toBeGreaterThan(0);
  // Clipboard is listed only while it holds a decision (seeded by ?perms).
  const clipboard = rows.filter({hasText: 'Clipboard'});
  await expect(clipboard.getByRole('button', {name: 'Allow'})).toHaveAttribute('aria-pressed', 'true');
  await clipboard.getByRole('button', {name: 'Ask'}).click();
  await expect(clipboard.getByRole('button', {name: 'Ask'})).toHaveAttribute('aria-pressed', 'true');
  await expect(rows).toHaveCount(count);
});

test('closing Settings gives the keyboard back to the Settings button', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  await page.getByRole('button', {name: /Back to browser/}).first().click();
  await expect(page.getByRole('button', {name: 'Settings', exact: true})).toBeFocused();
});

test('bookmarks: filing into a folder and renaming keep their place; moving reorders', async ({page}) => {
  await page.goto('/');
  const search = page.getByRole('combobox', {name: 'Smart Search'});
  for (const site of ['one.example', 'two.example', 'three.example']) {
    await search.fill(`https://${site}/`); await search.press('Enter');
    await expect(page.getByRole('button', {name: 'Bookmark page'})).toBeVisible();
    await page.keyboard.press('Control+d');
  }
  await page.getByRole('button', {name: 'Show bookmarks'}).click();
  await page.getByRole('button', {name: 'Show all'}).click();
  const region = page.locator('body');
  const titles = (folder: string) => page.getByRole('region', {name: folder}).locator('.page-row-title');
  await expect(titles('Not in a folder')).toHaveCount(3);
  const [a, , c] = await titles('Not in a folder').allTextContents();
  await region.getByRole('button', {name: 'Edit'}).nth(1).click();
  await region.getByRole('textbox', {name: 'Bookmark title'}).fill('Second site');
  await region.getByRole('textbox', {name: 'Bookmark title'}).press('Enter');
  await expect(titles('Not in a folder')).toHaveText([a, 'Second site', c]);
  await region.getByRole('button', {name: 'Edit'}).first().click();
  await region.getByRole('combobox', {name: 'Folder'}).fill('Reading');
  await region.getByRole('button', {name: 'Save'}).click();
  await expect(titles('Reading')).toHaveText([a]);
  await region.getByRole('button', {name: /^Move .* down$/}).first().click();
  await expect(titles('Not in a folder')).toHaveText([c, 'Second site']);
});

test('colour fields stay in the page: sliders and hex code set the accent', async ({page}) => {
  for (const hex of ['#8fb8ff', '#ff0000', '#1a1a1f', '#ffffff']) expect(hslToHex(hexToHsl(hex))).toBe(hex);
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const swatch = page.getByRole('button', {name: /^Custom accent colour:/});
  await swatch.click();
  const panel = page.getByRole('dialog', {name: 'Custom accent colour'});
  await expect(panel).toBeVisible();
  await panel.getByRole('textbox', {name: /hex code/}).fill('#ff8800');
  await expect(swatch).toHaveAccessibleName('Custom accent colour: #ff8800');
  await page.screenshot({path: test.info().outputPath('colour.png')});
  await page.keyboard.press('Escape');
  await expect(panel).toHaveCount(0);
  // Tabbing past the hex code closes the panel and comes back to the swatch.
  await swatch.press('Enter');
  await panel.getByRole('textbox', {name: /hex code/}).focus();
  await page.keyboard.press('Tab');
  await expect(panel).toHaveCount(0);
  await expect(swatch).toBeFocused();
});

test('sidebar: drag its edge to resize, collapse to icons and back', async ({page}) => {
  await page.setViewportSize({width: 1400, height: 800});
  await page.goto('/');
  await page.evaluate(() => { localStorage.setItem('layout', 'sidebar'); localStorage.removeItem('sidebar-rail'); });
  await page.reload();
  const sidebar = page.getByRole('complementary', {name: 'Sidebar'});
  const edge = sidebar.getByRole('separator', {name: 'Sidebar width'});
  const before = (await sidebar.boundingBox())!.width;
  const at = (await edge.boundingBox())!;
  // On the sidebar's own edge, not the window's.
  const box = (await sidebar.boundingBox())!;
  expect(Math.abs(at.x + at.width - (box.x + box.width))).toBeLessThan(2);
  await page.mouse.move(at.x + at.width / 2, at.y + 200);
  await page.mouse.down();
  await page.mouse.move(at.x + 60, at.y + 200, {steps: 5});
  await page.mouse.up();
  await expect.poll(async () => (await sidebar.boundingBox())!.width).toBeGreaterThan(before + 30);
  await edge.focus();
  await page.keyboard.press('ArrowLeft');
  await expect(edge).toHaveAttribute('aria-valuenow', /\d+/);
  await sidebar.getByRole('button', {name: 'Collapse sidebar to icons'}).click();
  await expect.poll(async () => Math.round((await sidebar.boundingBox())!.width)).toBeLessThan(80);
  await expect(sidebar.getByRole('separator')).toHaveCount(0);
  await page.reload();
  await expect(sidebar.getByRole('button', {name: 'Expand sidebar'})).toBeVisible();
  await sidebar.getByRole('button', {name: 'Expand sidebar'}).click();
  await expect.poll(async () => (await sidebar.boundingBox())!.width).toBeGreaterThan(before + 20);
});

test('tab hover card: full title and site after a pause on a tab', async ({page}) => {
  await page.goto('/');
  const tab = page.locator('.tab').filter({hasText: 'The tidal forest'});
  await tab.hover();
  const card = page.getByRole('tooltip');
  await expect(card).toContainText('The tidal forest');
  await expect(card).toContainText('fieldnotes.example');
  await page.getByRole('combobox', {name: 'Smart Search'}).hover();
  await expect(card).toHaveCount(0);
});

test('performance page: totals, processes and tabs', async ({page}) => {
  await page.goto('/');
  // In the app, More → Library → Performance has the shell send this event.
  await page.evaluate(() => dispatchEvent(new Event('browsella-open-performance')));
  const main = page.getByRole('main', {name: 'performance'});
  await expect(main.getByRole('heading', {name: 'Performance'})).toBeVisible();
  await expect(main.getByRole('region', {name: 'Totals'})).toContainText('334 MB');
  await expect(main.getByRole('row', {name: /Browser 1 178 MB/})).toBeVisible();
  await expect(main.getByRole('region', {name: 'Tabs'}).getByRole('row', {name: /The tidal forest/})).toBeVisible();
  await page.getByRole('button', {name: 'Back to browser'}).click();
});

test('first-launch setup: steps, choices stick, skippable, not shown again', async ({page}) => {
  await page.goto('/?setup');
  const setup = page.getByRole('main', {name: 'Setup'});
  await expect(setup.getByRole('heading', {name: 'Look'})).toBeFocused();
  await setup.getByRole('button', {name: 'Continue'}).click();
  await expect(setup.getByRole('heading', {name: 'Search'})).toBeFocused();
  await setup.getByRole('button', {name: /^Search engine:/}).click();
  await page.getByRole('listbox', {name: 'Search engine'}).getByRole('option', {name: 'DuckDuckGo'}).click();
  await setup.getByRole('button', {name: 'Continue'}).click();
  await expect(setup.getByRole('heading', {name: 'Privacy'})).toBeVisible();
  await setup.getByRole('button', {name: /Start-up$/}).click();
  await expect(setup.getByRole('heading', {name: 'Start-up'})).toBeFocused();
  await setup.getByRole('button', {name: 'Start browsing'}).click();
  await expect(setup).toHaveCount(0);
  expect(await page.evaluate(() => [localStorage.getItem('search-engine'), localStorage.getItem('setup-done')])).toEqual(['duck', '1']);
  await page.reload();
  await expect(page.getByRole('main', {name: 'Setup'})).toHaveCount(0);
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  await page.getByRole('button', {name: 'Run setup again'}).click();
  await page.getByRole('main', {name: 'Setup'}).getByRole('button', {name: 'Skip setup'}).click();
  await expect(page.getByRole('main', {name: 'Setup'})).toHaveCount(0);
});

test('workspaces: the strip shows one workspace; a tab can move to another', async ({page}) => {
  await page.goto('/?spaces');
  const strip = page.getByRole('navigation', {name: 'Tabs'});
  await expect(strip.locator('.tab')).toHaveCount(2);
  await strip.locator('.tab').first().click({button: 'right'});
  await page.getByRole('menuitem', {name: 'Move to Work'}).click();
  await expect(strip.locator('.tab')).toHaveCount(1);
  await page.getByRole('button', {name: /^Workspace: Main/}).click();
  await expect(page.getByRole('button', {name: /^Workspace: Work/})).toBeVisible();
  await expect(strip.locator('.tab')).toHaveCount(1);
  await expect(strip).toContainText('Start Page');
});

test('sidebar contents: pick sections, reorder them, fold one, kept after a reload', async ({page}) => {
  await page.goto('/');
  await page.evaluate(() => { localStorage.setItem('layout', 'sidebar'); localStorage.setItem('sidebar-tabs', 'true'); localStorage.setItem('setup-done', '1'); });
  await page.reload();
  await expect(page.getByRole('button', {name: 'Bookmark page'})).toBeVisible();
  await page.keyboard.press('Control+d');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const contents = page.getByRole('group', {name: 'Sidebar contents'});
  await contents.getByRole('checkbox', {name: 'Show Downloads in the sidebar'}).check();
  await contents.getByRole('checkbox', {name: 'Show Bookmarks in the sidebar'}).check();
  await contents.getByRole('button', {name: 'Move Bookmarks up'}).click();
  expect(await page.evaluate(() => localStorage.getItem('sidebar-sections'))).toBe('["bookmarks","downloads"]');
  await page.getByRole('button', {name: 'Back to browser'}).click();
  const sidebar = page.getByRole('complementary', {name: 'Sidebar'});
  await expect(sidebar.getByRole('region', {name: 'Bookmarks'}).getByRole('listitem')).toHaveCount(1);
  await sidebar.getByRole('button', {name: 'Bookmarks', exact: true}).click();
  await expect(sidebar.getByRole('region', {name: 'Bookmarks'}).getByRole('listitem')).toHaveCount(0);
  await page.reload();
  await expect(sidebar.getByRole('region')).toHaveCount(2);
  await expect(sidebar.getByRole('region').first()).toHaveAccessibleName('Bookmarks');
  await expect(sidebar.getByRole('button', {name: 'Bookmarks', exact: true})).toHaveAttribute('aria-expanded', 'false');
});

test('performance-saving mode drops the glass and leaves the Reduce glass choice alone', async ({page}) => {
  await page.goto('/');
  // The switch is in the app's own settings; the mock takes the same state.
  await expect(page.locator('.browser')).toHaveAttribute('data-reduced', 'false');
  await page.goto('/?saver');
  await expect(page.locator('.browser')).toHaveAttribute('data-reduced', 'true');
  expect(await page.evaluate(() => localStorage.getItem('reduce-glass'))).not.toBe('true');
});

test('a narrow window keeps the address bar wide and switches beside their labels', async ({page}) => {
  await page.setViewportSize({width: 560, height: 900});
  await page.goto('/');
  expect((await page.getByRole('combobox', {name: 'Smart Search'}).boundingBox())!.width).toBeGreaterThan(300);
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const row = page.locator('.setting').filter({has: page.getByRole('switch', {name: 'Reduce glass'})});
  const [label, toggle] = [(await row.locator('span').first().boundingBox())!, (await row.getByRole('switch').boundingBox())!];
  expect(Math.abs(label.y + label.height / 2 - (toggle.y + toggle.height / 2))).toBeLessThan(12);
});

test('fill offer: every saved login for the site is a choice, and none takes the keyboard', async ({page}) => {
  // The pop-up layer's page: flagged once parsed, before the app's module script runs.
  await page.addInitScript(() => document.addEventListener('readystatechange', () => { document.documentElement.dataset.surface = 'popover'; }, {once: true}));
  await page.goto('/?fillask#ask:1');
  const card = page.getByRole('dialog', {name: 'Sign in to fieldnotes.example?'});
  await expect(card).toBeVisible();
  const logins = card.getByRole('group', {name: 'Saved logins'}).getByRole('button');
  await expect(logins).toHaveCount(2);
  await expect(logins.nth(0)).toHaveAccessibleName('Fill login for reader@fieldnotes.example');
  await expect(logins.nth(1)).toHaveAccessibleName('Fill login for guest');
  await expect(logins.nth(0)).not.toBeFocused();
  await logins.nth(1).click();
  await expect(page.locator('html')).toHaveAttribute('data-filled', 'guest');
});

test('fill offer: Escape is "Not now"', async ({page}) => {
  // The pop-up layer's page: flagged once parsed, before the app's module script runs.
  await page.addInitScript(() => document.addEventListener('readystatechange', () => { document.documentElement.dataset.surface = 'popover'; }, {once: true}));
  await page.goto('/?fillask#ask:1');
  const card = page.getByRole('dialog', {name: 'Sign in to fieldnotes.example?'});
  await card.getByRole('button', {name: 'Not now'}).focus();
  await page.keyboard.press('Escape');
  await expect(page.locator('html')).toHaveAttribute('data-filled', 'not now');
});

test('Settings → Passwords: add a login by hand', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const form = page.getByRole('form', {name: 'Add a login'});
  const site = form.getByRole('textbox', {name: 'Website'});
  await site.fill('http://plain.example');
  await form.getByRole('textbox', {name: 'Username'}).fill('diver');
  await form.getByLabel('Password').fill('kelp-forest-9');
  await form.getByRole('button', {name: 'Add'}).click();
  await expect(form.getByRole('alert')).toContainText('Only https sites');
  await site.fill('fieldnotes.example');
  await form.getByRole('textbox', {name: 'Username'}).fill('guest');
  await form.getByLabel('Password').fill('kelp-forest-9');
  await form.getByRole('button', {name: 'Add'}).click();
  await expect(form.getByRole('alert')).toHaveText('This site already has a login with that username.');
  await site.fill('tidecharts.example/login');
  await form.getByRole('textbox', {name: 'Username'}).fill('diver');
  await form.getByRole('button', {name: 'Add'}).click();
  const section = page.getByRole('region', {name: 'Passwords'});
  await expect(section.getByRole('button', {name: 'Edit login for diver at tidecharts.example'})).toBeVisible();
  await expect(site).toHaveValue('');
  await section.getByRole('button', {name: 'Show password for diver at tidecharts.example'}).click();
  await expect(section.getByText('kelp-forest-9')).toBeVisible();
});

test('Settings: a section picked from the top lands at the top, even past sections not drawn yet', async ({page}) => {
  await page.setViewportSize({width: 900, height: 700});
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const nav = page.getByRole('navigation', {name: 'Settings sections'});
  for (const label of ['Tabs & Sidebar', 'Passwords', 'Search']) {
    await page.locator('.settings-scroll > .lg-scroll-view').evaluate(viewport => { viewport.scrollTop = 0; });
    await nav.getByRole('button', {name: label, exact: true}).click();
    // Sections above settle to their real height shortly after the jump.
    await page.waitForTimeout(900);
    const offset = await page.locator('.settings-scroll > .lg-scroll-view').evaluate((viewport, name) =>
      viewport.querySelector(`section[aria-label="${name}"] h2`)!.getBoundingClientRect().top - viewport.getBoundingClientRect().top, label);
    expect(offset).toBeGreaterThanOrEqual(0);
    expect(offset).toBeLessThan(80);
    await expect(nav.getByRole('button', {name: label, exact: true})).toHaveAttribute('aria-current', /true|page/);
  }
});

const popoverSurface = (page: import('@playwright/test').Page) =>
  page.addInitScript(() => document.addEventListener('readystatechange', () => { document.documentElement.dataset.surface = 'popover'; }, {once: true}));

test('"Open in Mail?": Cancel has the keyboard, Escape cancels, Open is item 1', async ({page}) => {
  await popoverSurface(page);
  await page.goto('/?ask=external#ask:1');
  const card = page.getByRole('alertdialog', {name: 'Open in Mail?'});
  await expect(card).toContainText('fieldnotes.example wants to open a mailto: link in Mail.');
  await expect(card.getByRole('button', {name: 'Cancel'})).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page.locator('html')).toHaveAttribute('data-answered', 'cancel');
  await page.reload();
  await page.getByRole('alertdialog', {name: 'Open in Mail?'}).getByRole('button', {name: 'Open'}).click();
  await expect(page.locator('html')).toHaveAttribute('data-answered', 'open 1');
});

test('site information: cookies, JavaScript, sound and pop-ups have Allow and Block with their defaults', async ({page}) => {
  await page.goto('/');
  const search = page.getByRole('combobox', {name: 'Smart Search'});
  await search.fill('https://one.example/'); await search.press('Enter');
  await page.getByRole('button', {name: 'Site information'}).click();
  const row = (name: string) => page.locator('.setting').filter({has: page.getByText(name, {exact: true})});
  for (const [name, allowed] of [['Cookies', true], ['JavaScript', true], ['Sound', true], ['Pop-ups', false]] as const) {
    await expect(row(name).getByRole('button', {name: allowed ? 'Allow' : 'Block'})).toHaveAttribute('aria-pressed', 'true');
    await expect(row(name).getByRole('button', {name: 'Ask'})).toHaveCount(0);
  }
  await row('Sound').getByRole('button', {name: 'Block'}).click();
  await expect(row('Sound').getByRole('button', {name: 'Block'})).toHaveAttribute('aria-pressed', 'true');
});

test('a permission request is announced to screen readers', async ({page}) => {
  await page.goto('/?ask=permission');
  await expect(page.getByRole('status').filter({hasText: 'asks for permission'})).toHaveText(/https:\/\/one\.example asks for permission: camera/);
  await page.getByRole('region', {name: 'Site permission'}).getByRole('button', {name: 'Block'}).click();
  await expect(page.getByRole('status').filter({hasText: 'asks for permission'})).toHaveCount(0);
});

test('a copied password leaves the clipboard after 30 s, but newer copies stay', async ({page, context}) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.clock.install();
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const section = page.getByRole('region', {name: 'Passwords'});
  await section.getByRole('button', {name: /^Copy password for guest/}).click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('low-water-7');
  await page.clock.runFor(31_000);
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(' ');
  await section.getByRole('button', {name: /^Copy password for guest/}).click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('low-water-7');
  await page.evaluate(() => navigator.clipboard.writeText('something else'));
  await page.clock.runFor(31_000);
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe('something else');
});

test('website sign-in card: username has the keyboard, Sign in sends both, Escape cancels', async ({page}) => {
  await popoverSurface(page);
  await page.goto('/?ask=signin#ask:1');
  const card = page.getByRole('dialog', {name: 'Sign in to intranet.example'});
  await expect(card).toContainText('intranet.example asks for a username and password for “Staff area”.');
  const username = card.getByRole('textbox', {name: 'Username'});
  await expect(username).toBeFocused();
  await username.fill('diver');
  await card.getByLabel('Password').fill('kelp-forest-9');
  await card.getByRole('button', {name: 'Sign in'}).click();
  await expect(page.locator('html')).toHaveAttribute('data-answered', 'diver:kelp-forest-9');
  await expect(card.getByLabel('Password')).toHaveValue('');
  await page.reload();
  await page.getByRole('dialog', {name: 'Sign in to intranet.example'}).getByRole('textbox', {name: 'Username'}).press('Escape');
  await expect(page.locator('html')).toHaveAttribute('data-answered', 'cancel');
});

test('a choice list opens on the chosen item, not the first', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings'}).click();
  await page.getByRole('button', {name: 'Background position: Center'}).click();
  await page.getByRole('option', {name: 'Top', exact: true}).click();
  await page.getByRole('button', {name: 'Background position: Top'}).click();
  await expect(page.getByRole('option', {name: 'Top', exact: true})).toBeFocused();
});

test('a crashed page asks as a card: Reload answers yes, Escape answers no', async ({page}) => {
  await popoverSurface(page);
  await page.goto('/?ask=crashed#ask:1');
  const card = page.getByRole('alertdialog', {name: 'This page stopped working'});
  await expect(card.getByRole('button', {name: 'Reload'})).toBeVisible();
  await card.getByRole('button', {name: 'Reload'}).click();
  await expect(page.locator('html')).toHaveAttribute('data-answered', 'open 0');
  await page.reload();
  await page.getByRole('alertdialog', {name: 'This page stopped working'}).press('Escape');
  await expect(page.locator('html')).toHaveAttribute('data-answered', 'cancel');
});

test('"Save password?" opens at its start: nothing scrolls sideways, even with long names', async ({page}) => {
  await popoverSurface(page);
  await page.goto('/?ask=savepassword#ask:1');
  const card = page.getByRole('dialog', {name: /^Save password for/});
  await expect(card.getByRole('button', {name: 'Save', exact: true})).toBeFocused();
  const box = await card.evaluate(node => ({scrolled: node.scrollLeft, extra: node.scrollWidth - node.clientWidth}));
  expect(box).toEqual({scrolled: 0, extra: 0});
  await expect(card.getByText('Save password for')).toBeInViewport({ratio: 1});
});

test('Settings → Passwords: the password manager can be turned off and on', async ({page}) => {
  await page.goto('/');
  await page.getByRole('button', {name: 'Settings', exact: true}).click();
  const section = page.getByRole('region', {name: 'Passwords'});
  const toggle = section.getByRole('switch', {name: 'Password manager'});
  await expect(toggle).toBeChecked();
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  await expect(section.getByText('reader@fieldnotes.example')).toHaveCount(0);
  await expect(section.getByRole('form', {name: 'Add a login'})).toHaveCount(0);
  await toggle.click();
  await expect(section.getByText('reader@fieldnotes.example')).toBeVisible();
});

test('inline address completion fills in visited sites', async () => {
  const { inlineCompletion } = await import('../src/autocomplete');
  const seen = [
    {url: 'https://example.com/', weight: 5},
    {url: 'https://example.com/docs/start/', weight: 2},
    {url: 'http://localhost:3000/#projects', weight: 1},
    {url: 'https://www.example.org/a?b=1', weight: 1},
  ];
  expect(inlineCompletion('exa', seen)).toBe('example.com');
  expect(inlineCompletion('Exa', seen)).toBe('Example.com');
  expect(inlineCompletion('example.com/d', seen)).toBe('example.com/docs/start/');
  expect(inlineCompletion('www.exa', seen)).toBe('www.example.com');
  expect(inlineCompletion('https://loc', seen)).toBe('https://localhost:3000');
  expect(inlineCompletion('example.com', seen)).toBeNull();
  expect(inlineCompletion('ever ett', seen)).toBeNull();
  expect(inlineCompletion('!g', seen)).toBeNull();
  expect(inlineCompletion('zzz', seen)).toBeNull();
});

test('menu cards free the window drag area; asks, find and previews keep it', () => {
  for (const kind of ['more', 'extensions', 'bookmarks', 'history', 'downloads', 'suggestions', 'siteinfo', 'tabmenu:3:10:20'] as const)
    expect(menuCard(kind)).toBe(true);
  for (const kind of [null, 'find', 'tabpreview:3:10:20', 'ask:geo'] as const) expect(menuCard(kind)).toBe(false);
});
