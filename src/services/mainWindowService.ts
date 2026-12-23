import { invoke } from "@tauri-apps/api/core";
import type { LlmProvider } from "../store/useAppStore";
import type {
  PreferenceFeedbackRating,
  PreferenceSummaryView,
} from "../utils/preferenceLearning";

export interface RegisteredHotkeys {
  triggerHotkey: string;
  triggerPersisted: boolean;
  screenshotHotkey: string;
  screenshotPersisted: boolean;
  dialogHotkey: string;
  dialogPersisted: boolean;
}

export interface SelectionState {
  has_selection: boolean;
  text?: string | null;
}

export interface ScreenshotRegion {
  [key: string]: unknown;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface ScreenshotResponse {
  base64Png?: string;
  base64_png?: string;
}

export interface RouteTranscriptResult {
  mode: string;
  transcript: string;
  selected_text: string | null;
  incognito: boolean;
}

export interface LlmCallPayload {
  [key: string]: unknown;
  selectedText: string;
  instruction: string;
  outputMode: "DirectInject" | "PreviewStream";
  provider: string;
  model: string;
  preferredLanguage: string;
  promptMode: "A" | "B" | "C";
  promptOverride: string;
  streamOutput: boolean;
  requestId?: string;
  /** Visible text of the target window, sent with this one request only. */
  screenContext?: string;
}

export interface LlmTextCallPayload {
  [key: string]: unknown;
  selectedText: string;
  instruction: string;
  provider: string;
  model: string;
  preferredLanguage: string;
  promptMode: "A" | "B" | "C";
  promptOverride: string;
}

export interface HistorySavePayload {
  [key: string]: unknown;
  mode: string;
  inputText: string;
  instruction: string;
  output: string;
  provider: string;
  model: string;
  requestId?: string;
  preferenceCategoryKey?: string;
  preferenceCategoryLabel?: string;
  quickActionCommandId?: string;
}

export interface LoadedAttachmentImage {
  kind: "image";
  name: string;
  mimeType: string;
  base64Data: string;
  mime_type?: string;
  base64_data?: string;
}

export interface LoadedAttachmentText {
  kind: "text";
  name: string;
  mimeType: string;
  textContent: string;
  truncated: boolean;
  mime_type?: string;
  text_content?: string;
}

export type LoadedAttachment = LoadedAttachmentImage | LoadedAttachmentText;

export interface PickAttachmentsResult {
  attachments: LoadedAttachment[];
  skippedCount: number;
}

export interface LlmImageAttachmentPayload {
  imageBase64: string;
  imageMimeType: string;
}

export interface LlmImagesCallPayload {
  [key: string]: unknown;
  instruction: string;
  images: LlmImageAttachmentPayload[];
  outputMode: "DirectInject" | "PreviewStream";
  provider: string;
  model: string;
  preferredLanguage: string;
  promptMode: string;
  promptOverride: string;
  streamOutput: boolean;
  requestId?: string;
}

export interface PreferenceRatePayload {
  [key: string]: unknown;
  historyId?: string;
  requestId: string;
  rating: PreferenceFeedbackRating;
  mode: string;
  inputText: string;
  instruction: string;
  output: string;
  outputProvider?: string;
  outputModel?: string;
  categoryKey: string;
  categoryLabel: string;
  quickActionCommandId?: string;
  analysisProvider: string;
  analysisModel: string;
  appLanguage?: string;
}

export const mainWindowService = {
  getRegisteredHotkeys: () => invoke<RegisteredHotkeys>("get_registered_hotkeys"),
  changeHotkey: (hotkeyStr: string) => invoke<void>("change_hotkey", { hotkeyStr }),
  changeScreenshotHotkey: (hotkeyStr: string) => invoke<void>("change_screenshot_hotkey", { hotkeyStr }),
  changeDialogHotkey: (hotkeyStr: string) => invoke<void>("change_dialog_hotkey", { hotkeyStr }),
  setRuntimeSttConfig: (engine: string, modelPath: string, sttLanguage: string, vocabulary: string[]) =>
    invoke<void>("set_runtime_stt_config", { engine, modelPath, sttLanguage, vocabulary }),
  setAudioDevice: (name: string) => invoke<void>("set_audio_device", { name }),
  stopRecording: (engine: string, modelPath: string, sttLanguage: string) =>
    invoke<void>("stop_recording", { engine, modelPath, sttLanguage }),
  lockWindow: () => invoke<{ hwnd: number; sessionId: number }>("lock_window"),
  hasSttApiKey: () => invoke<boolean>("has_stt_api_key"),
  startRecording: () => invoke<void>("start_recording"),
  cancelRecording: () => invoke<void>("cancel_recording"),
  retryTranscription: () => invoke<void>("retry_transcription"),
  discardFailedRecording: () => invoke<void>("discard_failed_recording"),
  clearConversation: () => invoke<void>("clear_conversation"),
  cancelLlmRequest: (requestId: string) =>
    invoke<boolean>("cancel_llm_request", { requestId }),
  getSelection: () => invoke<SelectionState>("get_selection"),
  hasLlmApiKey: (provider: LlmProvider) => invoke<boolean>("has_api_key", { provider }),
  takeScreenshotRegion: (region: ScreenshotRegion) =>
    invoke<ScreenshotResponse>("take_screenshot_region", region),
  routeTranscript: (transcript: string, selectedText: string | null, wakeWord: string, incognito: boolean) =>
    invoke<RouteTranscriptResult>("route_transcript", {
      transcript,
      selectedText,
      wakeWord,
      incognito,
    }),
  getForegroundWindowTitle: () => invoke<string>("get_foreground_window_title"),
  loadAttachmentsFromPaths: (paths: string[]) =>
    invoke<PickAttachmentsResult>("load_attachments_from_paths", { paths }),
  pickAttachments: () => invoke<PickAttachmentsResult>("pick_attachments"),
  callLlm: (payload: LlmCallPayload) => invoke<void>("call_llm", payload),
  callLlmWithImages: (payload: LlmImagesCallPayload) =>
    invoke<void>("call_llm_with_images", payload),
  callLlmText: (payload: LlmTextCallPayload) => invoke<string>("call_llm_text", payload),
  primeScreenContext: (sessionId: number) =>
    invoke<void>("prime_screen_context", { sessionId }),
  getScreenContext: (requestId: string) =>
    invoke<string>("get_screen_context", { requestId }),
  bindFocusSession: (requestId: string, sessionId?: number, sourceRequestId?: string) =>
    invoke<void>("bind_focus_session", { requestId, sessionId, sourceRequestId }),
  hasFocusSession: (requestId: string) =>
    invoke<boolean>("has_focus_session", { requestId }),
  verifyFocus: (sessionId?: number, requestId?: string) =>
    invoke<boolean>("verify_focus", { sessionId, requestId }),
  restoreFocus: (sessionId?: number, requestId?: string) =>
    invoke<boolean>("restore_focus", { sessionId, requestId }),
  restoreClipboard: (sessionId?: number, requestId?: string) =>
    invoke<void>("restore_clipboard", { sessionId, requestId }),
  injectText: (text: string, recordForUndo: boolean, sessionId?: number, requestId?: string) =>
    invoke<void>("inject_text", {
      text,
      recordForUndo,
      sessionId,
      requestId,
    }),
  historySave: (payload: HistorySavePayload) => invoke<void>("history_save", payload),
  preferenceRateResult: (payload: PreferenceRatePayload) =>
    invoke<void>("preference_rate_result", { payload }),
  preferenceListSummaries: () =>
    invoke<PreferenceSummaryView[]>("preference_list_summaries"),
  preferenceGetSummary: (categoryKey: string) =>
    invoke<string | null>("preference_get_summary", { categoryKey }),
  preferenceClearSummary: (categoryKey: string) =>
    invoke<boolean>("preference_clear_summary", { categoryKey }),
  preferenceClearAll: () => invoke<void>("preference_clear_all"),
};
