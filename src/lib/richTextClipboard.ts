function escapeText(text: string): string {
  return text
    .replace(/\u00a0/g, ' ')
    .replace(/[\t\r\n ]+/g, ' ')
    .replace(/([\\`*_[\]~])/g, '\\$1');
}

function wrapInline(marker: string, content: string): string {
  const leading = content.match(/^\s*/)?.[0] ?? '';
  const trailing = content.match(/\s*$/)?.[0] ?? '';
  const core = content.slice(leading.length, content.length - trailing.length);
  return core ? `${leading}${marker}${core}${marker}${trailing}` : content;
}

function safeUrl(value: string | null): string | null {
  if (!value) return null;
  const url = value.trim();
  if (/^(?:javascript|data|vbscript):/i.test(url)) return null;
  return url.replace(/([()])/g, '\\$1');
}

function inlineCode(content: string): string {
  const longest = Math.max(0, ...(content.match(/`+/g) ?? []).map((run) => run.length));
  const fence = '`'.repeat(longest + 1);
  const pad = content.startsWith('`') || content.endsWith('`') ? ' ' : '';
  return `${fence}${pad}${content}${pad}${fence}`;
}

function renderList(element: Element, ordered: boolean): string {
  const items = [...element.children].filter((child) => child.tagName === 'LI');
  const lines: string[] = [];
  let number = Number(element.getAttribute('start') ?? 1);
  for (const item of items) {
    const nested: string[] = [];
    let body = '';
    for (const child of item.childNodes) {
      if (child instanceof Element && (child.tagName === 'UL' || child.tagName === 'OL')) {
        nested.push(renderList(child, child.tagName === 'OL').trimEnd());
      } else {
        body += renderNode(child);
      }
    }
    body = body.replace(/\n+/g, ' ').trim();
    lines.push(`${ordered ? `${number}.` : '-'} ${body}`.trimEnd());
    for (const nestedList of nested) {
      lines.push(...nestedList.split('\n').map((line) => `  ${line}`));
    }
    number += 1;
  }
  return `${lines.join('\n')}\n\n`;
}

function renderChildren(element: Element): string {
  return [...element.childNodes].map(renderNode).join('');
}

function renderNode(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return escapeText(node.nodeValue ?? '');
  if (!(node instanceof Element)) return '';

  const tag = node.tagName.toUpperCase();
  if (tag === 'BR') return '\n';
  if (tag === 'UL' || tag === 'OL') return renderList(node, tag === 'OL');
  if (tag === 'IMG') {
    const source = safeUrl(node.getAttribute('src'));
    if (!source) return '';
    return `![${escapeText(node.getAttribute('alt') ?? '')}](${source})`;
  }

  const content = renderChildren(node);
  if (tag === 'STRONG' || tag === 'B') return wrapInline('**', content);
  if (tag === 'EM' || tag === 'I') return wrapInline('*', content);
  if (tag === 'S' || tag === 'STRIKE' || tag === 'DEL') return wrapInline('~~', content);
  if (tag === 'CODE' && node.parentElement?.tagName !== 'PRE') {
    return inlineCode(node.textContent ?? '');
  }
  if (tag === 'A') {
    const href = safeUrl(node.getAttribute('href'));
    return href && content.trim() ? `[${content}](${href})` : content;
  }
  if (/^H[1-6]$/.test(tag)) return `${'#'.repeat(Number(tag[1]))} ${content.trim()}\n\n`;
  if (tag === 'P' || tag === 'DIV') return `${content.trim()}\n\n`;
  if (tag === 'BLOCKQUOTE') {
    const quoted = content.trim().split('\n').map((line) => line ? `> ${line}` : '>').join('\n');
    return `${quoted}\n\n`;
  }
  if (tag === 'PRE') {
    const source = node.textContent ?? '';
    const longest = Math.max(2, ...(source.match(/`+/g) ?? []).map((run) => run.length));
    const fence = '`'.repeat(longest + 1);
    return `${fence}\n${source.replace(/\n$/, '')}\n${fence}\n\n`;
  }
  return content;
}

/** Convert a trusted rich clipboard HTML fragment into canonical Markdown. */
export function richClipboardHtmlToMarkdown(html: string): string {
  if (!html.trim()) return '';
  const document = new DOMParser().parseFromString(html, 'text/html');
  return renderChildren(document.body)
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n{3,}/g, '\n\n')
    .replace(/^\n+|\n+$/g, '');
}
