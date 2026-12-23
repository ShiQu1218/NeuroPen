import { mainWindowService } from "../../services/mainWindowService";
import { resolveSttModelReference, useAppStore } from "../../store/useAppStore";
import { normalizeSttEngine, normalizeSttLanguage } from "../../utils/appText";
import { applySettingsToStore, type SettingsSavedPayload } from "../../utils/settingsSync";
import { hideWindowByLabel, preventCloseDestroy } from "../../utils/windowLifecycle";
import type { SelectionListenerState, StatusSetter, TranslateFn } from "./listenerTypes";

const MAIN_WINDOW_AUX_LABELS = [
  "settings",
  "preview",
  "quick-action",
  "recording-indicator",
  "screenshot-overlay",
] as const;

export interface ModeStartPayload {
  has_selection: boolean;
  selected_text: string | null;
  initial_mode: string;
  hwnd: number;
  sessionId?: number;
}

export function createSelectionListenerState(): SelectionListenerState {
  return {
    qaInteracting: false,
    selectionAnchorPinUntil: 0,
    lastSelectionFingerprint: "",
    suppressedSelectionFingerprint: "",
    selectionWatchSuppressedUntil: 0,
    qaHideTimer: null,
    qaResyncTimer: null,
    lastSelectionSnapshot: null,
    focusSessionId: undefined,
  };
}

export function cleanupSelectionListenerState(selectionState: SelectionListenerState) {
  if (selectionState.qaHideTimer) {
    clearTimeout(selectionState.qaHideTimer);
  }
  if (selectionState.qaResyncTimer) {
    clearTimeout(selectionState.qaResyncTimer);
  }
}

async function waitForStoreHydration() {
  if (useAppStore.persist.hasHydrated()) {
    return;
  }
  await new Promise<void>((resolve) => {
    useAppStore.persist.onFinishHydration(() => resolve());
  });
}

export async function initializeMainWindowRuntime() {
  for (const label of MAIN_WINDOW_AUX_LABELS) {
    preventCloseDestroy(label);
  }

  await waitForStoreHydration();

  const store = useAppStore.getState();
  const backendHotkeys = await mainWindowService.getRegisteredHotkeys().catch((err) => {
    console.warn("[App] get_registered_hotkeys failed:", err);
    return null;
  });

  const initialTriggerHotkey =
    backendHotkeys?.triggerPersisted ? backendHotkeys.triggerHotkey : store.hotkey;
  const initialScreenshotHotkey =
    backendHotkeys?.screenshotPersisted ? backendHotkeys.screenshotHotkey : store.screenshotHotkey;
  const initialDialogHotkey =
    backendHotkeys?.dialogPersisted ? backendHotkeys.dialogHotkey : store.dialogHotkey;

  if (initialTriggerHotkey !== store.hotkey) {
    store.setHotkey(initialTriggerHotkey);
  }
  if (initialScreenshotHotkey !== store.screenshotHotkey) {
    store.setScreenshotHotkey(initialScreenshotHotkey);
  }
  if (initialDialogHotkey !== store.dialogHotkey) {
    store.setDialogHotkey(initialDialogHotkey);
  }
  if (!backendHotkeys || backendHotkeys.triggerHotkey !== initialTriggerHotkey) {
    await mainWindowService.changeHotkey(initialTriggerHotkey).catch((err) => {
      console.warn("[App] change_hotkey init failed, keeping stored value:", err);
    });
  }
  if (!backendHotkeys || backendHotkeys.screenshotHotkey !== initialScreenshotHotkey) {
    await mainWindowService.changeScreenshotHotkey(initialScreenshotHotkey).catch((err) => {
      console.warn("[App] change_screenshot_hotkey init failed:", err);
    });
  }
  if (!backendHotkeys || backendHotkeys.dialogHotkey !== initialDialogHotkey) {
    await mainWindowService.changeDialogHotkey(initialDialogHotkey).catch((err) => {
      console.warn("[App] change_dialog_hotkey init failed:", err);
    });
  }

  await mainWindowService.setRuntimeSttConfig(
    normalizeSttEngine(String(store.sttEngine)),
    resolveSttModelReference(
      normalizeSttEngine(String(store.sttEngine)),
      store.sttModelPath,
    ),
    normalizeSttLanguage(store.sttLanguage),
  ).catch((err) => {
    console.warn("[App] set_runtime_stt_config init failed:", err);
  });

  await mainWindowService.setAudioDevice(store.microphoneSource ?? "").catch((err) => {
    console.warn("[App] set_audio_device init failed:", err);
  });
}

export function applySettingsSavedPayload(
  payload: SettingsSavedPayload,
  t: TranslateFn,
  setStatusMsg: StatusSetter,
) {
  applySettingsToStore(payload);
  if (payload.selectionEnabled === false) {
    void hideWindowByLabel("quick-action");
  }
  if (payload.screenshotEnabled === false) {
    void hideWindowByLabel("screenshot-overlay");
  }
  if (payload.sttEngine || payload.sttLanguage || typeof payload.sttModelPath === "string") {
    const nextStore = useAppStore.getState();
    const nextEngine = normalizeSttEngine(String(nextStore.sttEngine));
    void mainWindowService.setRuntimeSttConfig(
      nextEngine,
      resolveSttModelReference(nextEngine, nextStore.sttModelPath),
      normalizeSttLanguage(nextStore.sttLanguage),
    ).catch((err) => {
      console.warn("[App] set_runtime_stt_config sync failed:", err);
    });
  }

  setStatusMsg(t("status.settingsUpdated"));
  setTimeout(() => setStatusMsg(t("status.readyHoldHotkey")), 2000);
}
