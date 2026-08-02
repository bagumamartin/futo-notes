// Proves the deferred code-fence grammars actually load in a PRODUCTION build:
// serve dist/, type a python fence, and assert both that a grammar chunk was
// fetched over the wire and that python-specific highlight tokens rendered.
import { chromium } from '@playwright/test';

const base = process.argv[2] || 'http://localhost:4173';

const browser = await chromium.launch();
const page = await browser.newPage();

const chunkRequests = [];
page.on('request', (r) => {
  const u = r.url();
  if (u.endsWith('.js') && u.includes('/assets/')) chunkRequests.push(u.split('/').pop());
});
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('requestfailed', (r) => errors.push(`FAILED ${r.url()} ${r.failure()?.errorText}`));

await page.goto(`${base}/#/note/new`, { waitUntil: 'domcontentloaded' });
await page.waitForSelector('.cm-content', { timeout: 20000 });

const beforeCount = chunkRequests.length;

await page.locator('.cm-content').click();
await page.keyboard.type('```python\nimport os\ndef greet(name):\n    return name\n');
await page.waitForTimeout(2500);

const afterChunks = chunkRequests.slice(beforeCount);

// Python's lezer grammar emits keyword tokens for import/def/return.
const tokenClasses = await page.evaluate(() => {
  const out = new Set();
  for (const el of document.querySelectorAll('.cm-content [class*="tok-"]')) {
    for (const c of el.className.split(/\s+/)) if (c.startsWith('tok-')) out.add(c);
  }
  return [...out];
});
const keywordText = await page.evaluate(() => {
  const els = [...document.querySelectorAll('.cm-content .tok-keyword')];
  return els.map((e) => e.textContent).slice(0, 8);
});

await browser.close();

const lazyLoaded = afterChunks.length > 0;
const highlighted = tokenClasses.includes('tok-keyword');
console.log(
  JSON.stringify(
    {
      chunksFetchedAfterFence: afterChunks,
      lazyChunkLoaded: lazyLoaded,
      tokenClassesFound: tokenClasses,
      keywordTokens: keywordText,
      pythonHighlightingWorks: highlighted,
      errors,
      VERDICT: lazyLoaded && highlighted && errors.length === 0 ? 'PASS' : 'FAIL',
    },
    null,
    2,
  ),
);
process.exit(lazyLoaded && highlighted && errors.length === 0 ? 0 : 1);
