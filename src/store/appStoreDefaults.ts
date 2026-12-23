import type { AppProfile, LlmProvider, QuickActionCommand } from "./appStoreTypes";

// Retired IDs fail every request, so persisted settings that still carry them are upgraded.
// Keep in sync with replace_retired_model in src-tauri/src/llm.rs.
// Scoped by provider because local runtimes and gateways may serve the same names.
const RETIRED_LLM_MODEL_REPLACEMENTS: Readonly<Partial<Record<LlmProvider, Record<string, string>>>> = {
  openAi: { "gpt-4o-mini": "gpt-6-luna", "gpt-4.1-mini": "gpt-6-luna" },
  deepseek: { "deepseek-chat": "deepseek-flash" },
  claude: { "claude-3-5-sonnet-latest": "claude-haiku-5-5" },
  gemini: { "gemini-1.5-flash": "gemini-3.5-flash-lite" },
  grok: { "grok-2-latest": "grok-4.3" },
  qwen: { "qwen-plus": "qwen3.7-plus" },
  doubao: { "doubao-seed-1-6-250615": "doubao-seed-2-0-lite-260428" },
};

const replaceRetiredLlmModel = (model: string, provider?: LlmProvider): string => {
  const trimmed = model.trim();
  return (provider && RETIRED_LLM_MODEL_REPLACEMENTS[provider]?.[trimmed]) || trimmed;
};

export const normalizeLlmModelOptions = (
  models: string[],
  activeModel?: string,
  provider?: LlmProvider,
) =>
  Array.from(
    new Set(
      [...models, activeModel ?? ""]
        .map((model) => replaceRetiredLlmModel(model, provider))
        .filter(Boolean)
    )
  );

export const DEFAULT_QUICK_ACTION_COMMANDS: QuickActionCommand[] = [
  { id: "translate", label: "翻譯成英文", instruction: "Translate the selected text to English." },
  { id: "summarize", label: "摘要", instruction: "Summarize the selected text concisely." },
  { id: "grammar", label: "修正語法", instruction: "Fix grammar and spelling errors in the selected text." },
  { id: "formalize", label: "正式化", instruction: "Rewrite the selected text in a formal tone." },
];

export const DEFAULT_APP_PROFILES: AppProfile[] = [
  {
    id: "preset-notion",
    name: "Notion",
    keywords: ["notion"],
    enabled: true,
    applyToModes: ["A", "B1", "B2", "C"],
    toneHint: "Use formal and concise business writing style.",
    promptAppendix: "",
    preferredLanguage: "",
    outputMode: "",
    directPaste: null,
  },
  {
    id: "preset-word-docs",
    name: "Word / Docs",
    keywords: ["word", "docs", "google docs"],
    enabled: true,
    applyToModes: ["A", "B1", "B2", "C"],
    toneHint: "Use formal and concise business writing style.",
    promptAppendix: "",
    preferredLanguage: "",
    outputMode: "",
    directPaste: null,
  },
  {
    id: "preset-vscode",
    name: "VS Code",
    keywords: ["visual studio code", "code -"],
    enabled: true,
    applyToModes: ["A", "B1", "B2", "C"],
    toneHint: "Keep technical terms and code symbols unchanged.",
    promptAppendix: "",
    preferredLanguage: "",
    outputMode: "",
    directPaste: null,
  },
  {
    id: "preset-chat",
    name: "LINE / Discord",
    keywords: ["line", "discord", "slack", "telegram", "wechat"],
    enabled: true,
    applyToModes: ["A", "B1", "B2"],
    toneHint: "Use casual chat-friendly style. Keep messages short.",
    promptAppendix: "",
    preferredLanguage: "",
    outputMode: "DirectInject",
    directPaste: true,
  },
  {
    id: "preset-email",
    name: "Gmail / Outlook",
    keywords: ["gmail", "mail.google", "outlook"],
    enabled: true,
    applyToModes: ["A", "B1", "B2", "C"],
    toneHint: "Use formal email writing style.",
    promptAppendix: "",
    preferredLanguage: "",
    outputMode: "",
    directPaste: null,
  },
];

