// Minimal `Events` base used by `Vault`, `Workspace`, etc.
// Matches the subset of Obsidian's Events API that mobile-compatible plugins use.

export type EventRef = { off(): void };

type Handler = (...args: unknown[]) => unknown;

export class Events {
  private handlers: Map<string, Set<Handler>> = new Map();

  on(name: string, callback: Handler, _ctx?: unknown): EventRef {
    let set = this.handlers.get(name);
    if (!set) {
      set = new Set();
      this.handlers.set(name, set);
    }
    set.add(callback);
    return {
      off: () => {
        const s = this.handlers.get(name);
        s?.delete(callback);
      },
    };
  }

  off(name: string, callback: Handler): void {
    this.handlers.get(name)?.delete(callback);
  }

  offref(ref: EventRef): void {
    ref.off();
  }

  trigger(name: string, ...args: unknown[]): void {
    const set = this.handlers.get(name);
    if (!set) return;
    for (const cb of set) {
      try {
        cb(...args);
      } catch (err) {
        console.error(`[obsidian-shim] handler for "${name}" threw:`, err);
      }
    }
  }
}
