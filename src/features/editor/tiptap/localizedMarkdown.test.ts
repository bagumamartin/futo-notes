import assert from 'node:assert/strict';
import { describe, it } from 'vitest';
import StarterKit from '@tiptap/starter-kit';
import { TableKit } from '@tiptap/extension-table';
import TaskList from '@tiptap/extension-task-list';
import TaskItem from '@tiptap/extension-task-item';
import Image from '@tiptap/extension-image';
import { MarkdownManager } from '@tiptap/markdown';
import { getCasesDir, loadSpecCases } from '../../../../markdown-spec/loader';
import {
  LocalizedMarkdownSession,
  UnsupportedLocalizedMarkdownEditError,
} from './localizedMarkdown';

function manager(): MarkdownManager {
  return new MarkdownManager({
    extensions: [StarterKit, TaskList, TaskItem, Image, TableKit],
  });
}

// eslint-disable-next-line max-lines-per-function -- One contract matrix keeps preservation guarantees and explicit gaps together.
describe('localized TipTap Markdown persistence', () => {
  it('proves the stock serializer normalizes untouched source', () => {
    const markdown = 'First __bold__.\n\n1) ordered\n';
    const codec = manager();

    assert.equal(codec.serialize(codec.parse(markdown)), 'First **bold**.\n\n1. ordered');
  });

  it('round-trips untouched source byte-for-byte', () => {
    const markdown = 'First __bold__.\r\n\r\n\r\n1) ordered  \r\n\r\nTrailing.\r\n';
    const codec = manager();
    const session = new LocalizedMarkdownSession(markdown, codec);

    assert.equal(session.serialize(codec.parse(markdown)), markdown);
  });

  it('normalizes only the edited block', () => {
    const markdown = 'First plain.\n\nSecond __kept__ paragraph.\n\n1) third\n';
    const codec = manager();
    const session = new LocalizedMarkdownSession(markdown, codec);
    const edited = codec.parse('First changed.\n\nSecond **kept** paragraph.\n\n1. third');

    assert.equal(
      session.serialize(edited),
      'First changed.\n\nSecond __kept__ paragraph.\n\n1) third\n',
    );
  });

  it('contains Enter inside bold to the split paragraph region', () => {
    const markdown = 'Before __untouched__.\n\nPlain **bold** tail\n\n7) after\n';
    const codec = manager();
    const session = new LocalizedMarkdownSession(markdown, codec);
    const split = codec.parse('Before **untouched**.\n\nPlain **bo**\n\n**ld** tail\n\n7. after');

    assert.equal(
      session.serialize(split),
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
    const session = new LocalizedMarkdownSession(markdown, codec);
    const edited = codec.parse(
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
      session.serialize(edited),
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
    const markdown = 'Keep [[linked note]] intact.\n\nEditable paragraph.\n';
    const codec = manager();
    const session = new LocalizedMarkdownSession(markdown, codec);

    assert.equal(
      session.serialize(codec.parse('Keep [[linked note]] intact.\n\nEditable changed.')),
      'Keep [[linked note]] intact.\n\nEditable changed.\n',
    );
    assert.throws(
      () => session.serialize(codec.parse('Change [[linked note]] intact.\n\nEditable paragraph.')),
      UnsupportedLocalizedMarkdownEditError,
    );
  });

  it('fails closed for a document whose block structure cannot be mapped', () => {
    const markdown = 'See [example][ref].\n\n[ref]: https://example.com\n';
    const codec = manager();
    const session = new LocalizedMarkdownSession(markdown, codec);

    assert.equal(session.preservationMode, 'exact-only');
    assert.equal(session.serialize(codec.parse(markdown)), markdown);
    assert.throws(
      () => session.serialize(codec.parse('Changed [example][ref].\n\n[ref]: https://example.com')),
      UnsupportedLocalizedMarkdownEditError,
    );
  });

  it('round-trips the complete Markdown behavior corpus unchanged', () => {
    const codec = manager();
    const cases = loadSpecCases(getCasesDir());
    let localized = 0;

    assert.equal(cases.length, 268);
    for (const specCase of cases) {
      const session = new LocalizedMarkdownSession(specCase.markdown, codec);
      if (session.preservationMode === 'localized') localized += 1;
      assert.equal(
        session.serialize(codec.parse(specCase.markdown)),
        specCase.markdown,
        specCase.name,
      );
    }
    assert.equal(localized, 264);
  });

  it('preserves every original corpus byte when appending a new block', () => {
    const codec = manager();
    const cases = loadSpecCases(getCasesDir());

    for (const specCase of cases) {
      const session = new LocalizedMarkdownSession(specCase.markdown, codec);
      if (session.preservationMode !== 'localized') continue;
      const document = codec.parse(specCase.markdown);
      document.content = [
        ...(document.content ?? []),
        {
          type: 'paragraph',
          content: [{ type: 'text', text: 'roundtrip sentinel' }],
        },
      ];

      const output = session.serialize(document);
      assert.ok(output.startsWith(specCase.markdown), specCase.name);
      assert.ok(output.endsWith('roundtrip sentinel'), specCase.name);
    }
  });

  it.fails('preserves a wikilink while editing text in the same paragraph', () => {
    const markdown = 'Keep [[linked note]] intact.\n';
    const codec = manager();
    const session = new LocalizedMarkdownSession(markdown, codec);

    assert.equal(
      session.serialize(codec.parse('Keep changed [[linked note]] intact.')),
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
    it.fails(`preserves ${gap.name} source while editing the note`, () => {
      const codec = manager();
      const session = new LocalizedMarkdownSession(gap.source, codec);

      assert.equal(session.serialize(codec.parse(gap.edited)), gap.edited);
    });
  }
});
