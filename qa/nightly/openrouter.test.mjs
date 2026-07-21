import { describe, expect, it } from 'vitest';
import {
  MODEL_TIMEOUT_MS,
  modelRequestParameters,
  parseJudgment,
  providerPolicy,
} from './openrouter.mjs';

describe('OpenRouter QA routing', () => {
  it('keeps a model-specific fallback explicit after preferred providers', () => {
    expect(providerPolicy({ allowedFallbackProviders: ['alibaba'] })).toEqual({
      order: ['nebius', 'together', 'fireworks', 'deepinfra', 'cerebras', 'alibaba'],
      allow_fallbacks: false,
      data_collection: 'deny',
    });
  });

  it('accepts a valid fenced JSON verdict from a provider', () => {
    expect(parseJudgment('```json\n{"verdict":"confirmed_bug"}\n```')).toEqual({
      verdict: 'confirmed_bug',
    });
  });

  it('bounds a single provider call to one minute', () => {
    expect(MODEL_TIMEOUT_MS).toBe(60_000);
  });

  it('keeps Kimi reasoning low and excludes hidden reasoning from evidence artifacts', () => {
    expect(
      modelRequestParameters({
        id: 'moonshotai/kimi-k3',
        maxCompletionTokens: 2_000,
        reasoningEffort: 'low',
      }).reasoning,
    ).toEqual({ effort: 'low', exclude: true });
  });
});
