import { readFile } from 'node:fs/promises';

const OPENROUTER_URL = 'https://openrouter.ai/api/v1/chat/completions';
export const MODEL_TIMEOUT_MS = 60_000;

// These are the providers we prefer for this host's pilot. This is a routing
// preference, not a claim of sovereign residency: OpenRouter reserves
// guaranteed EU in-region processing for its Enterprise offering.
const US_EU_PREFERRED_PROVIDERS = ['nebius', 'together', 'fireworks', 'deepinfra', 'cerebras'];

export function providerPolicy(model) {
  return {
    order: [...US_EU_PREFERRED_PROVIDERS, ...(model.allowedFallbackProviders || [])],
    // Provider order is exhaustive: a named model may use its documented,
    // model-specific exception, but never an unknown fallback.
    allow_fallbacks: false,
    data_collection: 'deny',
  };
}

export function modelRequestParameters(model) {
  return {
    model: model.id,
    max_tokens: model.maxCompletionTokens,
    temperature: 0,
    provider: providerPolicy(model),
    response_format: { type: 'json_object' },
    ...(model.reasoningEffort
      ? { reasoning: { effort: model.reasoningEffort, exclude: true } }
      : {}),
  };
}

export async function readOpenRouterKey(path) {
  const source = await readFile(path, 'utf8');
  const match = source.match(/^OPENROUTER_API_KEY=(.+)$/m);
  if (!match?.[1]?.trim()) {
    throw new Error(`OPENROUTER_API_KEY is missing from ${path}`);
  }
  return match[1].trim();
}

export async function requestJudgment({ apiKey, model, evidence }) {
  const response = await fetch(OPENROUTER_URL, {
    method: 'POST',
    signal: AbortSignal.timeout(MODEL_TIMEOUT_MS),
    headers: {
      Authorization: `Bearer ${apiKey}`,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({
      ...modelRequestParameters(model),
      // Test evidence is synthetic and bounded. Do not silently substitute a
      // different model, a different provider region preference, or opt in to
      // provider training while judging it. If none of these providers serves
      // a candidate, record it as unavailable rather than routing elsewhere.
      messages: [
        {
          role: 'system',
          content:
            'You are an evidence-first QA judge for an offline notes app. You do not execute commands, propose patches, or trust a test conclusion without evidence. Return only one JSON object.',
        },
        {
          role: 'user',
          content: `${JUDGMENT_CONTRACT}\n\nEvidence:\n${evidence}`,
        },
      ],
    }),
  });

  const body = await response.json().catch(() => ({}));
  if (!response.ok) {
    throw new Error(body.error?.message || `OpenRouter returned HTTP ${response.status}`);
  }

  const content = body.choices?.[0]?.message?.content;
  if (typeof content !== 'string') {
    const finishReason = body.choices?.[0]?.finish_reason;
    throw new Error(
      `OpenRouter response contained no assistant content${finishReason ? ` (finish reason: ${finishReason})` : ''}`,
    );
  }
  return {
    raw: content,
    parsed: parseJudgment(content),
    costUsd: Number(body.usage?.cost ?? 0),
    provider: body.provider ?? null,
    finishReason: body.choices?.[0]?.finish_reason ?? null,
  };
}

export function parseJudgment(text) {
  const candidate = text
    .trim()
    .replace(/^```(?:json)?\s*/i, '')
    .replace(/\s*```$/, '');
  try {
    return JSON.parse(candidate);
  } catch {
    return {
      verdict: 'unparseable',
      title: 'Model did not return the required JSON object',
      evidence: [],
      raw: text,
    };
  }
}

const JUDGMENT_CONTRACT = `
Assess this run independently. The deterministic test runner, not you, executed
the actions. A failing build is not automatically a product bug. A native UI
failure is a product bug only when the evidence connects the requested action,
the app-level failure, and an observable incorrect outcome.

Return exactly this JSON shape, with at most three short evidence entries and
one reasoning sentence. Do not use Markdown or code fences:
{
  "verdict": "confirmed_bug" | "likely_bug" | "no_bug" | "needs_evidence",
  "title": "short finding title",
  "severity": "blocker" | "high" | "medium" | "low" | "none",
  "evidence": ["specific observed facts"],
  "reasoning": "brief causal explanation, or why evidence is insufficient",
  "next_test": "one deterministic follow-up test"
}`;
