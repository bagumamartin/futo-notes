export interface HostContentEcho {
  /** Record the content the editor holds after the host pushed into it. */
  recordHostContent: (content: string) => void;
  /** True when a change event is only the editor replaying the host's own push. */
  isEcho: (content: string) => boolean;
}

/**
 * Compare by value rather than suppressing "the next change event". CodeMirror
 * replays a host push as a change event, but the TipTap editor mounts a fresh
 * EditorState and never replays one — a one-shot latch stays armed there and
 * eats the user's first genuine edit, so that edit never reaches the host and
 * never reaches disk. Matching on content cannot swallow an edit: anything that
 * differs from what the host pushed is, by definition, a real change.
 */
export function createHostContentEcho(): HostContentEcho {
  let hostContent: string | null = null;
  return {
    recordHostContent: (content) => {
      hostContent = content;
    },
    isEcho: (content) => content === hostContent,
  };
}
