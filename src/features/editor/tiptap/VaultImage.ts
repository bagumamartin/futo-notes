import Image from '@tiptap/extension-image';
import { getImageWebPath } from '$features/images/imageFiles';

let localImageBaseUrl = '';

export function setTiptapImageBaseUrl(base: string): void {
  localImageBaseUrl = base;
}

function isExternalSource(source: string): boolean {
  return /^(?:[a-z][a-z0-9+.-]*:|\/|#)/i.test(source);
}

export const VaultImage = Image.extend({
  addNodeView() {
    return ({ node }) => {
      const image = document.createElement('img');
      let request = 0;

      const render = (current: typeof node): void => {
        const source = String(current.attrs.src ?? '');
        image.alt = String(current.attrs.alt ?? '');
        image.title = String(current.attrs.title ?? '');
        image.dataset.markdownSrc = source;
        if (current.attrs.width) image.width = Number(current.attrs.width);
        else image.removeAttribute('width');
        if (current.attrs.height) image.height = Number(current.attrs.height);
        else image.removeAttribute('height');

        request += 1;
        const thisRequest = request;
        if (!source || isExternalSource(source)) {
          image.src = source;
          return;
        }
        if (localImageBaseUrl) {
          image.src = `${localImageBaseUrl}${encodeURIComponent(source)}`;
          return;
        }
        void getImageWebPath(source)
          .then((url) => {
            if (request === thisRequest) image.src = url;
          })
          .catch(() => {
            if (request === thisRequest) image.src = source;
          });
      };

      render(node);
      return {
        dom: image,
        update: (updatedNode) => {
          if (updatedNode.type !== node.type) return false;
          render(updatedNode);
          return true;
        },
      };
    };
  },
});
