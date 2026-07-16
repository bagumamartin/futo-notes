import type { JSONContent, MarkdownToken } from '@tiptap/core';
import type { MarkdownManager } from '@tiptap/markdown';
import { sourceAnchorOf } from './sourceAnchors';

interface SourceBlock {
  anchor: string;
  index: number;
  content: string;
  trailing: string;
  definitions: string[];
  fingerprint: string;
  safeToSerialize: boolean;
}

export class UnsupportedLocalizedMarkdownEditError extends Error {
  constructor() {
    super('This note contains Markdown syntax the rich-text editor cannot safely rewrite');
    this.name = 'UnsupportedLocalizedMarkdownEditError';
  }
}

function canonicalValue(value: unknown, includeSourceAnchor = false): unknown {
  if (Array.isArray(value)) {
    return value.map((entry) => canonicalValue(entry, includeSourceAnchor));
  }
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(
          ([key, entry]) =>
            (includeSourceAnchor || key !== 'sourceAnchor') &&
            entry !== undefined &&
            entry !== null,
        )
        .sort(([left], [right]) => left.localeCompare(right))
        .map(([key, entry]) => [key, canonicalValue(entry, includeSourceAnchor)]),
    );
  }
  return value;
}

function fingerprint(content: JSONContent): string {
  return JSON.stringify(canonicalValue(content));
}

function anchoredFingerprint(content: JSONContent): string {
  return JSON.stringify(canonicalValue(content, true));
}

function persistentDocument(document: JSONContent): JSONContent {
  const content = (document.content ?? []).filter(
    (node) => node.type !== 'paragraph' || (node.content?.length ?? 0) > 0,
  );
  return { ...document, content };
}

function splitTrailingLines(raw: string): { content: string; trailing: string } {
  const match = raw.match(/(\r?\n(?:[ \t]*\r?\n)*[ \t]*)$/);
  if (!match) return { content: raw, trailing: '' };
  return {
    content: raw.slice(0, -match[1].length),
    trailing: match[1],
  };
}

function hasUnownedSourceSyntax(token: MarkdownToken): boolean {
  const raw = token.raw ?? '';
  return (
    token.type === 'html' ||
    /<\/?[A-Za-z][^>]*>/.test(raw) ||
    /(^|\n)\s*\[\^[^\]\n]+\](?::|\s)/.test(raw)
  );
}

function hasBlockSeparator(value: string, eol: '\n' | '\r\n'): boolean {
  return value.endsWith(eol + eol);
}

/**
 * TipTap owns the semantic document and every edit. This sidecar owns exact
 * source slices. Stable in-memory sourceAnchor attributes identify blocks
 * through duplicate content, deletes, and reorder transactions; matching
 * never guesses from semantic equality.
 */
export class LocalizedMarkdownSession {
  private readonly originalFingerprint: string;
  private readonly leading: string;
  private readonly blocks: SourceBlock[];
  private readonly blocksByAnchor: Map<string, SourceBlock>;
  private readonly canPatchBlocks: boolean;
  private readonly eol: '\n' | '\r\n';

