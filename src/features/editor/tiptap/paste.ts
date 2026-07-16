import type { Editor, JSONContent } from '@tiptap/core';

export function insertMarkdownPaste(editor: Editor, markdown: string): boolean {
  const parsed = editor.markdown?.parse(markdown);
  if (!parsed) return false;

  const blocks = parsed.content ?? [];
  let content: JSONContent | JSONContent[];
  if (blocks.length === 1 && blocks[0].type === 'paragraph') {
    content = blocks[0].content ?? [];
  } else {
    content = blocks;
  }
  return editor.commands.insertContent(content);
}
