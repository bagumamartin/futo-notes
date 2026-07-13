import type { SnippetSegment } from '$shared/types/search';

export function extractSnippetFromBody(body: string, matchedTerms: string[]): SnippetSegment[] {
  if (!body) return [{ text: '', highlight: false }];
  if (matchedTerms.length === 0) {
    return [
      {
        text: body.slice(0, 120).replace(/\n/g, ' ') + (body.length > 120 ? '...' : ''),
        highlight: false,
      },
    ];
  }

  const bodyLower = body.toLowerCase();
  let bestPos = -1;
  let bestTerm = '';
  for (const term of matchedTerms) {
    const pos = bodyLower.indexOf(term.toLowerCase());
    if (pos !== -1 && (bestPos === -1 || pos < bestPos)) {
      bestPos = pos;
      bestTerm = term;
    }
  }

  if (bestPos === -1) {
    const fallback = body.slice(0, 120).replace(/\n/g, ' ');
    return [{ text: fallback + (body.length > 120 ? '...' : ''), highlight: false }];
  }

  const halfWindow = Math.floor((120 - bestTerm.length) / 2);
  let start = Math.max(0, bestPos - halfWindow);
  let end = Math.min(body.length, bestPos + bestTerm.length + halfWindow);

  if (start > 0) {
    const spaceAfter = body.indexOf(' ', start);
    if (spaceAfter !== -1 && spaceAfter < bestPos) start = spaceAfter + 1;
  }
  if (end < body.length) {
    const spaceBefore = body.lastIndexOf(' ', end);
    if (spaceBefore > bestPos + bestTerm.length) end = spaceBefore;
  }

  const prefix = start > 0 ? '...' : '';
  const suffix = end < body.length ? '...' : '';
  const snippetText = prefix + body.slice(start, end).replace(/\n/g, ' ') + suffix;
  return buildHighlightedSegments(snippetText, matchedTerms);
}

export function buildHighlightedSegments(text: string, terms: string[]): SnippetSegment[] {
  if (terms.length === 0) return [{ text, highlight: false }];

  const textLower = text.toLowerCase();
  const ranges: { start: number; end: number }[] = [];
  for (const term of terms) {
    const termLower = term.toLowerCase();
    let searchFrom = 0;
    while (searchFrom < textLower.length) {
      const pos = textLower.indexOf(termLower, searchFrom);
      if (pos === -1) break;
      ranges.push({ start: pos, end: pos + termLower.length });
      searchFrom = pos + 1;
    }
  }

  if (ranges.length === 0) return [{ text, highlight: false }];

  ranges.sort((a, b) => a.start - b.start);
  const merged = [ranges[0]];
  for (let index = 1; index < ranges.length; index += 1) {
    const last = merged[merged.length - 1];
    if (ranges[index].start <= last.end) {
      last.end = Math.max(last.end, ranges[index].end);
    } else {
      merged.push(ranges[index]);
    }
  }

  const segments: SnippetSegment[] = [];
  let cursor = 0;
  for (const range of merged) {
    if (cursor < range.start) {
      segments.push({ text: text.slice(cursor, range.start), highlight: false });
    }
    segments.push({ text: text.slice(range.start, range.end), highlight: true });
    cursor = range.end;
  }
  if (cursor < text.length) segments.push({ text: text.slice(cursor), highlight: false });
  return segments;
}