  constructor(
    private readonly original: string,
    private readonly manager: MarkdownManager,
    baselineDocument?: JSONContent,
  ) {
    const parsedDocument = persistentDocument(manager.parse(original));
    const originalDocument = persistentDocument(baselineDocument ?? parsedDocument);
    this.originalFingerprint = anchoredFingerprint(originalDocument);
    this.eol = original.includes('\r\n') ? '\r\n' : '\n';

    let leading = '';
    const blocks: SourceBlock[] = [];
    let canPatchBlocks = Boolean(baselineDocument);
    const tokens = manager.instance.lexer(original) as MarkdownToken[];

    for (const token of tokens) {
      const raw = token.raw ?? '';
      if (token.type === 'space' || token.type === 'def') {
        if (blocks.length === 0) leading += raw;
        else {
          blocks[blocks.length - 1].trailing += raw;
          if (token.type === 'def') blocks[blocks.length - 1].definitions.push(raw);
        }
        continue;
      }

      const parts = splitTrailingLines(raw);
      blocks.push({
        anchor: '',
        index: blocks.length,
        content: parts.content,
        trailing: parts.trailing,
        definitions: [],
        fingerprint: '',
        safeToSerialize: !hasUnownedSourceSyntax(token),
      });
    }

    const parsedNodes = parsedDocument.content ?? [];
    const originalNodes = originalDocument.content ?? [];
    if (
      blocks.length !== parsedNodes.length ||
      blocks.length !== originalNodes.length ||
      parsedNodes.some((node, index) => node.type !== originalNodes[index].type)
    ) {
      canPatchBlocks = false;
    } else {
      blocks.forEach((block, index) => {
        const anchor = sourceAnchorOf(originalNodes[index]);
        if (!anchor) {
          canPatchBlocks = false;
          return;
        }
        block.anchor = anchor;
        block.fingerprint = fingerprint(originalNodes[index]);
      });
    }

    this.leading = leading;
    this.blocks = blocks;
    this.blocksByAnchor = new Map(blocks.map((block) => [block.anchor, block]));
    this.canPatchBlocks = canPatchBlocks;
  }

  get preservationMode(): 'localized' | 'exact-only' {
    return this.canPatchBlocks ? 'localized' : 'exact-only';
  }

  serialize(document: JSONContent): string {
    const persistent = persistentDocument(document);
    if (anchoredFingerprint(persistent) === this.originalFingerprint) return this.original;
    if (!this.canPatchBlocks) throw new UnsupportedLocalizedMarkdownEditError();

    const currentNodes = persistent.content ?? [];
    let output = this.leading;
    let previousBlock: SourceBlock | null = null;
    const emittedDefinitions = new Set<SourceBlock>();

    for (let index = 0; index < currentNodes.length; index += 1) {
      const node = currentNodes[index];
      const anchor = sourceAnchorOf(node);
      const block = anchor ? this.blocksByAnchor.get(anchor) : undefined;

      const followsOriginalNeighbor =
        block && previousBlock && block.index === previousBlock.index + 1;
      if (index > 0 && !followsOriginalNeighbor && !hasBlockSeparator(output, this.eol)) {
        output += output.endsWith(this.eol) ? this.eol : this.eol + this.eol;
      }

      if (block?.safeToSerialize === false && fingerprint(node) !== block.fingerprint) {
        throw new UnsupportedLocalizedMarkdownEditError();
      }

      output +=
        block && fingerprint(node) === block.fingerprint
          ? block.content
          : this.serializedBlock(node);
      if (block) output += block.trailing;
      if (block?.definitions.length) emittedDefinitions.add(block);
      previousBlock = block ?? null;
    }

    const orphanedDefinitions = this.blocks
      .filter((block) => block.definitions.length > 0 && !emittedDefinitions.has(block))
      .flatMap((block) => block.definitions);
    for (const definition of orphanedDefinitions) {
      if (output && !hasBlockSeparator(output, this.eol)) {
        output += output.endsWith(this.eol) ? this.eol : this.eol + this.eol;
      }
      output += definition.replace(/\r?\n/g, this.eol);
    }

    // Preserve the original terminal newline convention for an edited final
    // source block. New terminal blocks intentionally have no forced newline.
    if (
      currentNodes.length > 0 &&
      previousBlock &&
      this.blocks[this.blocks.length - 1]?.anchor === previousBlock.anchor &&
      previousBlock.trailing &&
      !output.endsWith(previousBlock.trailing)
    ) {
      output += previousBlock.trailing;
    }
    return output;
  }

  private serializedBlock(node: JSONContent): string {
    return this.manager
      .serialize(node)
      .replace(/^(?:\r?\n)+|(?:\r?\n)+$/g, '')
      .replace(/\r?\n/g, this.eol);
  }
}
