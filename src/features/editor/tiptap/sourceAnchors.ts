import { Extension, type JSONContent } from '@tiptap/core';
import { Plugin } from '@tiptap/pm/state';

export const SOURCE_ANCHOR_ATTRIBUTE = 'sourceAnchor';

const TOP_LEVEL_NODE_TYPES = [
  'paragraph',
  'heading',
  'blockquote',
  'codeBlock',
  'bulletList',
  'orderedList',
  'taskList',
  'horizontalRule',
  'image',
  'table',
];

let generatedAnchor = 0;

function nextAnchor(): string {
  generatedAnchor += 1;
  return `new-${Date.now().toString(36)}-${generatedAnchor.toString(36)}`;
}

export function sourceAnchorOf(node: JSONContent): string | null {
  const value = node.attrs?.[SOURCE_ANCHOR_ATTRIBUTE];
  return typeof value === 'string' && value ? value : null;
}

export function anchorMarkdownDocument(document: JSONContent): JSONContent {
  return {
    ...document,
    content: (document.content ?? []).map((node, index) => ({
      ...node,
      attrs: {
        ...node.attrs,
        [SOURCE_ANCHOR_ATTRIBUTE]: sourceAnchorOf(node) ?? `source-${index}`,
      },
    })),
  };
}

/**
 * Source anchors are in-memory ProseMirror attributes. They never enter
 * Markdown or copied HTML. Normal node edits and reorder transactions carry
 * them forward; newly split, pasted, or duplicated blocks receive fresh IDs.
 */
export const SourceAnchors = Extension.create({
  name: 'sourceAnchors',

  addGlobalAttributes() {
    return [
      {
        types: TOP_LEVEL_NODE_TYPES,
        attributes: {
          [SOURCE_ANCHOR_ATTRIBUTE]: {
            default: null,
            rendered: false,
            keepOnSplit: false,
          },
        },
      },
    ];
  },

  addProseMirrorPlugins() {
    return [
      new Plugin({
        appendTransaction: (transactions, _oldState, newState) => {
          if (!transactions.some((transaction) => transaction.docChanged)) return null;

          const seen = new Set<string>();
          const replacements: Array<{ position: number; anchor: string }> = [];
          newState.doc.forEach((node, position) => {
            const anchor = node.attrs[SOURCE_ANCHOR_ATTRIBUTE] as string | null;
            if (anchor && !seen.has(anchor)) {
              seen.add(anchor);
              return;
            }

            const replacement = nextAnchor();
            seen.add(replacement);
            replacements.push({ position, anchor: replacement });
          });

          if (replacements.length === 0) return null;
          const transaction = newState.tr;
          for (const replacement of replacements) {
            const node = transaction.doc.nodeAt(replacement.position);
            if (!node) continue;
            transaction.setNodeMarkup(replacement.position, undefined, {
              ...node.attrs,
              [SOURCE_ANCHOR_ATTRIBUTE]: replacement.anchor,
            });
          }
          return transaction.setMeta('addToHistory', false);
        },
      }),
    ];
  },
});
