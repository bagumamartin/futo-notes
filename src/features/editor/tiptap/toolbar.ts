import type { Editor } from '@tiptap/core';

function listItemType(editor: Editor): 'taskItem' | 'listItem' {
  return editor.isActive('taskItem') ? 'taskItem' : 'listItem';
}

function cycleHeading(editor: Editor): boolean {
  if (editor.isActive('heading', { level: 1 })) {
    return editor.chain().focus().setHeading({ level: 2 }).run();
  }
  if (editor.isActive('heading', { level: 2 })) {
    return editor.chain().focus().setHeading({ level: 3 }).run();
  }
  if (editor.isActive('heading', { level: 3 })) {
    return editor.chain().focus().setParagraph().run();
  }
  return editor.chain().focus().setHeading({ level: 1 }).run();
}

/**
 * Semantic implementation behind the shared native toolbar manifest. Native
 * Swift/Kotlin buttons only pass an id; Markdown characters are never inserted
 * into the editable document.
 */
export function runTiptapToolbarCommand(
  editor: Editor,
  commandId: string,
  openLinkEditor: () => void,
): boolean {
  switch (commandId) {
    case 'bold':
      return editor.chain().focus().toggleBold().run();
    case 'italic':
      return editor.chain().focus().toggleItalic().run();
    case 'strikethrough':
      return editor.chain().focus().toggleStrike().run();
    case 'link':
      openLinkEditor();
      return true;
    case 'heading':
      return cycleHeading(editor);
    case 'quote':
      return editor.chain().focus().toggleBlockquote().run();
    case 'bullet-list':
      return editor.chain().focus().toggleBulletList().run();
    case 'ordered-list':
      return editor.chain().focus().toggleOrderedList().run();
    case 'task-list':
      return editor.chain().focus().toggleTaskList().run();
    case 'outdent':
      return editor.chain().focus().liftListItem(listItemType(editor)).run();
    case 'indent':
      return editor.chain().focus().sinkListItem(listItemType(editor)).run();
    default:
      console.warn(`TipTap toolbar: unknown command id '${commandId}', ignoring`);
      return false;
  }
}
