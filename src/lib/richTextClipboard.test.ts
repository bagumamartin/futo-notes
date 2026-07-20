// @vitest-environment jsdom

import { describe, expect, it } from 'vitest';
import { richClipboardHtmlToMarkdown } from './richTextClipboard';

describe('rich clipboard HTML to Markdown', () => {
  it('preserves inline marks', () => {
    expect(richClipboardHtmlToMarkdown('<strong>bold</strong> and <em>italic</em>'))
      .toBe('**bold** and *italic*');
  });

  it('preserves safe links', () => {
    expect(richClipboardHtmlToMarkdown('<a href="https://example.com">home</a>'))
      .toBe('[home](https://example.com)');
  });

  it('drops dangerous link destinations without dropping their text', () => {
    expect(richClipboardHtmlToMarkdown('<a href="javascript:alert(1)">home</a>'))
      .toBe('home');
  });

  it('preserves paragraph boundaries', () => {
    expect(richClipboardHtmlToMarkdown('<p>one</p><p>two</p>')).toBe('one\n\ntwo');
  });

  it('preserves unordered and ordered lists', () => {
    expect(richClipboardHtmlToMarkdown('<ul><li>one</li><li>two</li></ul>'))
      .toBe('- one\n- two');
    expect(richClipboardHtmlToMarkdown('<ol start="3"><li>three</li><li>four</li></ol>'))
      .toBe('3. three\n4. four');
  });

  it('preserves headings, quotes, code, and strikethrough', () => {
    expect(richClipboardHtmlToMarkdown(
      '<h2>Title</h2><blockquote><p>Quote</p></blockquote><p><del>gone</del> <code>x</code></p>',
    )).toBe('## Title\n\n> Quote\n\n~~gone~~ `x`');
  });
});
