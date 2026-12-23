import { useEffect, useRef, useState } from "react";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { listen, emit } from "@tauri-apps/api/event";
import { useI18n } from "../i18n";
import type { SafeRegister } from "./mainWindow/listenerTypes";
import {
  applySettingsSavedPayload,
  cleanupSelectionListenerState,
  createSelectionListenerState,
  initializeMainWindowRuntime,
  type ModeStartPayload,
} from "./mainWindow/controllerHelpers";
import { registerScreenshotListeners } from "./mainWindow/screenshotListeners";
import { registerSelectionListeners } from "./mainWindow/selectionListeners";
import { registerSttFinalRouter, type RecordingTarget } from "./mainWindow/sttFinalRouter";
import { mainWindowService } from "../services/mainWindowService";
import { resolveSttModelReference, useAppStore } from "../store/useAppStore";
import { openAssistantDialog } from "../utils/previewWindow";
import { normalizeSttEngine, normalizeSttLanguage } from "../utils/appText";
import { generatePreferenceRequestId } from "../utils/preferenceLearning";
import type { SettingsSavedPayload } from "../utils/settingsSync";

export function useMainWindowController() {
  const { t } = useI18n();
  // Keep a ref so event-listener closures always use the latest translation function.
  const tRef = useRef(t);
  tRef.current = t;
  const tLive: typeof t = (...args) => tRef.current(...args);
  const [statusMsg, setStatusMsg] = useState(t("status.readyHoldHotkey"));
  const statusReadyRef = useRef(false);
  const resetSession = useAppStore((s) => s.resetSession);
  const setSttError = (message: string) => useAppStore.getState().setSttError(message);

  useEffect(() => {
    if (!statusReadyRef.current) {
      statusReadyRef.current = true;
      return;
    }
    void emit("neuropen://status", { message: statusMsg });
  }, [statusMsg]);

  // When the UI language changes, refresh the idle status message.
  const language = useAppStore((s) => s.language);
  useEffect(() => {
    setStatusMsg(t("status.readyHoldHotkey"));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [language]);

  useEffect(() => {
    // `cancelled` flag handles React StrictMode double-mount:
    // StrictMode: mount → cleanup (cancelled=true) → re-mount.
    // Without this flag, the first mount's async listeners never get cleaned
    // up because `unlisten` is still empty when cleanup runs synchronously.
    let cancelled = false;
    const unlisten: Array<() => void> = [];
    const selectionState = createSelectionListenerState();
    // The native hotkey events and microphone startup are asynchronous. Keep the
    // physical press state separate from the store so a release that happens
    // during initialization is still honoured after a slow device/API startup.
    let hotkeyHeld = false;
    // Snapshot the gesture for a session: changing settings during capture must
    // not reinterpret the release of the key that started it.
    let recordingMode: "hold" | "toggle" = "hold";
    let requestedRecordingAction: "finish" | "cancel" | null = null;
    let recordingStartupInFlight = false;
    let recordingStopInFlight = false;
    // Keep the target captured for this recording separate from the selection
    // watcher's latest state. A later selection must not retarget its final STT.
    let recordingTarget: RecordingTarget | undefined;
    const pendingRecordings: RecordingTarget[] = [];
    // Target of a failed transcription whose audio the backend still holds.
    let failedRecording: RecordingTarget | undefined;
    let routingCount = 0;
    let settingsFieldFocused = false;

    const safeRegister: SafeRegister = async (event, handler) => {
      const u = await listen(event, handler);
      if (cancelled) {
        u();
      } else {
        unlisten.push(u);
      }
    };

    // Sent directly and forced: the indicator must show it even over a retry offer,
    // and the state effect skips a message that is already the current one.
    const announce = (message: string) => {
      setStatusMsg(message);
      void emit("neuropen://status", { message, force: true });
    };
    const announceStartFailure = (err: unknown) => {
      useAppStore.getState().setSttError(String(err));
      announce(`${tLive("status.recordingStartFailed")}: ${String(err)}`);
    };

    const stopRecordingNow = async () => {
      // Keep every stop path here so hotkey release, early aborts, and failures
      // all reset recording state and status text the same way.
      const store = useAppStore.getState();
      if (!store.isRecording || recordingStopInFlight) return;
      recordingStopInFlight = true;
      // The backend may emit stt://final or stt://error before this invoke
      // resolves. Queue the captured target before awaiting so that event always
      // consumes the right recording, rather than leaving a stale token for the
      // next final result.
      const stoppedRecording = recordingTarget ?? { selectedText: "" };
      recordingTarget = undefined;
      pendingRecordings.push(stoppedRecording);
      try {
        const normalizedSttEngine = normalizeSttEngine(store.sttEngine);
        await mainWindowService.stopRecording(
          normalizedSttEngine,
          resolveSttModelReference(normalizedSttEngine, store.sttModelPath),
          normalizeSttLanguage(store.sttLanguage),
        );
        store.setIsRecording(false);
        setStatusMsg(tLive("status.recognizing"));
      } catch (err) {
        // A final/error event may already have consumed this entry. Remove only
        // this recording's still-pending token so a newer final cannot inherit it.
        const pendingIndex = pendingRecordings.indexOf(stoppedRecording);
        if (pendingIndex !== -1) {
          pendingRecordings.splice(pendingIndex, 1);
        }
        console.error("[App] stop_recording failed:", err);
        store.setSttError(String(err));
        store.setIsRecording(false);
        setStatusMsg(tLive("status.stopRecordingFailed"));
      } finally {
        recordingStopInFlight = false;
      }
    };

    const cancelRecordingNow = async () => {
      if (recordingStopInFlight) return;
      recordingStopInFlight = true;
      const store = useAppStore.getState();
      const sessionId = recordingTarget?.focusSessionId;
      try {
        await mainWindowService.cancelRecording();
        store.setIsRecording(false);
        recordingTarget = undefined;
        setStatusMsg(tLive("status.recordingCancelled"));
        if (sessionId !== undefined) {
          // The audio is already discarded: a restore failure is not a failed cancel.
          await mainWindowService.restoreClipboard(sessionId).catch((err) => {
            store.setSttError(String(err));
          });
        }
      } catch (err) {
        requestedRecordingAction = null;
        store.setSttError(String(err));
        setStatusMsg(tLive("status.recordingCancelFailed"));
      } finally {
        recordingStopInFlight = false;
      }
    };

    const retryFailedRecording = async () => {
      const store = useAppStore.getState();
      const target = failedRecording;
      // Taking the target first turns a double click into a no-op.
      if (!target) return;
      // The indicator closes the offer on click, so say when the retry never started.
      const reoffer = () => void emit("neuropen://recording-retry-rejected");
      if (recordingStartupInFlight || store.isRecording) {
        reoffer();
        return;
      }
      failedRecording = undefined;
      // Queued before awaiting, for the same reason as in stopRecordingNow.
      pendingRecordings.push(target);
      try {
        await mainWindowService.retryTranscription();
        setStatusMsg(tLive("status.recognizing"));
      } catch (err) {
        console.error("[App] retry_transcription failed:", err);
        // An event may already have consumed the entry and settled this retry.
        const pendingIndex = pendingRecordings.indexOf(target);
        if (pendingIndex === -1) return;
        pendingRecordings.splice(pendingIndex, 1);
        store.setSttError(String(err));
        if (!useAppStore.getState().isRecording) {
          failedRecording = target;
          reoffer();
        }
      }
    };

    const dismissFailedRecording = async () => {
      const target = failedRecording;
      if (!target) return;
      failedRecording = undefined;
      const store = useAppStore.getState();
      const report = (err: unknown) => store.setSttError(String(err));
      await mainWindowService.discardFailedRecording().catch(report);
      if (target.focusSessionId !== undefined) {
        await mainWindowService.restoreClipboard(target.focusSessionId).catch(report);
      }
    };

    const requestRecordingAction = async (action: "finish" | "cancel") => {
      if (recordingStopInFlight) return;
      // Cancellation takes priority over a pending finish during device startup.
      if (requestedRecordingAction !== "cancel") requestedRecordingAction = action;
      if (recordingStartupInFlight) return;
      if (!useAppStore.getState().isRecording) return;
      if (requestedRecordingAction === "cancel") await cancelRecordingNow();
      else await stopRecordingNow();
    };

    const handleRecordingPress = async () => {
      if (hotkeyHeld) return; // Ignore native key repeat.
      hotkeyHeld = true;
      if (recordingMode === "toggle") await requestRecordingAction("finish");
    };

    const ensureSttReady = async (sttEngine: ReturnType<typeof normalizeSttEngine>) => {
      if (sttEngine !== "openAi") {
        return true;
      }
      let hasKey: boolean;
      try {
        hasKey = await mainWindowService.hasSttApiKey();
      } catch (err) {
        console.error("[App] has_stt_api_key failed:", err);
        announceStartFailure(err);
        return false;
      }
      if (hasKey) {
        return true;
      }
      const store = useAppStore.getState();
      store.setSttError(tLive("error.sttApiKeyRequired"));
      announce(tLive("status.setupSttApiKey"));
      return false;
    };

    const startRecordingCapture = async (target: RecordingTarget) => {
      const { focusSessionId } = target;
      const store = useAppStore.getState();
      // Avoid opening the microphone at all if the key was released while an
      // earlier preparation step (for example API-key validation) was pending.
      if (requestedRecordingAction || (recordingMode === "hold" && !hotkeyHeld)) {
        // Nothing was captured: release the cached target and drop the
        // "recording" status the caller already showed.
        setStatusMsg(tLive("status.readyHoldHotkey"));
        if (focusSessionId !== undefined) {
          await mainWindowService.restoreClipboard(focusSessionId).catch((err) => {
            console.warn("[App] restore after aborted start failed:", err);
          });
        }
        return;
      }
      try {
        await mainWindowService.startRecording();
        // Commit this token only after native capture accepted the start. A
        // rejected newer hotkey must not retarget a still-pending final result.
        recordingTarget = { ...target, incognito: store.incognito };
        failedRecording = undefined;
        store.setIsRecording(true);
        // Chromium exposes a page only after being asked; ask while the user speaks.
        if (store.screenContextEnabled && !store.incognito && !target.selectedText && focusSessionId) {
          void mainWindowService.primeScreenContext(focusSessionId).catch((err) => {
            console.warn("[App] prime_screen_context failed:", err);
          });
        }
        // Do not time-limit this latch: starting some audio devices can take longer
        // than the old 800 ms grace period. Once released, capture must stop even
        // when startup finishes much later.
        if (requestedRecordingAction === "cancel") {
          await cancelRecordingNow();
        } else if (requestedRecordingAction === "finish" || (recordingMode === "hold" && !hotkeyHeld)) {
          await stopRecordingNow();
        }
      } catch (err) {
        console.error("[App] start_recording failed:", err);
        store.setIsRecording(false);
        announceStartFailure(err);
      }
    };

    const prepareSelectionRecording = async (selectedText: string) => {
      const store = useAppStore.getState();
      store.setSelectedText(selectedText);
      store.setCurrentMode("B2");
      setStatusMsg(tLive("status.selectionRecording"));

      // Hide the quick-action window once we commit to spoken follow-up so the
      // selection workflow has a single active surface.
      const qaWin = await WebviewWindow.getByLabel("quick-action");
      if (qaWin) {
        selectionState.qaInteracting = false;
        await qaWin.hide();
      }
    };

    (async () => {
      await initializeMainWindowRuntime();

      await safeRegister<{
        mode: "A" | "B1" | "B2" | "C";
        selectedText?: string;
        instruction?: string;
        requestId?: string;
        sourceRequestId?: string;
        sessionId?: number;
        preferenceCategoryKey?: string;
        preferenceCategoryLabel?: string;
        quickActionCommandId?: string;
      }>("neuropen://llm-session-context", (event) => {
        const store = useAppStore.getState();
        store.setCurrentMode(event.payload.mode);
        store.setLastSelectedText(event.payload.selectedText ?? "");
        store.setLastInstruction(event.payload.instruction ?? "");
        store.setCurrentRequestContext({
          requestId: event.payload.requestId,
          preferenceCategoryKey: event.payload.preferenceCategoryKey,
          preferenceCategoryLabel: event.payload.preferenceCategoryLabel,
          quickActionCommandId: event.payload.quickActionCommandId,
        });
        store.setCurrentFeedbackRating(null);
        const requestId = event.payload.requestId?.trim();
        if (requestId && (event.payload.sourceRequestId || event.payload.sessionId)) {
          void mainWindowService
            .bindFocusSession(
              requestId,
              event.payload.sourceRequestId ? undefined : event.payload.sessionId,
              event.payload.sourceRequestId,
            )
            .catch((err) => console.warn("[App] bind focus session failed:", err));
        }
      });

      await safeRegister<SettingsSavedPayload>(
        "neuropen://settings-saved",
        (event) => {
          applySettingsSavedPayload(event.payload, tLive, setStatusMsg);
        }
      );

      await safeRegister<{ requestId?: string }>(
        "neuropen://cancel-preview-request",
        (event) => {
          const requestId = event.payload.requestId?.trim();
          if (!requestId) {
            return;
          }

          // Ask the backend to drop the matching network task even when this
          // window has already advanced to another request. Its registry also
          // records an early cancellation if the invoke has not registered yet.
          void mainWindowService.cancelLlmRequest(requestId).catch((err) => {
            console.warn("[App] cancel preview request failed:", err);
          });

          const store = useAppStore.getState();
          if (requestId !== store.currentRequestId) {
            return;
          }
          store.setLlmOutput("");
          store.setIsLlmLoading(false);
          store.setLlmError("");
          store.clearCurrentRequestContext();
        }
      );

      await registerSelectionListeners({
        safeRegister,
        selectionState,
        // A kept retry target does not count: pausing quick actions for as long as the
        // offer stays open is worse than a retry that ends in the preview window.
        isBusy: () =>
          useAppStore.getState().isRecording || pendingRecordings.length > 0 || routingCount > 0,
      });

      // ── 1. hotkey PRESS → start recording ──
      await safeRegister<ModeStartPayload>("neuropen://mode-start", async (event) => {
        const store = useAppStore.getState();

        if (store.isRecording || recordingStartupInFlight || recordingStopInFlight) {
          await handleRecordingPress();
          return;
        }
        if (hotkeyHeld) return;
        if (!store.sttEnabled) {
          announce(tLive("status.sttFeatureDisabled"));
          setTimeout(() => setStatusMsg(tLive("status.readyHoldHotkey")), 1500);
          return;
        }

        hotkeyHeld = true;
        recordingMode = store.recordingMode;
        requestedRecordingAction = null;
        recordingStartupInFlight = true;
        try {
          // ── New session ──
          const { has_selection, selected_text, inOwnSettings } = event.payload;
          if (import.meta.env.DEV) console.log("[App] neuropen://mode-start", event.payload);

          resetSession();
          const sttEngine = normalizeSttEngine(store.sttEngine);

          if (has_selection && selected_text && store.selectionEnabled) {
            await prepareSelectionRecording(selected_text);
            if (await ensureSttReady(sttEngine)) {
              await startRecordingCapture({
                focusSessionId: event.payload.sessionId,
                selectedText: selected_text,
                inOwnSettings,
              });
            }
          } else {
            store.setCurrentMode("A");
            setStatusMsg(tLive(recordingMode === "toggle"
              ? "status.recordingPressToStop"
              : "status.recordingReleaseToStop"));
            if (await ensureSttReady(sttEngine)) {
              await startRecordingCapture({
                focusSessionId: event.payload.sessionId,
                selectedText: "",
                inOwnSettings,
              });
            }
          }
        } finally {
          recordingStartupInFlight = false;
        }
      });

      await safeRegister("neuropen://recording-press", handleRecordingPress);
      // Sent directly: the status text is unchanged, so the state effect would not
      // bring the already hidden indicator back.
      await safeRegister("neuropen://transcription-busy", () =>
        emit("neuropen://status", { message: tLive("status.recognizing") }));
      await safeRegister("neuropen://recording-finish", () => requestRecordingAction("finish"));
      await safeRegister("neuropen://recording-cancel", () => requestRecordingAction("cancel"));
      await safeRegister("neuropen://recording-retry", retryFailedRecording);
      await safeRegister("neuropen://recording-dismiss", dismissFailedRecording);
      // The backend has already dropped the audio; release the rest the same way.
      await safeRegister("stt://retry-expired", dismissFailedRecording);

      // ── 2. hotkey RELEASE → finish only in hold mode ──
      await safeRegister("neuropen://hotkey-release", async () => {
        hotkeyHeld = false;
        if (recordingMode === "hold") {
          await requestRecordingAction("finish");
        }
      });

      await safeRegister("hotkey://dialog", async () => {
        const store = useAppStore.getState();
        if (store.isRecording) {
          return;
        }
        const previewWin = await WebviewWindow.getByLabel("preview");
        if (await previewWin?.isVisible().catch(() => false)) {
          await openAssistantDialog();
          return;
        }
        // Capture and bind the app that owned focus before the dialog takes it.
        // The first prompt can then inherit this target just like later refinements.
        const requestId = generatePreferenceRequestId();
        const focus = await mainWindowService.lockWindow();
        await mainWindowService.bindFocusSession(requestId, focus.sessionId);
        store.setCurrentMode("C");
        await openAssistantDialog(requestId);
      });

      await registerScreenshotListeners({
        safeRegister,
        t: tLive,
        setStatusMsg,
        setSttError,
      });

      await safeRegister<{ editable: boolean }>("neuropen://settings-field-focus", (event) => {
        settingsFieldFocused = event.payload.editable;
      });

      await registerSttFinalRouter({
        isSettingsFieldFocused: () => settingsFieldFocused,
        safeRegister: (event, handler) =>
          safeRegister(event, async (payload) => {
            routingCount += 1;
            try {
              await handler(payload as Parameters<typeof handler>[0]);
            } finally {
              routingCount -= 1;
            }
          }),
        t: tLive,
        setStatusMsg,
        setSttError,
        takeRecording: () => pendingRecordings.shift(),
      });

      await safeRegister<{ text: string; outputMode: "DirectInject" | "PreviewStream"; truncated: boolean; requestId?: string }>(
        "llm://result",
        (event) => {
          const store = useAppStore.getState();
          const requestId = event.payload.requestId?.trim();
          if (!requestId || requestId !== store.currentRequestId) {
            return;
          }
          // The backend emits a final result for both output modes. Keep it in the
          // main-window store so PreviewStream sessions can be persisted even
          // though incremental tokens belong to the Preview window.
          store.setLlmOutput(event.payload.text);
          store.setLlmTruncated(event.payload.truncated);

          if (event.payload.text.trim() && !store.incognito && store.historyEnabled) {
            const mode = store.currentMode || "C";
            void mainWindowService.historySave({
              mode,
              inputText: store.lastSelectedText || "",
              instruction: store.lastInstruction || "",
              output: event.payload.text,
              provider: store.llmProvider,
              model: store.llmModel,
              requestId,
              preferenceCategoryKey: store.currentPreferenceCategoryKey || undefined,
              preferenceCategoryLabel: store.currentPreferenceCategoryLabel || undefined,
              quickActionCommandId: store.currentQuickActionCommandId || undefined,
            });
          }
        }
      );

      // ── 3.6. STT metrics (Feature 13) ──
      await safeRegister<{ durationMs: number; audioLengthSecs: number }>(
        "stt://metrics",
        (event) => {
          useAppStore.getState().setSttDurationMs(event.payload.durationMs);
        }
      );

      // ── 4. STT error ──
      await safeRegister<{ message: string; canRetry?: boolean }>("stt://error", (event) => {
        console.error("[App] stt://error:", event.payload.message);
        const store = useAppStore.getState();
        const failed = pendingRecordings.shift();
        failedRecording = event.payload.canRetry ? failed ?? { selectedText: "" } : undefined;
        store.setSttError(event.payload.message);
        store.setIsRecording(false);
        const message = tLive("status.sttError", { reason: event.payload.message });
        // With no offer to carry it, the reason needs to stay up long enough to read.
        if (event.payload.canRetry) setStatusMsg(message);
        else announce(message);
      });

      // ── 5. Undo result ──
      await safeRegister<{ success: boolean; reason?: string }>(
        "neuropen://undo-result",
        (event) => {
          if (event.payload.success) {
            setStatusMsg(tLive("status.undoSuccess"));
          } else {
            setStatusMsg(tLive("status.undoFailed", { reason: event.payload.reason ?? "" }));
          }
          setTimeout(() => setStatusMsg(tLive("status.readyHoldHotkey")), 2000);
        }
      );
    })();

    return () => {
      cancelled = true;
      cleanupSelectionListenerState(selectionState);
      unlisten.forEach((fn) => fn());
    };
  }, [resetSession]);
}
