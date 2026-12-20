import {expect, test} from '@playwright/test';
import {readFileSync} from 'node:fs';

const script = readFileSync(new URL('../../shell/src/procedural.js', import.meta.url), 'utf8');

// adblock-rust's JSON, as the shell passes it: procedural selectors arrive unsplit.
const filters = [
  {selector: [{type: 'css-selector', arg: 'p:has-text(/^\\s*Advertisement\\s*$/)'}]},
  {selector: [{type: 'css-selector', arg: 'span:has-text(Sponsored):upward(.card)'}]},
  {selector: [{type: 'css-selector', arg: 'h2'}], action: {type: 'style', arg: 'color: rgb(255, 0, 0) !important'}},
  {selector: [{type: 'css-selector', arg: '.nag'}], action: {type: 'remove'}},
  {selector: [{type: 'css-selector', arg: 'a:has-text(Go)'}], action: {type: 'remove-attr', arg: 'onclick'}},
  {selector: [{type: 'css-selector', arg: 'section:xpath(./div[@data-x="1"])'}]},
  {selector: [{type: 'css-selector', arg: 'div:matches-attr(data-ad=/^slot-\\d+$/)'}]},
  {selector: [{type: 'css-selector', arg: 'ul:has-text(Promoted) > li:min-text-length(5)'}]},
];

test('procedural filters hide, style and remove what they name', async ({page}) => {
  await page.setContent(`<!doctype html><body>
    <p id="ad">Advertisement</p><p id="keep">Advertisement is bad</p>
    <div class="card" id="card"><div><span>Sponsored</span></div></div><div class="card" id="card2"><span>News</span></div>
    <h2 id="h">Title</h2><div class="nag">Turn off your ad blocker</div><a id="go" onclick="x()">Go</a>
    <section><div id="x1" data-x="1">x</div><div id="x2" data-x="2">y</div></section>
    <div id="slot" data-ad="slot-12">ad</div><div id="noslot" data-ad="slot-x">ok</div>
    <ul><li id="long">Promoted item</li><li id="short">Pro</li></ul></body>`);
  await page.evaluate(([code, P]) => {
    const s = new CSSStyleSheet();
    document.adoptedStyleSheets = [s];
    (0, eval)(code)(P, s);
  }, [script, filters] as const);
  const shown = (id: string) => page.evaluate(id => getComputedStyle(document.getElementById(id)!).display !== 'none', id);
  await expect.poll(() => shown('ad')).toBe(false);
  expect(await shown('keep')).toBe(true);
  expect(await shown('card')).toBe(false);
  expect(await shown('card2')).toBe(true);
  await expect(page.locator('#h')).toHaveCSS('color', 'rgb(255, 0, 0)');
  await expect(page.locator('.nag')).toHaveCount(0);
  expect(await page.locator('#go').getAttribute('onclick')).toBeNull();
  expect(await shown('x1')).toBe(false);
  expect(await shown('x2')).toBe(true);
  expect(await shown('slot')).toBe(false);
  expect(await shown('noslot')).toBe(true);
  expect(await shown('long')).toBe(false);
  expect(await shown('short')).toBe(true);
  // Ads added later are caught too.
  await page.evaluate(() => document.body.insertAdjacentHTML('beforeend', '<p id="late">Advertisement</p>'));
  await expect.poll(() => shown('late')).toBe(false);
});
