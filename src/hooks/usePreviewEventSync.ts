import { emit, listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { useEffect, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import { useAppStore } from "../store/useAppStore";
import type { PreviewSourceMode } from "../utils/previewWindow";
import type { PreviewAttachment } from "../utils/previewAttachments";
import { resetPreviewWindowSize } from "../utils/previewLayout";
import { applySettingsToStore, type SettingsSavedPayload } from "../utils/settingsSync";

export interface PreviewSession {
  generation: number;
  type: "text" | "screenshot";
  selectedText: string;
  sourceMode: PreviewSourceMode;
  instruction: string;
  attachments: PreviewAttachment[];
  promptAppendix: string;
  preferredLanguage: string;
  requestId: string;
  preferenceCategoryKey: string;
  preferenceCategoryLabel: string;
  quickActionCommandId?: string;
  feedbackRating: "up" | "down" | null;
  usedScreenContext?: boolean;
}

interface UsePreviewEventSyncOptions {
  fallbackTtsActiveRef: MutableRefObject<boolean>;
  sessionGenerationRef: MutableRefObject<number>;
  setAnimKey: Dispatch<SetStateAction<number>>;
  setPreviewSession: Dispatch<SetStateAction<PreviewSession | null>>;
}

export function usePreviewEventSync({
  fallbackTtsActiveRef,
  sessionGenerationRef,
  setAnimKey,
  setPreviewSession,
}: UsePreviewEventSyncOptions) {
  useEffect(() => {
    let cancelled = false;
    const unlisten: Array<() => void> = [];
    let llmStartTime = 0;

    const matchesActiveRequest = (requestId: string | undefined) => {
      const activeRequestId = useAppStore.getState().currentRequestId.trim();
      return !!requestId && !!activeRequestId && requestId.trim() === activeRequestId;
    };

    void (async () => {
      const register = async <T,>(event: string, handler: (e: { payload: T }) => void) => {
        const unlistenEvent = await listen<T>(event, handler);
        if (cancelled) {
          unlistenEvent();
        } else {
          unlisten.push(unlistenEvent);
        }
      };

      await register<{ text: string; requestId?: string }>("llm://token", (event) => {
        if (!matchesActiveRequest(event.payload.requestId)) {
          return;
        }
        const currentState = useAppStore.getState();
        // Record time-to-first-token once, then keep appending incremental output.
        if (currentState.llmOutput === "" && llmStartTime > 0) {
          currentState.setLlmDurationMs(Date.now() - llmStartTime);
        }
        currentState.setLlmOutput(currentState.llmOutput + event.payload.text);
      });

      await register<{ truncated: boolean; requestId?: string }>("llm://result", (event) => {
        if (event.payload.truncated && matchesActiveRequest(event.payload.requestId)) {
          useAppStore.getState().setLlmTruncated(true);
        }
      });

      await register<{ requestId?: string }>("llm://done", (event) => {
        if (!matchesActiveRequest(event.payload?.requestId)) {
          return;
        }
        const currentState = useAppStore.getState();
        if (llmStartTime > 0) {
          currentState.setLlmDurationMs(Date.now() - llmStartTime);
        }
        currentState.setIsLlmLoading(false);
      });

      await register<{ message: string; requestId?: string }>("llm://error", (event) => {
        if (!matchesActiveRequest(event.payload.requestId)) {
          return;
        }
        const currentState = useAppStore.getState();
        currentState.setLlmError(event.payload.message);
        currentState.setIsLlmLoading(false);
      });

      await register<{
        selectedText?: string;
        instruction?: string;
        sessionType?: "text" | "screenshot";
        sourceMode?: PreviewSourceMode;
        startLoading?: boolean;
        promptAppendix?: string;
        preferredLanguage?: string;
        requestId?: string;
        preferenceCategoryKey?: string;
        preferenceCategoryLabel?: string;
        quickActionCommandId?: string;
        attachments?: PreviewAttachment[];
        usedScreenContext?: boolean;
      }>("neuropen://preview-session", (event) => {
        const currentState = useAppStore.getState();
        const previousRequestId = currentState.currentRequestId.trim();
        const nextRequestId = event.payload.requestId?.trim() ?? "";
        // Invalidate pending preview work before accepting a new session. This also
        // makes async setup in the controller abandon work for the previous session.
        sessionGenerationRef.current += 1;
        if (previousRequestId && previousRequestId !== nextRequestId) {
          void emit("neuropen://cancel-preview-request", { requestId: previousRequestId }).catch((err) => {
            console.warn("[Preview] cancel previous request failed:", err);
          });
        }
        const startLoading = event.payload.startLoading ?? true;
        llmStartTime = startLoading ? Date.now() : 0;
        void invoke("clear_conversation");
        // Every preview session starts from a known window size so old long answers
        // do not leave the next session oversized before new content arrives.
        void (async () => {
          try {
            await resetPreviewWindowSize();
          } catch (err) {
            console.warn("[Preview] preview-session resize failed:", err);
          }
        })();
        setAnimKey((key) => key + 1);
        currentState.setLlmOutput("");
        currentState.setIsLlmLoading(startLoading);
        currentState.setLlmError("");
        currentState.setLastSelectedText(event.payload.selectedText ?? "");
        currentState.setLastInstruction(event.payload.instruction ?? "");
        currentState.setLlmDurationMs(0);
        currentState.setCurrentRequestContext({
          requestId: event.payload.requestId,
          preferenceCategoryKey: event.payload.preferenceCategoryKey,
          preferenceCategoryLabel: event.payload.preferenceCategoryLabel,
          quickActionCommandId: event.payload.quickActionCommandId,
        });
        currentState.setCurrentFeedbackRating(null);
        if (event.payload.sessionType === "screenshot") {
          // Screenshot session starts with an attachment preview, not an LLM call yet.
          // Keep loading false even if the follow-up attachment event is delayed/missed.
          currentState.setIsLlmLoading(false);
          setPreviewSession({
            generation: sessionGenerationRef.current,
            type: "screenshot",
            selectedText: "",
            sourceMode: "C",
            instruction: "",
            attachments: [],
            promptAppendix: event.payload.promptAppendix ?? "",
            preferredLanguage: event.payload.preferredLanguage ?? "",
            requestId: event.payload.requestId ?? "",
            preferenceCategoryKey: event.payload.preferenceCategoryKey ?? "",
            preferenceCategoryLabel: event.payload.preferenceCategoryLabel ?? "",
            quickActionCommandId: event.payload.quickActionCommandId,
            feedbackRating: null,
          });
          return;
        }
        setPreviewSession({
          generation: sessionGenerationRef.current,
          type: "text",
          selectedText: event.payload.selectedText ?? "",
          sourceMode: event.payload.sourceMode ?? "C",
          instruction: event.payload.instruction ?? "",
          attachments: event.payload.attachments ?? [],
          usedScreenContext: event.payload.usedScreenContext,
          promptAppendix: event.payload.promptAppendix ?? "",
          preferredLanguage: event.payload.preferredLanguage ?? "",
          requestId: event.payload.requestId ?? "",
          preferenceCategoryKey: event.payload.preferenceCategoryKey ?? "",
          preferenceCategoryLabel: event.payload.preferenceCategoryLabel ?? "",
          quickActionCommandId: event.payload.quickActionCommandId,
          feedbackRating: null,
        });
      });

      await register<{ text: string; truncated?: boolean }>("neuropen://preview-static-output", (event) => {
        const currentState = useAppStore.getState();
        currentState.setLlmOutput(event.payload.text ?? "");
        currentState.setLlmTruncated(!!event.payload.truncated);
        currentState.setIsLlmLoading(false);
        currentState.setLlmError("");
      });

      // Preview follow-up requests reuse app-profile and TTS settings from the
      // shared store, so keep this window in sync without requiring a reopen.
      await register<SettingsSavedPayload>("neuropen://settings-saved", (event) => {
        applySettingsToStore(event.payload);
      });

      await register("tts://start", () => {
        fallbackTtsActiveRef.current = false;
        useAppStore.getState().setIsTtsPlaying(true);
      });

      await register("tts://done", () => {
        fallbackTtsActiveRef.current = false;
        useAppStore.getState().setIsTtsPlaying(false);
      });

      await register("tts://error", () => {
        fallbackTtsActiveRef.current = false;
        useAppStore.getState().setIsTtsPlaying(false);
      });

      await register<{ imageBase64: string }>("neuropen://screenshot-attached", (event) => {
        // Screenshot mode is attachment-first: the preview opens immediately and the
        // user can ask a follow-up question without triggering an LLM call yet.
        setPreviewSession({
          generation: sessionGenerationRef.current,
          type: "screenshot",
          selectedText: "",
          sourceMode: "C",
          instruction: "",
          attachments: [{
            kind: "image",
            name: "screenshot.png",
            mimeType: "image/png",
            base64Data: event.payload.imageBase64 || "",
            source: "screenshot",
          }],
          promptAppendix: "",
          preferredLanguage: "",
          requestId: "",
          preferenceCategoryKey: "",
          preferenceCategoryLabel: "",
          quickActionCommandId: undefined,
          feedbackRating: null,
        });
        setAnimKey((key) => key + 1);
        const currentState = useAppStore.getState();
        currentState.setLlmOutput("");
        currentState.setIsLlmLoading(false);
        currentState.setLlmError("");
      });
    })();

    return () => {
      cancelled = true;
      unlisten.forEach((fn) => fn());
    };
  }, [fallbackTtsActiveRef, sessionGenerationRef, setAnimKey, setPreviewSession]);
}
