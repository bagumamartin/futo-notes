import StarterKit from '@tiptap/starter-kit';
import TaskList from '@tiptap/extension-task-list';
import TaskItem from '@tiptap/extension-task-item';
import { TableKit } from '@tiptap/extension-table';
import { Markdown } from '@tiptap/markdown';
import { EmptyMarkdownLink, MarkdownLink } from './MarkdownLink';
import { SourceAnchors } from './sourceAnchors';
import { Wikilink } from './Wikilink';
import { VaultImage } from './VaultImage';

export function tiptapMarkdownExtensions() {
  return [
    StarterKit.configure({ link: false }),
    MarkdownLink.configure({ openOnClick: false }),
    EmptyMarkdownLink,
    Wikilink,
    TaskList,
    TaskItem.configure({ nested: true }),
    VaultImage,
    TableKit,
    SourceAnchors,
    Markdown,
  ];
}
