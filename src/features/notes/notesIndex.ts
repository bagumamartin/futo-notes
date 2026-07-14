import type { FileSystem } from '$lib/platform/types';
import { extractTags } from '$lib/rules';
import { makePreview } from '@futo-notes/editor';

const TXT_MIGRATION_SENTINEL = '.txt-migration-done';

export { makePreview };

export function noteTags(content: string): string[] {
  return extractTags(content).map((t) => t.replace(/^#/, ''));
}

export async function convertTxtToMd(fs: FileSystem): Promise<void> {
  const sentinel = await fs.readAppData(TXT_MIGRATION_SENTINEL).catch(() => null);
  if (sentinel !== null) return;

  const allEntries = await fs.listDirFiles();
  const allNames = allEntries.map((e) => e.name);
  const txtFiles = allNames.filter((f) => f.toLowerCase().endsWith('.txt'));
  if (txtFiles.length === 0) {
    await markTxtMigrationDone(fs);
    return;
  }

  const mdSet = new Set(
    allNames.filter((f) => f.toLowerCase().endsWith('.md')).map((f) => f.toLowerCase()),
  );

  for (const txtName of txtFiles) {
    const baseName = txtName.slice(0, -4); // strip .txt
    const mdName = `${baseName}.md`;

    let target: string;
    if (mdSet.has(mdName.toLowerCase())) {
      target = `${baseName} (imported).md`;
      let counter = 2;
      while (mdSet.has(target.toLowerCase()) || allNames.includes(target)) {
        target = `${baseName} (imported ${counter}).md`;
        counter++;
      }
    } else {
      target = mdName;
    }

    try {
      const content = await fs.readAppData(txtName);
      if (content !== null) {
        await fs.writeAppData(target, content);
        await fs.deleteAppData(txtName);
        mdSet.add(target.toLowerCase());
      }
    } catch {
      /* Intentionally ignored: the operation is best-effort. */
    }
  }

  await markTxtMigrationDone(fs);
}

async function markTxtMigrationDone(fs: FileSystem): Promise<void> {
  try {
    await fs.writeAppData(TXT_MIGRATION_SENTINEL, '1');
  } catch {
    /* Intentionally ignored: the operation is best-effort. */
  }
}
