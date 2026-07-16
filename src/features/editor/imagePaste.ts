import { EditorView } from '@codemirror/view';
import { getFS, isTauri } from '$lib/platform';
import { registerLocalImageUrl } from './liveMarkdownTransform';
import {
  extFromMime,
  getImageFile,
  looksLikeImagePaste,
  pasteNativeClipboardImage,
} from './imageClipboard';

export { extFromMime, getImageFile, looksLikeImagePaste } from './imageClipboard';
type ImagePasteFS = {
  saveImageBytes: (data: ArrayBuffer, ext: string) => Promise<string>;
  getImageUrl: (filename: string) => Promise<string>;
};

async function saveAndInsert(
  view: Pick<EditorView, 'state' | 'dispatch' | 'focus'>,
  buffer: ArrayBuffer,
  ext: string,
  fs: ImagePasteFS,
): Promise<void> {
  const filename = await fs.saveImageBytes(buffer, ext);
  const webUrl = await fs.getImageUrl(filename);
  registerLocalImageUrl(filename, webUrl);

  const pos = view.state.selection.main.head;
  const insert = `![](${filename})\n`;
  view.dispatch({
    changes: { from: pos, insert },
    selection: { anchor: pos + insert.length },
  });
  view.focus();
}

export async function pasteImageIntoView(
  view: Pick<EditorView, 'state' | 'dispatch' | 'focus'>,
  imageFile: Pick<File, 'type' | 'arrayBuffer'>,
  fs: ImagePasteFS,
  reportError: (message: string, error: unknown) => void = console.error,
): Promise<boolean> {
  try {
    const buffer = await imageFile.arrayBuffer();
    await saveAndInsert(view, buffer, extFromMime(imageFile.type), fs);
    return true;
  } catch (err) {
    reportError('Image paste failed:', err);
    return false;
  }
}

async function pasteFromNativeClipboard(view: EditorView, fs: ImagePasteFS): Promise<void> {
  const filename = await pasteNativeClipboardImage();
  const webUrl = await fs.getImageUrl(filename);
  registerLocalImageUrl(filename, webUrl);

  const pos = view.state.selection.main.head;
  const insert = `![](${filename})\n`;
  view.dispatch({
    changes: { from: pos, insert },
    selection: { anchor: pos + insert.length },
  });
  view.focus();
}

export function handlePasteEvent(event: ClipboardEvent, view: EditorView): boolean {
  const clipboardData = event.clipboardData;
  if (!clipboardData) return false;

  let fs: ReturnType<typeof getFS>;
  try {
    fs = getFS();
  } catch {
    return false;
  }

  if (!fs.saveImageBytes) return false;

  const saveImageBytes = fs.saveImageBytes.bind(fs);
  const getImageUrl = fs.getImageUrl.bind(fs);

  const imageFile = getImageFile(clipboardData);
  if (imageFile) {
    event.preventDefault();
    void pasteImageIntoView(view, imageFile, { saveImageBytes, getImageUrl });
    return true;
  }

  if (isTauri && looksLikeImagePaste(clipboardData)) {
    event.preventDefault();
    void pasteFromNativeClipboard(view, { saveImageBytes, getImageUrl }).catch((err) => {
      console.error('Native clipboard image paste failed:', err);
    });
    return true;
  }

  return false;
}

export const imagePasteHandler = EditorView.domEventHandlers({ paste: handlePasteEvent });
