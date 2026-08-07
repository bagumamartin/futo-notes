/**
 * Outline + at-a-glance statistics for the note currently in the editor.
 *
 * Pure string functions on purpose: the rail re-derives them from
 * `session.content` on every keystroke-debounced change, so they must stay
 * cheap and side-effect free (M5 — nothing here may touch disk or the store).
 */

export interface OutlineEntry {
  /** 1–6, from the number of leading `#`. */
  level: number;
  /** Heading text with the leading hashes and trailing `#`s stripped. */
  text: string;
  /** 0-based line index in the document, for scroll-to. */
  line: number;
}

export interface NoteStats {
  words: number;
  characters: number;
  /** Whole minutes at 220 wpm, floored at 1 for any non-empty note. */
  readingMinutes: number;
}

const ATX_HEADING = /^(#{1,6})\s+(.*?)\s*#*\s*$/;
const FENCE = /^\s{0,3}(`{3,}|~{3,})/;

/**
 * ATX headings only, and never inside a fenced code block — a `# comment` line
 * in a shell snippet is not a section of the note.
 */
export function parseOutline(markdown: string): OutlineEntry[] {
  const entries: OutlineEntry[] = [];
  let fence: string | null = null;

  const lines = markdown.split('\n');
  for (let line = 0; line < lines.length; line++) {
    const text = lines[line]!;
    const fenceMatch = FENCE.exec(text);
    if (fenceMatch) {
      const marker = fenceMatch[1]![0]!;
      if (fence === null) fence = marker;
      else if (fence === marker) fence = null;
      continue;
    }
    if (fence !== null) continue;

    const heading = ATX_HEADING.exec(text);
    if (!heading) continue;
    const label = heading[2]!.trim();
    if (label.length === 0) continue;
    entries.push({ level: heading[1]!.length, text: label, line });
  }

  return entries;
}

export function noteStats(markdown: string): NoteStats {
  const characters = markdown.length;
  const words = markdown.split(/\s+/).filter((token) => token.length > 0).length;
  return {
    words,
    characters,
    readingMinutes: words === 0 ? 0 : Math.max(1, Math.round(words / 220)),
  };
}
