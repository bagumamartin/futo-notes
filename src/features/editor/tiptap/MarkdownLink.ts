import { mergeAttributes, Node } from '@tiptap/core';
import Link from '@tiptap/extension-link';

type ReferenceStyle = 'full' | 'collapsed' | 'shortcut';

function referenceAttributes(raw: string): {
  referenceId: string;
  referenceStyle: ReferenceStyle;
} | null {
  const full = raw.match(/^\[[^\]]*\]\[([^\]]+)\]$/);
  if (full) return { referenceId: full[1], referenceStyle: 'full' };
  if (/^\[[^\]]+\]\[\]$/.test(raw)) {
    return {
      referenceId: raw.slice(1, raw.indexOf(']')),
      referenceStyle: 'collapsed',
    };
  }
  if (/^\[[^\]]+\]$/.test(raw)) {
    return {
      referenceId: raw.slice(1, -1),
      referenceStyle: 'shortcut',
    };
  }
  return null;
}

export const MarkdownLink = Link.extend({
  addAttributes() {
    return {
      ...(this.parent?.() ?? {}),
      referenceId: {
        default: null,
        rendered: false,
      },
      referenceStyle: {
        default: null,
        rendered: false,
      },
    };
  },

  parseMarkdown: (token, helpers) => {
    const reference = referenceAttributes(token.raw ?? '');
    return helpers.applyMark('link', helpers.parseInline(token.tokens ?? []), {
      href: token.href,
      title: token.title || null,
      referenceId: reference?.referenceId ?? null,
      referenceStyle: reference?.referenceStyle ?? null,
    });
  },

  renderMarkdown: (node, helpers) => {
    const text = helpers.renderChildren(node);
    const referenceId = node.attrs?.referenceId as string | null;
    const referenceStyle = node.attrs?.referenceStyle as ReferenceStyle | null;
    if (referenceId && referenceStyle === 'full') return `[${text}][${referenceId}]`;
    if (referenceStyle === 'collapsed') return `[${text}][]`;
    if (referenceStyle === 'shortcut') return `[${text}]`;

    const href = node.attrs?.href ?? '';
    const title = node.attrs?.title ?? '';
    return title ? `[${text}](${href} "${title}")` : `[${text}](${href})`;
  },
});

const EMPTY_LINK = /^\[\]\((\S+?)(?:\s+["']([^"']*)["'])?\)/;

export const EmptyMarkdownLink = Node.create({
  name: 'emptyMarkdownLink',
  inline: true,
  group: 'inline',
  atom: true,

  addAttributes() {
    return {
      href: { default: '' },
      title: { default: null },
    };
  },

  parseHTML() {
    return [{ tag: 'a[data-empty-markdown-link]' }];
  },

  renderHTML({ node, HTMLAttributes }) {
    return [
      'a',
      mergeAttributes(HTMLAttributes, {
        class: 'tiptap-empty-link',
        href: node.attrs.href,
        title: node.attrs.title,
        'data-empty-markdown-link': '',
        'aria-label': `Empty link to ${node.attrs.href}`,
      }),
      '↗',
    ];
  },

  markdownTokenName: 'emptyMarkdownLink',
  markdownTokenizer: {
    name: 'emptyMarkdownLink',
    level: 'inline',
    start: '[](',
    tokenize: (source) => {
      const match = EMPTY_LINK.exec(source);
      if (!match) return undefined;
      return {
        type: 'emptyMarkdownLink',
        raw: match[0],
        href: match[1],
        title: match[2] ?? null,
      };
    },
  },
  parseMarkdown: (token, helpers) =>
    helpers.createNode('emptyMarkdownLink', {
      href: token.href,
      title: token.title ?? null,
    }),
  renderMarkdown: (node) => {
    const href = String(node.attrs?.href ?? '');
    const title = node.attrs?.title ? ` "${String(node.attrs.title)}"` : '';
    return `[](${href}${title})`;
  },
});
