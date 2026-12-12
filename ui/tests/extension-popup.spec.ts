import {expect, test} from '@playwright/test';
import {readFileSync} from 'node:fs';

const script = readFileSync(new URL('../../shell/src/extension_popup.js', import.meta.url), 'utf8')
  .replace('__PREFERRED_WIDTH__', '472')
  .replace('__REPORT_PREFIX__', '"measure:"');

test('extension popup fits responsive and fixed layouts after resize', async ({page}) => {
  await page.setViewportSize({width: 472, height: 550});
  await page.setContent('<!doctype html><body><main style="height:900px;width:100%">Extension</main></body>');
  await page.addScriptTag({content: script});
  const body = page.locator('body');
  await expect(body).toHaveCSS('overflow-x', 'hidden');
  await expect(body).toHaveCSS('overflow-y', 'auto');
  expect(await body.evaluate(el => el.scrollHeight > el.clientHeight)).toBe(true);
  await expect(body).toHaveCSS('zoom', '1');
  await page.locator('main').evaluate(el => { el.style.width = '700px'; });
  for (const width of [464, 800, 510]) {
    await page.setViewportSize({width, height: 360});
    await expect.poll(() => page.evaluate(() => {
      const el = document.body;
      const right = el.querySelector('main')!.getBoundingClientRect().right;
      return right <= innerWidth && el.scrollWidth <= el.clientWidth;
    })).toBe(true);
    if (width === 800) await expect(body).toHaveCSS('zoom', '1');
  }
});
