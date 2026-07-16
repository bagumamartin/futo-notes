import assert from 'node:assert/strict';
import { describe, it } from 'vitest';
import { MarkdownManager } from '@tiptap/markdown';
import { getCasesDir, loadSpecCases } from '../../../../markdown-spec/loader';
import { tiptapMarkdownExtensions } from './extensions';
import {
  LocalizedMarkdownSession,
  parseMarkdownWithSourceTokens,
  UnsupportedLocalizedMarkdownEditError,
} from './localizedMarkdown';
import { anchorMarkdownDocument } from './sourceAnchors';

function manager(): MarkdownManager {
  return new MarkdownManager({
    extensions: tiptapMarkdownExtensions(),
  });
}

function session(markdown: string, codec: MarkdownManager): LocalizedMarkdownSession {
  return new LocalizedMarkdownSession(
    markdown,
    codec,
    anchorMarkdownDocument(codec.parse(markdown)),
  );
}

function document(codec: MarkdownManager, markdown: string) {
  return anchorMarkdownDocument(codec.parse(markdown));
}

// eslint-disable-next-line max-lines-per-function -- One contract matrix keeps preservation guarantees and explicit gaps together.
describe('localized TipTap Markdown persistence', () => {
  it('proves the stock serializer normalizes untouched source', () => {
    const markdown = 'First __bold__.\n\n1) ordered\n';
    const codec = manager();

    assert.equal(codec.serialize(codec.parse(markdown)), 'First **bold**.\n\n1. ordered');
  });

  it('the single-pass parser matches TipTap across the complete Markdown corpus', () => {
    const codec = manager();
    for (const specCase of loadSpecCases(getCasesDir())) {
      assert.deepEqual(
        parseMarkdownWithSourceTokens(codec, specCase.markdown).document,
        codec.parse(specCase.markdown),
        specCase.name,
      );
    }
  });

  it('round-trips untouched source byte-for-byte', () => {
    const markdown = 'First __bold__.\r\n\r\n\r\n1) ordered  \r\n\r\nTrailing.\r\n';
    const codec = manager();
    const source = session(markdown, codec);

    assert.equal(source.serialize(document(codec, markdown)), markdown);
  });

  it('normalizes only the edited block', () => {
    const markdown = 'First plain.\n\nSecond __kept__ paragraph.\n\n1) third\n';
    const codec = manager();
    const source = session(markdown, codec);
    const edited = document(codec, 'First changed.\n\nSecond **kept** paragraph.\n\n1. third');

    assert.equal(
      source.serialize(edited),
      'First changed.\n\nSecond __kept__ paragraph.\n\n1) third\n',
    );
  });

  it('preserves CRLF source slices while editing one block', () => {
    const markdown = 'First plain.\r\n\r\nSecond __kept__ paragraph.\r\n';
    const codec = manager();
    const source = session(markdown, codec);
    const edited = document(codec, 'First changed.\n\nSecond **kept** paragraph.');

    assert.equal(source.serialize(edited), 'First changed.\r\n\r\nSecond __kept__ paragraph.\r\n');
  });

  it('contains Enter inside bold to the split paragraph region', () => {
    const markdown = 'Before __untouched__.\n\nPlain **bold** tail\n\n7) after\n';
    const codec = manager();
    const source = session(markdown, codec);
    const split = document(
      codec,
      'Before **untouched**.\n\nPlain **bo**\n\n**ld** tail\n\n7. after',
    );
    split.content![2].attrs!.sourceAnchor = 'split-new';
    split.content![3].attrs!.sourceAnchor = 'source-2';

    assert.equal(
      source.serialize(split),
      'Before __untouched__.\n\nPlain **bo**\n\n**ld** tail\n\n7) after\n',
    );
  });

  it('preserves untouched neighbors around list and table edits', () => {
    const markdown = [
      'Before __keep__.',
      '',
      '* first',
      '* second',
      '',
      '| Name | Value |',
      '| :--- | ---: |',
      '| A | old |',
      '',
      'After __keep__.',
      '',
    ].join('\n');
    const codec = manager();
    const source = session(markdown, codec);
    const edited = document(
      codec,
      [
        'Before **keep**.',
        '',
        '- first changed',
        '- second',
        '',
        '| Name | Value |',
        '| :--- | ---: |',
        '| A | changed |',
        '',
        'After **keep**.',
      ].join('\n'),
    );

    assert.equal(
      source.serialize(edited),
      [
        'Before __keep__.',
        '',
        '- first changed',
        '- second',
        '',
        '| Name | Value   |',
        '| :---- | -------: |',
        '| A    | changed |',
        '',
        'After __keep__.',
        '',
      ].join('\n'),
    );
  });

  it('fails closed when editing a block with syntax TipTap does not own', () => {
    const markdown = 'Keep <u>underlined</u> intact.\n\nEditable paragraph.\n';
    const codec = manager();
    const source = session(markdown, codec);

    assert.equal(
      source.serialize(document(codec, 'Keep <u>underlined</u> intact.\n\nEditable changed.')),
      'Keep <u>underlined</u> intact.\n\nEditable changed.\n',
    );
    assert.throws(
      () =>
        source.serialize(
          document(codec, 'Change <u>underlined</u> intact.\n\nEditable paragraph.'),
        ),
      UnsupportedLocalizedMarkdownEditError,
    );
  });

  it('fails closed for a document whose block structure cannot be mapped', () => {
    const markdown = 'See [example][ref].\n\n[ref]: https://example.com\n';
    const codec = manager();
    const source = session(markdown, codec);

    assert.equal(source.preservationMode, 'localized');
    assert.equal(source.serialize(document(codec, markdown)), markdown);
    assert.equal(
      source.serialize(document(codec, 'Changed [example][ref].\n\n[ref]: https://example.com')),
      'Changed [example][ref].\n\n[ref]: https://example.com\n',
    );
  });

  it('round-trips the complete Markdown behavior corpus unchanged', () => {
    const codec = manager();
    const cases = loadSpecCases(getCasesDir());
    let localized = 0;
    const exactOnly: string[] = [];

    assert.equal(cases.length, 268);
    for (const specCase of cases) {
      const source = session(specCase.markdown, codec);
      if (source.preservationMode === 'localized') localized += 1;
      else exactOnly.push(specCase.name);
      assert.equal(
        source.serialize(document(codec, specCase.markdown)),
        specCase.markdown,
        specCase.name,
      );
    }
    assert.deepEqual(exactOnly, []);
    assert.equal(localized, 268);
  });

  it('preserves every original corpus byte when appending a new block', () => {
    const codec = manager();
    const cases = loadSpecCases(getCasesDir());

    for (const specCase of cases) {
      const source = session(specCase.markdown, codec);
      if (source.preservationMode !== 'localized') continue;
      const current = document(codec, specCase.markdown);
      current.content = [
        ...(current.content ?? []),
        {
          type: 'paragraph',
          attrs: { sourceAnchor: 'appended' },
          content: [{ type: 'text', text: 'roundtrip sentinel' }],
        },
      ];

      const output = source.serialize(current);
      assert.ok(output.startsWith(specCase.markdown), specCase.name);
      assert.ok(output.endsWith('roundtrip sentinel'), specCase.name);
    }
  });

  it('preserves a wikilink while editing text in the same paragraph', () => {
    const markdown = 'Keep [[linked note]] intact.\n';
    const codec = manager();
    const source = session(markdown, codec);

    assert.equal(
      source.serialize(document(codec, 'Keep changed [[linked note]] intact.')),
      'Keep changed [[linked note]] intact.\n',
    );
  });

  const referenceLinkGaps = [
    {
      name: 'full reference link',
      source: 'See [Anthropic][anth] for more.\n\n[anth]: https://anthropic.com',
      edited: 'Changed [Anthropic][anth] for more.\n\n[anth]: https://anthropic.com',
    },
    {
      name: 'collapsed reference link',
      source: 'Look at [Claude][].\n\n[Claude]: https://claude.ai',
      edited: 'Changed [Claude][].\n\n[Claude]: https://claude.ai',
    },
    {
      name: 'shortcut reference link',
      source: 'Visit [example].\n\n[example]: https://example.com "Example title"',
      edited: 'Changed [example].\n\n[example]: https://example.com "Example title"',
    },
    {
      name: 'empty link',
      source: '[](https://example.com)\n\nEditable.',
      edited: '[](https://example.com)\n\nEditable changed.',
    },
  ];

  for (const gap of referenceLinkGaps) {
    it(`preserves ${gap.name} source while editing the note`, () => {
      const codec = manager();
      const source = session(gap.source, codec);

      assert.equal(source.serialize(document(codec, gap.edited)), gap.edited);
    });
  }
});
