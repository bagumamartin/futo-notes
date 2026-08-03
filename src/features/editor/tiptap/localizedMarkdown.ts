import type { JSONContent, MarkdownToken } from '@tiptap/core';
import type { MarkdownManager } from '@tiptap/markdown';
import type { Node as ProseMirrorNode } from '@tiptap/pm/model';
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

/**
 * Why a note fell back to `exact-only`, where every edit throws. Surfaced so a
 * blocked note can be diagnosed (and counted across a real vault) rather than
 * just observed to be unhappy.
 */
export type LocalizedMarkdownBlocker =
  | 'none'
  | 'missingBaseline'
  | 'tokenRawMismatch'
  | 'incompleteSourceCoverage'
  | 'blockNodeMismatch'
  | 'missingSourceAnchor';

export interface LocalizedMarkdownSerializationStats {
  visitedBlocks: number;
  fingerprintedBlocks: number;
  serializedBlocks: number;
}

interface TokenAwareMarkdownManager {
  activeParseLexer: unknown;
  parseTokens(tokens: MarkdownToken[], parseImplicitEmptyParagraphs: boolean): JSONContent[];
}

/**
 * TipTap's public parse() discards the Marked token stream, but the exact
 * source sidecar needs those same tokens. With our exactly pinned TipTap
 * version, use the manager's parseTokens implementation once so loading a
 * large note does not lex the entire Markdown document twice.
 */
