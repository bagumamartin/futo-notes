import { describe, expect, it, vi } from 'vitest';

import { prepareFrameMeasurementWindow } from './perfCourseProbe.mjs';

describe('prepareFrameMeasurementWindow', () => {
  it('focuses the spawned window and waits until frame scheduling is visible', async () => {
    const client = {
      _executeMutation: vi.fn(async () => true),
      waitForCondition: vi.fn(async () => undefined),
    };

    await prepareFrameMeasurementWindow(client, 3210);

    expect(client._executeMutation).toHaveBeenCalledWith(
      expect.stringContaining('currentWindow.setFocus()'),
      'focus perf-course window',
      { timeoutMs: 3210 },
    );
    expect(client.waitForCondition).toHaveBeenCalledWith(
      `document.visibilityState === 'visible'`,
      3210,
      'visible perf-course window',
    );
  });
});
