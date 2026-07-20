import { describe, expect, it } from 'vitest';
import { controlCenter, scrollableCenter } from './android-smoke.mjs';

describe('Android accessibility controls', () => {
  it('returns the center of an accessibility-node bounds rectangle', () => {
    const xml =
      '<hierarchy><node text="New note" content-desc="" bounds="[778,1752][975,1821]" /></hierarchy>';
    expect(controlCenter(xml, 'text', 'New note')).toEqual({ x: 877, y: 1787 });
  });

  it('does not confuse the label with a different node', () => {
    const xml = '<hierarchy><node text="New folder" bounds="[0,0][1,1]" /></hierarchy>';
    expect(controlCenter(xml, 'text', 'New note')).toBeNull();
  });

  it('finds the current accessibility-reported scroll container', () => {
    const xml = '<hierarchy><node scrollable="true" bounds="[0,24][1080,2200]" /></hierarchy>';
    expect(scrollableCenter(xml)).toEqual({ x: 540, top: 24, bottom: 2200 });
  });
});
