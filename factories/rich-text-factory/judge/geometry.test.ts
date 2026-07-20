import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  buildGeometryProbes,
  type GeometrySurfaceSnapshot,
} from './geometry';

function snapshot(): GeometrySurfaceSnapshot {
  return {
    visibleText: 'Introfirst bulletsecond bulletTail',
    words: [
      { text: 'Intro', occurrence: 0, start: 0, end: 5 },
      { text: 'first', occurrence: 0, start: 5, end: 10 },
      { text: 'bullet', occurrence: 0, start: 10, end: 16 },
      { text: 'second', occurrence: 0, start: 16, end: 22 },
      { text: 'bullet', occurrence: 1, start: 22, end: 28 },
      { text: 'Tail', occurrence: 0, start: 28, end: 32 },
    ],
    listRanges: [
      { start: 5, end: 16 },
      { start: 16, end: 28 },
    ],
  };
}

describe('pointer geometry probe generation', () => {
  it('clicks every common visible word at a deterministic interior boundary', () => {
    const probes = buildGeometryProbes(snapshot(), snapshot());
    const clicks = probes.filter((probe) => probe.kind === 'click');

    assert.equal(clicks.length, 6);
    assert.deepEqual(clicks[1].targets, [{
      word: 'first',
      occurrence: 0,
      offset: 2,
      dx: 0,
    }]);
  });

  it('sweeps both text and bullet-gutter endpoints in both drag directions', () => {
    const probes = buildGeometryProbes(snapshot(), snapshot());
    const names = probes.filter((probe) => probe.kind === 'drag').map((probe) => probe.name);

    assert.ok(names.includes('drag-list-1-text-forward'));
    assert.ok(names.includes('drag-list-1-text-backward'));
    assert.ok(names.includes('drag-list-1-gutter-forward'));
    assert.ok(names.includes('drag-list-1-gutter-backward'));
    assert.ok(names.includes('drag-list-1-to-2-gutter-forward'));
    assert.ok(names.includes('drag-list-1-to-2-gutter-backward'));
  });

  it('does not emit probes for words TipTap did not render', () => {
    const rich = snapshot();
    rich.words = rich.words.filter((word) => word.text !== 'Tail');
    const probes = buildGeometryProbes(snapshot(), rich);

    assert.equal(probes.some((probe) => probe.name.includes('Tail')), false);
  });

  it('does not synthesize an off-screen drag across unrelated list groups', () => {
    const futo = snapshot();
    futo.listRanges = [
      { start: 5, end: 16 },
      { start: 22, end: 28 },
    ];
    const probes = buildGeometryProbes(futo, snapshot());

    assert.equal(probes.some((probe) => probe.name.includes('list-1-to-2')), false);
  });

  it('keeps task text drags but does not treat a checkbox as a bullet gutter', () => {
    const futo = snapshot();
    futo.listRanges[0].gutterSelectable = false;
    const probes = buildGeometryProbes(futo, snapshot());

    assert.ok(probes.some((probe) => probe.name === 'drag-list-1-text-forward'));
    assert.equal(probes.some((probe) => probe.name === 'drag-list-1-gutter-forward'), false);
    assert.equal(probes.some((probe) => probe.name === 'drag-list-1-to-2-gutter-forward'), false);
  });
});
