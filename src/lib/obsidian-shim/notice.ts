import { showGlobalToast } from '../toast';

// `new Notice('msg')` in Obsidian-land = a transient toast. FUTO already has
// one (`showGlobalToast`); the wrapper just calls it. The duration arg is
// ignored — FUTO's toast hides after a fixed delay.

export class Notice {
  noticeEl: HTMLElement;

  constructor(message: string, _timeout?: number) {
    showGlobalToast(String(message));
    // Some plugins read noticeEl to mutate the DOM (e.g. add a class). Give
    // them a detached element so the read doesn't throw; they can decorate
    // it freely, it just won't be visible.
    this.noticeEl = document.createElement('div');
  }

  setMessage(message: string | DocumentFragment): this {
    if (typeof message === 'string') showGlobalToast(message);
    return this;
  }

  hide(): void {
    /* FUTO toasts auto-hide */
  }
}