export function parseMarkdownWithSourceTokens(
  manager: MarkdownManager,
  markdown: string,
): { document: JSONContent; tokens: MarkdownToken[] } {
  const internal = manager as unknown as TokenAwareMarkdownManager;
  if (typeof internal.parseTokens !== 'function') {
    throw new Error('The pinned TipTap Markdown manager no longer exposes parseTokens');
  }

  const marked = manager.instance;
  const lexer = new marked.Lexer(marked.defaults);
  const previousLexer = internal.activeParseLexer;
  internal.activeParseLexer = lexer;
  try {
    const tokens = lexer.lex(markdown) as MarkdownToken[];
    return {
      document: {
        type: 'doc',
        content: internal.parseTokens(tokens, true),
      },
      tokens,
    };
  } finally {
    internal.activeParseLexer = previousLexer;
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

/**
 * marked's core tokenizers emit the blank line between two blocks as its own
 * `space` token, but an extension tokenizer may swallow it into the following
 * token's `raw` instead (TipTap's task-list extension does). A block slice that
 * hides the separator inside its own content loses it as soon as the block is
 * edited, because serializing a block trims its leading newlines. Splitting
 * leading blank lines back out — the same normalization `space` tokens already
 * get — keeps that corruption impossible whichever tokenizer produced the token.
 */
function splitLeadingLines(raw: string): { separator: string; content: string } {
  const match = raw.match(/^(?:[ \t]*\r?\n)+/);
  if (!match || match[0].length === raw.length) return { separator: '', content: raw };
  return { separator: match[0], content: raw.slice(match[0].length) };
}

/**
 * marked's list tokenizer drops trailing spaces before a line break, so a source
 * line ending in whitespace (a bare `"* "` bullet is the common case) carries
 * bytes the token raw never mentions. Skip that run only when the next
 * meaningful character really is the break the raw expects, so indentation
 * belonging to a following line is never swallowed. The returned slice still
 * comes from the source, which keeps the recovered whitespace byte-exact.
 */
function skipSpacesBeforeBreak(source: string, offset: number): number {
  let cursor = offset;
  while (source[cursor] === ' ' || source[cursor] === '\t') cursor += 1;
  if (cursor === offset) return offset;
  const next = source[cursor];
  return next === '\n' || next === '\r' || next === undefined ? cursor : offset;
}

function consumeExactTokenRaw(
  source: string,
  offset: number,
  normalizedRaw: string,
): { raw: string; nextOffset: number } | null {
  let sourceOffset = offset;
  for (let rawOffset = 0; rawOffset < normalizedRaw.length; rawOffset += 1) {
    const expected = normalizedRaw[rawOffset];
    if (expected === '\n') sourceOffset = skipSpacesBeforeBreak(source, sourceOffset);
    const current = source[sourceOffset];
    if (
      current === undefined &&
      expected === '\n' &&
      /^\n*$/.test(normalizedRaw.slice(rawOffset))
    ) {
      return { raw: source.slice(offset, sourceOffset), nextOffset: sourceOffset };
    }
    if (current === '\r') {
      const width = source[sourceOffset + 1] === '\n' ? 2 : 1;
      if (expected !== '\n') return null;
      sourceOffset += width;
    } else {
      if (current !== expected) return null;
      sourceOffset += 1;
    }
  }
  return { raw: source.slice(offset, sourceOffset), nextOffset: sourceOffset };
}

/**
 * A block marked here can never be re-serialized, even when the edit is
 * harmless, so the test has to be narrow. Two things genuinely cannot survive:
 * a raw HTML block, and inline HTML in prose — TipTap keeps the tag as text and
 * re-emits it entity-escaped (`<u>x</u>` becomes `&lt;u&gt;x&lt;/u&gt;`), which
 * the round-trip check in `serializedBlock` cannot see because the entities
 * decode back to the same text.
 *
 * Everything else is now left to that round-trip check, which is precise where
 * a source scan can only guess. Dropped from the old scan: tag-shaped text
 * inside code (a fenced or indented code block, or an inline code span, all
 * verified to round-trip byte-exactly — this was the single largest cause of
 * un-editable notes in the vault) and footnote references, whose loss the
 * round-trip check detects on its own.
 */
function hasUnownedSourceSyntax(token: MarkdownToken): boolean {
  if (token.type === 'html') return true;
  if (token.type === 'code') return false;
  const outsideInlineCode = (token.raw ?? '').replace(/`+[^`]*`+/g, '');
  // A real tag name is followed by whitespace, `/`, or `>` — which keeps angle
  // autolinks (`<https://example.com>`, `<name@example.com>`) out of the match.
  return /<\/?[A-Za-z][A-Za-z0-9-]*(?:\s[^>]*)?\/?>/.test(outsideInlineCode);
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
  private readonly blocker: LocalizedMarkdownBlocker;
  private readonly eol: '\n' | '\r\n';
  private proseMirrorNodesByAnchor = new Map<string, ProseMirrorNode>();
  private fingerprintsByAnchor = new Map<string, string>();
  private renderedByAnchor = new Map<string, string>();
  private stats: LocalizedMarkdownSerializationStats = {
    visitedBlocks: 0,
    fingerprintedBlocks: 0,
    serializedBlocks: 0,
  };

  constructor(
    private readonly original: string,
    private readonly manager: MarkdownManager,
    baselineDocument?: JSONContent,
    baselineProseMirrorDocument?: ProseMirrorNode,
    alreadyParsedDocument?: JSONContent,
    sourceTokens?: MarkdownToken[],
  ) {
    const parsedDocument = persistentDocument(alreadyParsedDocument ?? manager.parse(original));
    const originalDocument = persistentDocument(baselineDocument ?? parsedDocument);
    this.originalFingerprint = anchoredFingerprint(originalDocument);
    this.eol = original.includes('\r\n') ? '\r\n' : '\n';

    let leading = '';
    const blocks: SourceBlock[] = [];
    let canPatchBlocks = Boolean(baselineDocument);
    let blocker: LocalizedMarkdownBlocker = canPatchBlocks ? 'none' : 'missingBaseline';
    const tokens = sourceTokens ?? (manager.instance.lexer(original) as MarkdownToken[]);
    let sourceOffset = 0;

    for (const token of tokens) {
      const normalizedRaw = token.raw ?? '';
      const exact = consumeExactTokenRaw(original, sourceOffset, normalizedRaw);
      const raw = exact?.raw ?? normalizedRaw.replace(/\r?\n/g, this.eol);
      if (exact) sourceOffset = exact.nextOffset;
      else {
        if (canPatchBlocks) blocker = 'tokenRawMismatch';
        canPatchBlocks = false;
      }
      if (token.type === 'space' || token.type === 'def') {
        if (blocks.length === 0) leading += raw;
        else {
          blocks[blocks.length - 1].trailing += raw;
          if (token.type === 'def') blocks[blocks.length - 1].definitions.push(raw);
        }
        continue;
      }

      const { separator, content } = splitLeadingLines(raw);
      if (separator) {
        if (blocks.length === 0) leading += separator;
        else blocks[blocks.length - 1].trailing += separator;
      }

      const parts = splitTrailingLines(content);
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
    if (sourceOffset !== original.length) {
      if (canPatchBlocks) blocker = 'incompleteSourceCoverage';
      canPatchBlocks = false;
    }

    const parsedNodes = parsedDocument.content ?? [];
    const originalNodes = originalDocument.content ?? [];
    if (
      blocks.length !== parsedNodes.length ||
      blocks.length !== originalNodes.length ||
      parsedNodes.some((node, index) => node.type !== originalNodes[index].type)
    ) {
      if (canPatchBlocks) blocker = 'blockNodeMismatch';
      canPatchBlocks = false;
    } else {
      blocks.forEach((block, index) => {
        const anchor = sourceAnchorOf(originalNodes[index]);
        if (!anchor) {
          if (canPatchBlocks) blocker = 'missingSourceAnchor';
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
    this.blocker = blocker;

    if (baselineProseMirrorDocument) {
      for (const node of persistentProseMirrorNodes(baselineProseMirrorDocument)) {
        const anchor = node.attrs[SOURCE_ANCHOR_ATTRIBUTE] as string | null;
        const block = anchor ? this.blocksByAnchor.get(anchor) : undefined;
        if (!anchor || !block) continue;
        this.proseMirrorNodesByAnchor.set(anchor, node);
        this.fingerprintsByAnchor.set(anchor, block.fingerprint);
        this.renderedByAnchor.set(anchor, block.content);
      }
    }
  }

  get preservationMode(): 'localized' | 'exact-only' {
    return this.canPatchBlocks ? 'localized' : 'exact-only';
  }

  get preservationBlocker(): LocalizedMarkdownBlocker {
    return this.blocker;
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

  /**
   * Transaction-friendly serialization for the live editor. ProseMirror nodes
   * are immutable and structurally shared, so an untouched top-level block
   * keeps the same object identity across transactions. Only changed/new
   * blocks need JSON conversion, fingerprinting, and Markdown serialization;
   * unchanged blocks reuse their cached exact source slice.
   */
  serializeProseMirror(document: ProseMirrorNode): string {
    if (!this.canPatchBlocks) {
      const json = document.toJSON() as JSONContent;
      this.stats = {
        visitedBlocks: json.content?.length ?? 0,
        fingerprintedBlocks: json.content?.length ?? 0,
        serializedBlocks: 0,
      };
      return this.serialize(json);
    }

    const nodes = persistentProseMirrorNodes(document);
    const nextNodes = new Map(this.proseMirrorNodesByAnchor);
    const nextFingerprints = new Map(this.fingerprintsByAnchor);
    const nextRendered = new Map(this.renderedByAnchor);
    const stats: LocalizedMarkdownSerializationStats = {
      visitedBlocks: nodes.length,
      fingerprintedBlocks: 0,
      serializedBlocks: 0,
    };

    let output = this.leading;
    let previousBlock: SourceBlock | null = null;
    const emittedDefinitions = new Set<SourceBlock>();

    for (let index = 0; index < nodes.length; index += 1) {
      const node = nodes[index];
      const anchorValue = node.attrs[SOURCE_ANCHOR_ATTRIBUTE];
      const anchor = typeof anchorValue === 'string' && anchorValue ? anchorValue : null;
      const block = anchor ? this.blocksByAnchor.get(anchor) : undefined;

      const followsOriginalNeighbor =
        block && previousBlock && block.index === previousBlock.index + 1;
      if (index > 0 && !followsOriginalNeighbor && !hasBlockSeparator(output, this.eol)) {
        output += output.endsWith(this.eol) ? this.eol : this.eol + this.eol;
      }

      let rendered: string;
      if (anchor && this.proseMirrorNodesByAnchor.get(anchor) === node) {
        rendered = this.renderedByAnchor.get(anchor) ?? block?.content ?? '';
      } else {
        const json = node.toJSON() as JSONContent;
        const currentFingerprint = fingerprint(json);
        stats.fingerprintedBlocks += 1;

        if (block?.safeToSerialize === false && currentFingerprint !== block.fingerprint) {
          this.stats = stats;
          throw new UnsupportedLocalizedMarkdownEditError();
        }

        if (block && currentFingerprint === block.fingerprint) {
          rendered = block.content;
        } else if (anchor && this.fingerprintsByAnchor.get(anchor) === currentFingerprint) {
          rendered = this.renderedByAnchor.get(anchor) ?? this.serializedBlock(json);
        } else {
          rendered = this.serializedBlock(json);
          stats.serializedBlocks += 1;
        }

        if (anchor) {
          nextNodes.set(anchor, node);
          nextFingerprints.set(anchor, currentFingerprint);
          nextRendered.set(anchor, rendered);
        }
      }

      output += rendered;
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

    if (
      nodes.length > 0 &&
      previousBlock &&
      this.blocks[this.blocks.length - 1]?.anchor === previousBlock.anchor &&
      previousBlock.trailing &&
      !output.endsWith(previousBlock.trailing)
    ) {
      output += previousBlock.trailing;
    }

    this.proseMirrorNodesByAnchor = nextNodes;
    this.fingerprintsByAnchor = nextFingerprints;
    this.renderedByAnchor = nextRendered;
    this.stats = stats;
    return output;
  }

  get lastSerializationStats(): LocalizedMarkdownSerializationStats {
    return this.stats;
  }

  /**
   * Render one edited block, then prove the rendering still means what the block
   * means by reparsing it. TipTap's Markdown serializer under-emits escapes and
   * delimiters for several real shapes — `\# not a heading` loses its escape and
   * becomes a heading, a double-backtick code span collapses to a single
   * backtick, an escaped table pipe splits the cell, a four-backtick fence drops
   * to three and stops enclosing its inner fence. Each of those is silent data
   * loss, so refuse the whole serialization instead: the note keeps its last
   * safe source and the user is offered Markdown source mode.
   */
  private serializedBlock(node: JSONContent): string {
    const rendered = this.manager
      .serialize(node)
      .replace(/^(?:\r?\n)+|(?:\r?\n)+$/g, '')
      .replace(/\r?\n/g, this.eol);

    // Reference links resolve against definitions that live outside the block,
    // so the verification parse needs them in scope or every edited reference
    // link would look like lost meaning. Definitions contribute no nodes.
    const definitions = this.blocks.flatMap((block) => block.definitions).join('');
    const verifiable = definitions ? `${rendered}${this.eol}${this.eol}${definitions}` : rendered;
    const reparsed = persistentDocument(this.manager.parse(verifiable)).content ?? [];
    if (reparsed.length !== 1 || blockShape(reparsed[0]) !== blockShape(node)) {
      throw new UnsupportedLocalizedMarkdownEditError();
    }
    return rendered;
  }
}

/**
 * Structural identity of a block: node types, text runs, and mark types. Node
 * and mark ATTRIBUTES are deliberately excluded — a freshly parsed block carries
 * only the attributes Markdown states, while a block from the live editor also
 * carries every schema default (link `rel`/`target`, cell `colspan`), so
 * comparing attributes would reject ordinary edits. Adjacent text runs with the
 * same marks are merged because an insertion splits a text node without changing
 * what the block says.
 */
function blockShape(node: JSONContent): string {
  const markNames = (marks: JSONContent['marks']): string =>
    (marks ?? [])
      .map((mark) => mark.type)
      .sort()
      .join(',');

  const shape = (current: JSONContent): unknown => {
    if (current.type === 'text') return ['text', markNames(current.marks), current.text ?? ''];
    const children: unknown[] = [];
    let pendingText: [string, string, string] | null = null;
    for (const child of current.content ?? []) {
      const childShape = shape(child);
      if (Array.isArray(childShape) && childShape[0] === 'text') {
        const run = childShape as [string, string, string];
        if (pendingText && pendingText[1] === run[1]) {
          pendingText = ['text', run[1], pendingText[2] + run[2]];
          continue;
        }
        if (pendingText) children.push(pendingText);
        pendingText = run;
        continue;
      }
      if (pendingText) {
        children.push(pendingText);
        pendingText = null;
      }
      children.push(childShape);
    }
    if (pendingText) children.push(pendingText);
    return [current.type, markNames(current.marks), children];
  };

  return JSON.stringify(shape(node));
}

const SOURCE_ANCHOR_ATTRIBUTE = 'sourceAnchor';

function persistentProseMirrorNodes(document: ProseMirrorNode): ProseMirrorNode[] {
  const nodes: ProseMirrorNode[] = [];
  document.forEach((node) => {
    if (node.type.name === 'paragraph' && node.content.size === 0) return;
    nodes.push(node);
  });
  return nodes;
}
