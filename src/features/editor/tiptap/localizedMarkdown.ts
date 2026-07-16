import type { JSONContent, MarkdownToken } from '@tiptap/core';
import type { MarkdownManager } from '@tiptap/markdown';

interface SourceBlock {
  content: string;
  trailing: string;
  fingerprint: string;
  safeToSerialize: boolean;
}

interface Match {
  baseline: number;
  current: number;
}

export class UnsupportedLocalizedMarkdownEditError extends Error {
  constructor() {
    super('This note contains Markdown syntax the rich-text editor cannot safely rewrite');
    this.name = 'UnsupportedLocalizedMarkdownEditError';
  }
}

function canonicalValue(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonicalValue);
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([, entry]) => entry !== undefined && entry !== null)
        .sort(([left], [right]) => left.localeCompare(right))
        .map(([key, entry]) => [key, canonicalValue(entry)]),
    );
  }
  return value;
}

function fingerprint(content: JSONContent): string {
  return JSON.stringify(canonicalValue(content));
}

function persistentDocument(document: JSONContent): JSONContent {
  // Extra Markdown blank lines become empty top-level paragraphs in TipTap.
  // They carry no Markdown semantics, so the source sidecar owns those bytes
  // until the user turns one into actual content.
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
    /\[\[[^\]\n]+\]\]/.test(raw) ||
    /(^|\n)\s*\[\^[^\]\n]+\](?::|\s)/.test(raw)
  );
}

function lcsMatches(baseline: readonly string[], current: readonly string[]): Match[] {
  const rows = baseline.length + 1;
  const columns = current.length + 1;
  const lengths = Array.from({ length: rows }, () => Array<number>(columns).fill(0));

  for (let left = baseline.length - 1; left >= 0; left -= 1) {
    for (let right = current.length - 1; right >= 0; right -= 1) {
      lengths[left][right] =
        baseline[left] === current[right]
          ? lengths[left + 1][right + 1] + 1
          : Math.max(lengths[left + 1][right], lengths[left][right + 1]);
    }
  }

  const matches: Match[] = [];
  let left = 0;
  let right = 0;
  while (left < baseline.length && right < current.length) {
    if (baseline[left] === current[right]) {
      matches.push({ baseline: left, current: right });
      left += 1;
      right += 1;
    } else if (lengths[left + 1][right] >= lengths[left][right + 1]) {
      left += 1;
    } else {
      right += 1;
    }
  }
  return matches;
}

/**
 * TipTap owns the semantic document and every edit. This sidecar owns only
 * Markdown persistence: unchanged top-level nodes reuse their original byte
 * slices, and changed regions alone go through TipTap's serializer.
 */
export class LocalizedMarkdownSession {
  private readonly originalFingerprint: string;
  private readonly leading: string;
  private readonly blocks: SourceBlock[];
  private readonly canPatchBlocks: boolean;
  private readonly eol: '\n' | '\r\n';

  constructor(
    private readonly original: string,
    private readonly manager: MarkdownManager,
    baselineDocument?: JSONContent,
  ) {
    const parsedDocument = persistentDocument(manager.parse(original));
    const originalDocument = persistentDocument(baselineDocument ?? parsedDocument);
    this.originalFingerprint = fingerprint(originalDocument);
    this.eol = original.includes('\r\n') ? '\r\n' : '\n';

    let leading = '';
    const blocks: SourceBlock[] = [];
    let canPatchBlocks = true;
    const tokens = manager.instance.lexer(original) as MarkdownToken[];

    for (const token of tokens) {
      const raw = token.raw ?? '';
      if (token.type === 'space') {
        if (blocks.length === 0) leading += raw;
        else blocks[blocks.length - 1].trailing += raw;
        continue;
      }

      const parsed = manager.parse(raw).content ?? [];
      if (parsed.length !== 1) {
        canPatchBlocks = false;
        continue;
      }
      const parts = splitTrailingLines(raw);
      blocks.push({
        content: parts.content,
        trailing: parts.trailing,
        fingerprint: fingerprint(parsed[0]),
        safeToSerialize: !hasUnownedSourceSyntax(token),
      });
    }

    const parsedNodes = parsedDocument.content ?? [];
    const originalNodes = originalDocument.content ?? [];
    if (
      blocks.length !== parsedNodes.length ||
      blocks.length !== originalNodes.length ||
      blocks.some((block, index) => block.fingerprint !== fingerprint(parsedNodes[index])) ||
      parsedNodes.some((node, index) => node.type !== originalNodes[index].type)
    ) {
      canPatchBlocks = false;
    } else {
      // ProseMirror schemas materialize default attributes (table cell spans,
      // ordered-list start values, mark defaults) that TipTap's Markdown JSON
      // omits. Anchor source slices to the actual editor document so those
      // defaults never masquerade as user edits.
      blocks.forEach((block, index) => {
        block.fingerprint = fingerprint(originalNodes[index]);
      });
    }

    this.leading = leading;
    this.blocks = blocks;
    this.canPatchBlocks = canPatchBlocks;
  }

  get preservationMode(): 'localized' | 'exact-only' {
    return this.canPatchBlocks ? 'localized' : 'exact-only';
  }

  serialize(document: JSONContent): string {
    const persistent = persistentDocument(document);
    if (fingerprint(persistent) === this.originalFingerprint) return this.original;
    if (!this.canPatchBlocks) throw new UnsupportedLocalizedMarkdownEditError();

    const currentNodes = persistent.content ?? [];
    const matches = lcsMatches(
      this.blocks.map((block) => block.fingerprint),
      currentNodes.map(fingerprint),
    );

    let output = this.leading;
    let baselineStart = 0;
    let currentStart = 0;
    for (let matchIndex = 0; matchIndex <= matches.length; matchIndex += 1) {
      const match = matches[matchIndex];
      const baselineEnd = match?.baseline ?? this.blocks.length;
      const currentEnd = match?.current ?? currentNodes.length;
      output += this.serializeChangedRegion(
        this.blocks.slice(baselineStart, baselineEnd),
        currentNodes.slice(currentStart, currentEnd),
        Boolean(match),
      );

      if (match) {
        const block = this.blocks[match.baseline];
        output += block.content + block.trailing;
        baselineStart = match.baseline + 1;
        currentStart = match.current + 1;
      }
    }
    return output;
  }

  private serializeChangedRegion(
    baseline: readonly SourceBlock[],
    current: readonly JSONContent[],
    hasFollowingMatch: boolean,
  ): string {
    if (baseline.some((block) => !block.safeToSerialize)) {
      throw new UnsupportedLocalizedMarkdownEditError();
    }
    if (current.length === 0) return '';

    if (baseline.length === current.length) {
      return current
        .map((node, index) => this.serializedBlock(node) + baseline[index].trailing)
        .join('');
    }

    const rendered = current.map((node) => this.serializedBlock(node)).join(this.eol + this.eol);
    const originalTrailing = baseline[baseline.length - 1]?.trailing ?? '';
    const trailing = originalTrailing || (hasFollowingMatch ? this.eol + this.eol : '');
    return rendered + trailing;
  }

  private serializedBlock(node: JSONContent): string {
    return this.manager
      .serialize(node)
      .replace(/^(?:\r?\n)+|(?:\r?\n)+$/g, '')
      .replace(/\r?\n/g, this.eol);
  }
}
