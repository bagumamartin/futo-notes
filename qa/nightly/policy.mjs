export const DEFAULT_BUDGET_USD = 10;

// Reservations are deliberately much larger than the bounded prompts can cost.
// They make a run stop before a call if it cannot remain below the operator's
// stated budget, even when OpenRouter's current price changes slightly.
export const MODEL_PLAN = [
  {
    id: 'z-ai/glm-5.2',
    label: 'GLM 5.2',
    role: 'primary',
    maxCompletionTokens: 1_000,
    reservationUsd: 1.75,
  },
  {
    // OpenRouter did not list a Qwen 3.8 model when this pilot was created.
    // Qwen 3.7 Plus is the closest current high-capability, low-cost option.
    id: 'qwen/qwen3.7-plus',
    label: 'Qwen 3.7 Plus',
    role: 'independent-check',
    maxCompletionTokens: 800,
    reservationUsd: 0.75,
    // Its current OpenRouter endpoint is Alibaba. Keep that exception explicit
    // instead of allowing a silent all-provider fallback.
    allowedFallbackProviders: ['alibaba'],
  },
  {
    id: 'moonshotai/kimi-k3',
    label: 'Kimi K3',
    role: 'independent-review',
    // Kimi K3 spends part of the completion budget on reasoning before its
    // structured verdict. Leave room for it to close the JSON object.
    maxCompletionTokens: 2_000,
    reservationUsd: 3.5,
    reasoningEffort: 'low',
    // Kimi K3's current OpenRouter endpoint is Moonshot AI.
    allowedFallbackProviders: ['moonshotai'],
  },
  {
    id: 'google/gemma-4-26b-a4b-it',
    label: 'Gemma 4 26B',
    role: 'low-cost-tiebreaker',
    maxCompletionTokens: 700,
    reservationUsd: 0.75,
  },
];

export function reservedModelCost(models = MODEL_PLAN) {
  return models.reduce((total, model) => total + model.reservationUsd, 0);
}

export function selectMissions(changedFiles, { baseline = false, serverChanged = false } = {}) {
  const paths = changedFiles.length > 0 ? changedFiles : ['<no-diff>'];
  const changed = (expression) => paths.some((path) => expression.test(path));

  const android =
    baseline ||
    changed(
      /^(apps\/android|crates\/|packages\/editor\/|src\/features\/editor\/|src\/lib\/platform)/,
    );
  const webP0 =
    baseline || changed(/^(src\/|packages\/editor\/|apps\/tauri\/|tests\/p0-regressions)/);
  const desktopSync =
    baseline ||
    serverChanged ||
    changed(/^(crates\/futo-notes-(sync|store|core)|src\/features\/sync|apps\/tauri|tests\/)/);
  const rustWorkspace = baseline || changed(/^crates\//);

  return [
    ...(android ? ['android-native-unit', 'android-quick-capture'] : []),
    ...(webP0 ? ['web-p0-regressions'] : []),
    ...(desktopSync ? ['desktop-e2ee-safety'] : []),
    ...(rustWorkspace ? ['rust-workspace'] : []),
  ];
}

export function ensureBudget({ budgetUsd, models = MODEL_PLAN }) {
  const reservedUsd = reservedModelCost(models);
  if (reservedUsd > budgetUsd) {
    throw new Error(
      `Model reservations ($${reservedUsd.toFixed(2)}) exceed the $${budgetUsd.toFixed(2)} budget.`,
    );
  }
  return reservedUsd;
}
