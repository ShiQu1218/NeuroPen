import { useAppStore } from "../store/useAppStore";
import { normalizeSttEngine, normalizeSttLanguage } from "./appText";

// Order matters: a provider switch reloads its remembered model before the new
// model is applied, and custom variants must exist before a language uses them.
const SYNCED_SETTINGS = [
  "wakeWord",
  "hotkey",
  "recordingMode",
  "dialogHotkey",
  "screenshotHotkey",
  "sttEnabled",
  "selectionEnabled",
  "screenshotEnabled",
  "sttEngine",
  "sttLanguage",
  "sttModelPath",
  "outputMode",
  "sttOutputStrategy",
  "punctuationMode",
  "contextAwareTone",
  "screenContextEnabled",
  "vocabularyTerms",
  "replacementRules",
  "llmProvider",
  "llmModel",
  "llmModelOptions",
  "customLanguageVariants",
  "language",
  "themePreference",
  "preferredLanguage",
  "modeAPrompt",
  "modeBPrompt",
  "modeCPrompt",
  "modeAStreamOutput",
  "modeBStreamOutput",
  "ttsVoice",
  "ttsRate",
  "ttsPitch",
  "microphoneSource",
  "launchOnStartup",
  "quickActionCommands",
  "historyEnabled",
  "incognito",
  "preferenceLearningEnabled",
  "appProfiles",
  "translationTarget",
] as const;

export type SettingsSavedPayload = Partial<
  Pick<ReturnType<typeof useAppStore.getState>, (typeof SYNCED_SETTINGS)[number]>
>;

/** Every window owns its own store, so each one applies the broadcast itself. */
export function applySettingsToStore(payload: SettingsSavedPayload) {
  const store = useAppStore.getState();
  const next: SettingsSavedPayload = {
    ...payload,
    // An empty wake word would route every dictation to the assistant.
    wakeWord: payload.wakeWord || undefined,
    sttEngine: payload.sttEngine && normalizeSttEngine(payload.sttEngine),
    sttLanguage: payload.sttLanguage && normalizeSttLanguage(payload.sttLanguage),
  };
  for (const key of SYNCED_SETTINGS) {
    const value = next[key];
    if (value === undefined || value === null) continue;
    const setter = `set${key[0].toUpperCase()}${key.slice(1)}` as `set${Capitalize<typeof key>}`;
    (store[setter] as (value: unknown) => void)(value);
  }
}
