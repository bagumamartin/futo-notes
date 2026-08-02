// Production-build check for the curated code-fence language set:
// every kept language must still highlight, and a dropped one must render as a
// plain code block without throwing.
import { chromium } from '@playwright/test';

const base = process.argv[2] || 'http://localhost:4173';
const CASES = [
  { lang: 'py', code: 'import os\ndef greet(n):\n    return n\n', kept: true },
  { lang: 'rs', code: 'fn main() {\n    let x = 1;\n}\n', kept: true },
  { lang: 'kt', code: 'fun main() {\n    val x = 1\n}\n', kept: true },
  { lang: 'sh', code: 'for f in *; do\n  echo "$f"\ndone\n', kept: true },
  { lang: 'cs', code: 'class A {\n  void B() {}\n}\n', kept: true },
  { lang: 'ts', code: 'const x: number = 1;\nfunction f() {}\n', kept: true },
  { lang: 'yml', code: 'key: value\nlist:\n  - a\n', kept: true },
  { lang: 'ruby', code: 'def hi\n  puts 1\nend\n', kept: true },
  { lang: 'cobol', code: 'IDENTIFICATION DIVISION.\n', kept: false },
];

const browser = await chromium.launch();
const results = [];
const errors = [];

for (const c of CASES) {
  const page = await browser.newPage();
  page.on('pageerror', (e) => errors.push(`${c.lang}: ${String(e)}`));
  await page.goto(`${base}/#/note/new`, { waitUntil: 'domcontentloaded' });
  await page.waitForSelector('.cm-content', { timeout: 20000 });
  await page.locator('.cm-content').click();
  await page.keyboard.type('```' + c.lang + '\n' + c.code);
  await page.waitForTimeout(2000);

  const info = await page.evaluate(() => {
    const toks = new Set();
    for (const el of document.querySelectorAll('.cm-content [class*="tok-"]')) {
      for (const cl of el.className.split(/\s+/)) if (cl.startsWith('tok-')) toks.add(cl);
    }
    return {
      tokens: [...toks],
      codeBlockLines: document.querySelectorAll('.cm-md-code-block').length,
    };
  });
  await page.close();

  // Fence markers themselves always carry tok-meta/tok-labelName; a grammar
  // that actually loaded additionally colours the code (keyword/number/string).
  const FENCE_ONLY = new Set(['tok-meta', 'tok-labelName']);
  const grammarTokens = info.tokens.filter((t) => !FENCE_ONLY.has(t));
  results.push({
    lang: c.lang,
    kept: c.kept,
    tokens: info.tokens,
    grammarTokens,
    // Kept: the grammar coloured the code. Dropped: renders inertly, no throw.
    ok: c.kept ? grammarTokens.length > 0 : grammarTokens.length === 0,
  });
}
await browser.close();

const pass = results.every((r) => r.ok) && errors.length === 0;
console.log(JSON.stringify({ results, errors, VERDICT: pass ? 'PASS' : 'FAIL' }, null, 2));
process.exit(pass ? 0 : 1);
