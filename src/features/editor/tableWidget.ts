import { WidgetType, EditorView } from '@codemirror/view';
import { openUrl } from './openUrl';

export interface TableCell {
  content: string;
  align: 'left' | 'center' | 'right';
}

export interface ParsedTable {
  headers: TableCell[];
  rows: TableCell[][];
  alignments: ('left' | 'center' | 'right')[];
}

export function parseMarkdownTable(text: string): ParsedTable | null {
  const lines = text.split('\n').filter((line) => line.trim());

  if (lines.length < 2) return null;

  const headerLine = lines[0];
  const headers = parseCells(headerLine);
  if (headers.length === 0) return null;

  const alignLine = lines[1];
  if (!isAlignmentRow(alignLine)) return null;
  const alignments = parseAlignments(alignLine);

  while (alignments.length < headers.length) {
    alignments.push('left');
  }

  const headerCells: TableCell[] = headers.map((content, i) => ({
    content,
    align: alignments[i] || 'left',
  }));

  const rows: TableCell[][] = [];
  for (let i = 2; i < lines.length; i++) {
    const cells = parseCells(lines[i]);
    const rowCells: TableCell[] = [];

    for (let j = 0; j < headers.length; j++) {
      rowCells.push({
        content: cells[j] || '',
        align: alignments[j] || 'left',
      });
    }

    rows.push(rowCells);
  }

  return { headers: headerCells, rows, alignments };
}

function parseCells(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith('|')) trimmed = trimmed.slice(1);
  if (trimmed.endsWith('|')) trimmed = trimmed.slice(0, -1);

  const placeholder = '\x00PIPE\x00';
  const withPlaceholder = trimmed.replace(/\\\|/g, placeholder);
  const cells = withPlaceholder.split('|');

  return cells.map((cell) => cell.replace(new RegExp(placeholder, 'g'), '|').trim());
}

function isAlignmentRow(line: string): boolean {
  return /^\|?[\s\-:|]+\|?$/.test(line.trim());
}

function parseAlignments(line: string): ('left' | 'center' | 'right')[] {
  const cells = parseCells(line);
  return cells.map((cell) => {
    const trimmed = cell.trim();
    const hasLeft = trimmed.startsWith(':');
    const hasRight = trimmed.endsWith(':');

    if (hasLeft && hasRight) return 'center';
    if (hasRight) return 'right';
    return 'left';
  });
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#039;');
}

export function sanitizeUrl(url: string): string {
  const decoded = url
    .replace(/&amp;/g, '&')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#x27;/g, "'")
    .replace(/&#47;/g, '/');
  // eslint-disable-next-line no-control-regex -- intentional: strip C0 control chars from URLs
  const trimmed = decoded.replace(/[\s\x00-\x1f]+/g, '').toLowerCase();
  if (/^(javascript|data|vbscript)\s*:/i.test(trimmed)) return '';
  return url;
}

function renderInlineMarkdown(text: string): string {
  let html = escapeHtml(text);

  html = html.replace(/`([^`]+)`/g, '<code class="cm-md-table-code">$1</code>');

  html = html.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  html = html.replace(/__([^_]+)__/g, '<strong>$1</strong>');

  html = html.replace(/\*([^*]+)\*/g, '<em>$1</em>');
  html = html.replace(/(?<![a-zA-Z0-9])_([^_]+)_(?![a-zA-Z0-9])/g, '<em>$1</em>');

  html = html.replace(/~~([^~]+)~~/g, '<del>$1</del>');

  html = html.replace(
    /\[([^\]]+)\]\(([^()\s]*(?:\([^)]*\)[^()\s]*)*)\)/g,
    (_match, linkText, href) => {
      const safe = sanitizeUrl(href);
      if (!safe) return linkText;
      return `<a href="${safe}" class="cm-md-table-link" target="_blank" rel="noopener noreferrer">${linkText}</a>`;
    },
  );

  return html;
}

export class TableWidget extends WidgetType {
  private table: ParsedTable;
  private tableFrom: number;
  private sourceText: string;

  constructor(text: string, from: number, _to: number) {
    super();
    this.sourceText = text;
    this.table = parseMarkdownTable(text) || { headers: [], rows: [], alignments: [] };
    this.tableFrom = from;
  }

  toDOM(view: EditorView): HTMLElement {
    const wrapper = document.createElement('div');
    wrapper.className = 'cm-md-table-wrapper';

    const table = document.createElement('table');
    table.className = 'cm-md-table-rendered';

    if (this.table.headers.length > 0) {
      const thead = document.createElement('thead');
      const headerRow = document.createElement('tr');

      for (const cell of this.table.headers) {
        const th = document.createElement('th');
        th.innerHTML = renderInlineMarkdown(cell.content);
        th.style.textAlign = cell.align;
        headerRow.appendChild(th);
      }

      thead.appendChild(headerRow);
      table.appendChild(thead);
    }

    if (this.table.rows.length > 0) {
      const tbody = document.createElement('tbody');

      for (const row of this.table.rows) {
        const tr = document.createElement('tr');

        for (const cell of row) {
          const td = document.createElement('td');
          td.innerHTML = renderInlineMarkdown(cell.content);
          td.style.textAlign = cell.align;
          tr.appendChild(td);
        }

        tbody.appendChild(tr);
      }

      table.appendChild(tbody);
    }

    wrapper.appendChild(table);

    let touchStartX = 0;
    let touchStartY = 0;
    let didScroll = false;

    wrapper.addEventListener(
      'touchstart',
      (e) => {
        if (e.touches.length === 1) {
          touchStartX = e.touches[0].clientX;
          touchStartY = e.touches[0].clientY;
          didScroll = false;
        }
      },
      { passive: true },
    );

    wrapper.addEventListener(
      'touchmove',
      (e) => {
        if (e.touches.length === 1) {
          const dx = Math.abs(e.touches[0].clientX - touchStartX);
          const dy = Math.abs(e.touches[0].clientY - touchStartY);
          if (dx > 10 || dy > 10) {
            didScroll = true;
          }
        }
      },
      { passive: true },
    );

    wrapper.addEventListener(
      'touchend',
      (e) => {
        const target = e.target as HTMLElement | null;
        if (target?.closest('a.cm-md-table-link')) {
          return;
        }
        if (!didScroll) {
          view.dispatch({
            selection: { anchor: this.tableFrom },
          });
          view.focus();
        }
      },
      { passive: true },
    );

    wrapper.addEventListener('click', (e) => {
      if (e.detail === 0) return;

      const target = e.target as HTMLElement | null;
      const link = target?.closest('a.cm-md-table-link') as HTMLAnchorElement | null;
      if (link) {
        e.preventDefault();
        openUrl(link.href);
        return;
      }

      e.preventDefault();
      view.dispatch({
        selection: { anchor: this.tableFrom },
      });
      view.focus();
    });

    return wrapper;
  }

  eq(other: TableWidget): boolean {
    return other instanceof TableWidget && this.sourceText === other.sourceText;
  }

  get estimatedHeight(): number {
    const headerHeight = 40;
    const rowHeight = 36;
    const padding = 16;
    return headerHeight + this.table.rows.length * rowHeight + padding;
  }

  ignoreEvent(): boolean {
    return false;
  }
}
