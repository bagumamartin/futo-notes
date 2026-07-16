import {
  mergeAttributes,
  Node,
  nodeInputRule,
  nodePasteRule,
  type MarkdownToken,
} from '@tiptap/core';

const WIKILINK_AT_START = /^\[\[([^\]|\n]+?)(?:\|([^\]\n]+))?\]\]/;
const WIKILINK_INPUT = /(?:^|\s)(\[\[([^\]|\n]+?)(?:\|([^\]\n]+))?\]\])$/;
const WIKILINK_PASTE = /\[\[([^\]|\n]+?)(?:\|([^\]\n]+))?\]\]/g;

function attributes(match: RegExpMatchArray): { target: string; alias: string | null } {
  return {
    target: (match[2] ?? match[1]).trim(),
    alias: match[3]?.trim() || null,
  };
}

export const Wikilink = Node.create({
  name: 'wikilink',
  inline: true,
  group: 'inline',
  atom: true,
  selectable: true,

  addAttributes() {
    return {
      target: { default: '' },
      alias: { default: null },
    };
  },

  parseHTML() {
    return [
      {
        tag: 'a[data-wikilink]',
        getAttrs: (element) => {
          if (!(element instanceof HTMLElement)) return false;
          return {
            target: element.dataset.wikilink ?? '',
            alias: element.dataset.wikilinkAlias ?? null,
          };
        },
      },
    ];
  },

  renderHTML({ node, HTMLAttributes }) {
    const target = String(node.attrs.target ?? '');
    const alias = node.attrs.alias ? String(node.attrs.alias) : null;
    return [
      'a',
      mergeAttributes(HTMLAttributes, {
        class: 'tiptap-wikilink',
        href: `wikilink:${encodeURIComponent(target)}`,
        'data-wikilink': target,
        'data-wikilink-alias': alias,
      }),
      alias ?? target,
    ];
  },

  markdownTokenName: 'wikilink',

  markdownTokenizer: {
    name: 'wikilink',
    level: 'inline',
    start: '[[',
    tokenize: (source): MarkdownToken | undefined => {
      const match = WIKILINK_AT_START.exec(source);
      if (!match) return undefined;
      return {
        type: 'wikilink',
        raw: match[0],
        target: match[1].trim(),
        alias: match[2]?.trim() || null,
      };
    },
  },

  parseMarkdown: (token, helpers) =>
    helpers.createNode('wikilink', {
      target: token.target,
      alias: token.alias ?? null,
    }),

  renderMarkdown: (node) => {
    const target = String(node.attrs?.target ?? '');
    const alias = node.attrs?.alias ? String(node.attrs.alias) : '';
    return alias ? `[[${target}|${alias}]]` : `[[${target}]]`;
  },

  addInputRules() {
    return [
      nodeInputRule({
        find: WIKILINK_INPUT,
        type: this.type,
        getAttributes: attributes,
      }),
    ];
  },

  addPasteRules() {
    return [
      nodePasteRule({
        find: WIKILINK_PASTE,
        type: this.type,
        getAttributes: (match) => ({
          target: match[1].trim(),
          alias: match[2]?.trim() || null,
        }),
      }),
    ];
  },
});
