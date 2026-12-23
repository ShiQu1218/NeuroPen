import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { settingsService } from "../services/settingsService";
import { useAppStore, type SttEngine } from "../store/useAppStore";
import { normalizeSttEngine } from "./appText";

/** `null` means the check itself failed, so callers must not act on it. */
export async function checkSpeechEngine(engine: SttEngine, modelPath: string): Promise<boolean | null> {
  try {
    if (engine === "openAi") {
      return await settingsService.hasSttApiKey();
    }
    const [capabilities, models] = await Promise.all([
      settingsService.getSttCapabilities(),
      settingsService.listLocalSttModels(),
    ]);
    return capabilities.localAvailable
      && models.some((model) => model.installed && model.modelPath === modelPath);
  } catch (error) {
    console.warn("[SetupGuide] speech engine check failed:", error);
    return null;
  }
}

/**
 * Startup decision, made only by the main window. It writes the state only while
 * undecided, so it can never overwrite a "done" saved by the Settings window.
 */
export async function openSetupGuideIfNeeded() {
  const { setupGuideState, setSetupGuideState, sttEngine, sttModelPath } = useAppStore.getState();
  if (setupGuideState === "done") return;
  const usable = await checkSpeechEngine(normalizeSttEngine(String(sttEngine)), sttModelPath);
  if (usable === null) return;
  if (setupGuideState === "undecided") {
    // Already usable before the guide ever ran: an upgrading user.
    setSetupGuideState(usable ? "done" : "inProgress");
  }
  if (usable) return;
  const settingsWindow = await WebviewWindow.getByLabel("settings");
  await settingsWindow?.show();
  await settingsWindow?.unminimize();
  await settingsWindow?.setFocus();
}

const DICTATION_ARRIVAL_MS = 60_000;

/**
 * Tells dictated text apart from typed or pasted text: a transcript must arrive
 * while the practice field is focused, and the field must then change without
 * the user pressing a key. Injected keys carry no `code`, except Ctrl+V.
 */
export function createDictationDetector(now: () => number = Date.now) {
  let armedAt: number | null = null;
  return {
    transcript(text: string, fieldFocused: boolean) {
      armedAt = fieldFocused && text.trim() ? now() : null;
    },
    keyDown(code: string) {
      if (code && !/^(Control|KeyV)/.test(code)) armedAt = null;
    },
    blur() {
      armedAt = null;
    },
    change(value: string) {
      const dictated = armedAt !== null && now() - armedAt < DICTATION_ARRIVAL_MS && value.trim() !== "";
      if (dictated) armedAt = null;
      return dictated;
    },
  };
}