export const DEFAULT_LLM_MODEL_OPTIONS_BY_PROVIDER: Record<LlmProvider, string[]> = {
  openAi: ["gpt-6-luna"],
  gemini: ["gemini-3.5-flash-lite", "gemini-3.8-flash"],
  claude: ["claude-haiku-5-5", "claude-sonnet-5-6"],
  grok: ["grok-4.3"],
  openRouter: ["~openai/gpt-luna-latest", "~anthropic/claude-haiku-latest"],
  qwen: ["qwen3.7-plus", "qwen3.8-flash"],
  doubao: ["doubao-seed-2-0-lite-260428"],
  deepseek: ["deepseek-flash"],
  ollama: ["qwen3.5:4b"],
  llamaCpp: ["Llama-3.2-3B-Instruct-Q4_K_M"],
  lmStudio: ["local-model"],
};

export const LLM_PROVIDER_KEYS = [
  "openAi",
  "gemini",
  "claude",
  "grok",
  "openRouter",
  "ollama",
  "llamaCpp",
  "lmStudio",
  "qwen",
  "doubao",
  "deepseek",
] as const satisfies ReadonlyArray<LlmProvider>;

export const getDefaultLlmModelOptions = (provider: LlmProvider) =>
  [...(DEFAULT_LLM_MODEL_OPTIONS_BY_PROVIDER[provider] ?? DEFAULT_LLM_MODEL_OPTIONS_BY_PROVIDER.openAi)];

export const getDefaultLlmModel = (provider: LlmProvider) =>
  getDefaultLlmModelOptions(provider)[0] ?? "gpt-6-luna";

export const createDefaultLlmModelOptionsByProvider = (): Record<LlmProvider, string[]> =>
  Object.fromEntries(
    LLM_PROVIDER_KEYS.map((provider) => [provider, getDefaultLlmModelOptions(provider)])
  ) as Record<LlmProvider, string[]>;

export const normalizeLlmModelOptionsByProvider = (
  value: Partial<Record<LlmProvider, string[]>> | undefined,
  selectedModelsByProvider?: Partial<Record<LlmProvider, string>>,
): Record<LlmProvider, string[]> =>
  Object.fromEntries(
    LLM_PROVIDER_KEYS.map((provider) => {
      const preferredModel = selectedModelsByProvider?.[provider]?.trim() || getDefaultLlmModel(provider);
      const sourceModels = Array.isArray(value?.[provider])
        ? value[provider] ?? []
        : getDefaultLlmModelOptions(provider);
      return [provider, normalizeLlmModelOptions(sourceModels, preferredModel, provider)];
    })
  ) as Record<LlmProvider, string[]>;

export const normalizeLlmSelectedModelsByProvider = (
  value: Partial<Record<LlmProvider, string>> | undefined,
  modelOptionsByProvider: Partial<Record<LlmProvider, string[]>> | Record<LlmProvider, string[]>,
): Record<LlmProvider, string> =>
  Object.fromEntries(
    LLM_PROVIDER_KEYS.map((provider) => {
      const preferredModel = replaceRetiredLlmModel(value?.[provider] ?? "", provider);
      const providerOptions = normalizeLlmModelOptions(
        Array.isArray(modelOptionsByProvider[provider])
          ? modelOptionsByProvider[provider] ?? []
          : getDefaultLlmModelOptions(provider),
        getDefaultLlmModel(provider),
        provider,
      );
      const nextModel =
        preferredModel && providerOptions.includes(preferredModel)
          ? preferredModel
          : providerOptions[0] ?? getDefaultLlmModel(provider);
      return [provider, nextModel];
    })
  ) as Record<LlmProvider, string>;

export const isLocalRuntimeLlmProvider = (provider: LlmProvider) =>
  provider === "ollama" || provider === "llamaCpp" || provider === "lmStudio";
