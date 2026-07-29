import assert from 'node:assert/strict';
import test from 'node:test';

import { evaluateBudgets } from './lib.mjs';

test('evaluates fixed budgets with strict upper limits', () => {
  const budgets = evaluateBudgets({ dispatch: { medianMs: 16.7, p95Ms: 25.001 } }, [
    { metric: 'dispatch.medianMs', budget: 16.7 },
    { metric: 'dispatch.p95Ms', budget: 25 },
  ]);

  assert.deepEqual(budgets, [
    {
      metric: 'dispatch.medianMs',
      value: 16.7,
      budget: 16.7,
      exceeded: false,
    },
    {
      metric: 'dispatch.p95Ms',
      value: 25.001,
      budget: 25,
      exceeded: true,
    },
  ]);
});

test('accepts zero-valued measurements and budgets', () => {
  const budgets = evaluateBudgets(
    {
      directions: {
        closing: { droppedFrameCount: 0 },
        opening: { droppedFrameCount: 1 },
      },
    },
    [
      { metric: 'directions.closing.droppedFrameCount', budget: 0 },
      { metric: 'directions.opening.droppedFrameCount', budget: 0 },
    ],
  );

  assert.deepEqual(
    budgets.map(({ value, exceeded }) => ({ value, exceeded })),
    [
      { value: 0, exceeded: false },
      { value: 1, exceeded: true },
    ],
  );
});

test('rejects missing budgets so probes cannot pass vacuously', () => {
  assert.throws(
    () => evaluateBudgets({ dispatch: { medianMs: 10 } }, []),
    /must define at least one budget/,
  );
});
