import { useState, useRef, useCallback, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalSize, PhysicalPosition } from "@tauri-apps/api/dpi";
import { useI18n } from "../i18n";
import { mainWindowService } from "../services/mainWindowService";
import { reloadSpeechCorrections, useAppStore, type QuickActionCommand } from "../store/useAppStore";
import {
  buildOtherPreferenceCategory,
  buildQuickActionPreferenceCategory,
  composePromptOverride,
  generatePreferenceRequestId,
} from "../utils/preferenceLearning";
import { resolveAppProfile } from "../utils/appText";
import {
  mergeLanguageVariantPreferences,
  resolveLanguageVariantPromptInstructionForText,
} from "../utils/languageVariants";
import { PREVIEW_DEFAULT_SIZE } from "../utils/previewLayout";
import { emitPreviewSession, showPreviewWindow } from "../utils/previewWindow";
import {
  buildAttachmentInstruction,
  resolveRetainedDocumentInstruction,
  type PreviewAttachment,
} from "../utils/previewAttachments";
import { applySettingsToStore, type SettingsSavedPayload } from "../utils/settingsSync";
import { clampToMonitorBounds } from "../utils/windowBounds";
import { addCorrectedTerm, isCorrectableSelection, upsertReplacementRule } from "../utils/replacementRules";
import { replaceSelection } from "../utils/replaceSelection";

const ICON_SIZE = { width: 40, height: 40 };
const EXPANDED_SIZE = { width: 220, height: 260 };

function toPreviewAttachmentFromCommand(
  attachment: NonNullable<QuickActionCommand["attachments"]>[number],
): PreviewAttachment {
  if (attachment.kind === "image") {
    return {
      ...attachment,
      source: "file",
    };
  }
  return {
    ...attachment,
    source: "file",
  };
}

export default function QuickActionIcon() {
  const quickActionCommands = useAppStore((s) => s.quickActionCommands);
  const visibleQuickActionCommands = quickActionCommands.filter(
    (command) => command.action !== "documentUpload" || (command.attachments?.length ?? 0) > 0,
  );
  const { t } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const [iconVisible, setIconVisible] = useState(true);
  const [animKey, setAnimKey] = useState(0);
  const [customInput, setCustomInput] = useState("");
  const [isInputFocused, setIsInputFocused] = useState(false);
  // Selection offered for "Always write as", and the correction being typed for it.
  const [correctable, setCorrectable] = useState("");
  const [correction, setCorrection] = useState<{ wrong: string; sessionId?: number; seen: string; to: string } | null>(null);
  const collapseTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const fadeRaf = useRef<number | null>(null);
  const dragLockUntil = useRef(0);
  const stableSelectionRef = useRef("");
  const stableFocusSessionIdRef = useRef<number | undefined>(undefined);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const setWindowFocusable = useCallback(async (focusable: boolean, focus = false) => {
    const win = getCurrentWindow();
    await win.setFocusable(focusable).catch(() => { });
    if (focusable && focus) {
      await win.setFocus().catch(() => { });
    }
  }, []);
  const setQaInteracting = useCallback(async (active: boolean) => {
    await emit("neuropen://qa-interacting", { active });
  }, []);
  const pinSelectionAnchor = useCallback((cooldownMs = 1800) => {
    void emit("neuropen://qa-pin-selection-anchor", { cooldownMs });
  }, []);

  useEffect(() => {
    let unlistenSelection: (() => void) | null = null;
    let unlistenQaShow: (() => void) | null = null;
    let unlistenSettings: (() => void) | null = null;
    void (async () => {
      unlistenSelection = await listen<{ text: string; sessionId?: number }>(
        "neuropen://stable-selection",
        (event) => {
          stableSelectionRef.current = event.payload.text ?? "";
          stableFocusSessionIdRef.current = event.payload.sessionId;
          setCorrectable(isCorrectableSelection(stableSelectionRef.current) ? stableSelectionRef.current.trim() : "");
        }
      );
      unlistenQaShow = await listen("neuropen://qa-show", () => {
        if (fadeRaf.current !== null) {
          cancelAnimationFrame(fadeRaf.current);
        }
        setIconVisible(false);
        setCorrection(null);
        setAnimKey((k) => k + 1);
        fadeRaf.current = requestAnimationFrame(() => {
          setIconVisible(true);
          fadeRaf.current = null;
        });
      });
      // Quick Action resolves app-profile prompt appendix at invoke time, so its
      // local store must receive profile changes immediately after Apply.
      unlistenSettings = await listen<SettingsSavedPayload>("neuropen://settings-saved", (event) => {
        applySettingsToStore(event.payload);
      });
    })();
    return () => {
      if (collapseTimer.current) {
        clearTimeout(collapseTimer.current);
      }
      if (fadeRaf.current !== null) {
        cancelAnimationFrame(fadeRaf.current);
      }
      unlistenSelection?.();
      unlistenQaShow?.();
      unlistenSettings?.();
      void setWindowFocusable(false);
      void setQaInteracting(false);
    };
  }, [setQaInteracting, setWindowFocusable]);

  useEffect(() => {
    void setWindowFocusable(false);
  }, [setWindowFocusable]);

  const clearCollapseTimer = useCallback(() => {
    if (collapseTimer.current) {
      clearTimeout(collapseTimer.current);
      collapseTimer.current = null;
    }
  }, []);

  const expand = useCallback(() => {
    clearCollapseTimer();
    if (!expanded) {
      setExpanded(true);
      void setQaInteracting(true);
      void (async () => {
        try {
          const win = getCurrentWindow();
          await win.setSize(new LogicalSize(EXPANDED_SIZE.width, EXPANDED_SIZE.height));
          const pos = await win.outerPosition();
          const clamped = await clampToMonitorBounds(pos.x, pos.y, EXPANDED_SIZE.width, EXPANDED_SIZE.height);
          await win.setPosition(new PhysicalPosition(clamped.x, clamped.y));
        } catch {
          // noop
        }
      })();
    }
  }, [expanded]);

  /** `returnFocusTo` hands the keyboard back to the window this surface took it from. */
  const collapse = useCallback(async (returnFocusTo?: number) => {
    setExpanded(false);
    setCustomInput("");
    setCorrection(null);
    setIsInputFocused(false);
    await setWindowFocusable(false);
    if (returnFocusTo) {
      await mainWindowService.restoreFocus(returnFocusTo).catch(() => false);
    }
    await setQaInteracting(false);
    await getCurrentWindow()
      .setSize(new LogicalSize(ICON_SIZE.width, ICON_SIZE.height))
      .catch(() => { });
  }, [setQaInteracting, setWindowFocusable]);

  const scheduleCollapse = useCallback(function scheduleCollapse(force = false) {
    const remainingDragLockMs = dragLockUntil.current - Date.now();
    clearCollapseTimer();
    // Window dragging can fire mouseleave before the native drag loop ends. Retry
    // after the lock expires so qa-interacting does not stay stuck at true.
    if (remainingDragLockMs > 0) {
      collapseTimer.current = setTimeout(() => {
        collapseTimer.current = null;
        scheduleCollapse(force);
      }, remainingDragLockMs + 16);
      return;
    }
    collapseTimer.current = setTimeout(() => {
      collapseTimer.current = null;
      if (Date.now() < dragLockUntil.current) {
        scheduleCollapse(force);
        return;
      }
      if (panelRef.current?.matches(":hover")) {
        void setQaInteracting(true);
        return;
      }
      if (isInputFocused && !force) {
        return;
      }
      void collapse();
    }, 180);
  }, [clearCollapseTimer, collapse, isInputFocused, setQaInteracting]);

  useEffect(() => {
    if (!expanded) {
      return;
    }
    const postExpandHoverCheck = setTimeout(() => {
      // A fast pointer sweep can expand the panel without ever delivering a
      // follow-up leave event on the mounted panel. Collapse it if nothing hovers it.
      if (!panelRef.current?.matches(":hover")) {
        scheduleCollapse();
      }
    }, 32);
    return () => clearTimeout(postExpandHoverCheck);
  }, [expanded, scheduleCollapse]);

  const resolveSelectedText = async () => {
    let selectedText = stableSelectionRef.current.trim();
    try {
      if (!selectedText) {
        const sel = await invoke<{ has_selection: boolean; text: string | null }>("get_selection");
        if (sel.has_selection && sel.text) {
          selectedText = sel.text;
        }
      }
    } catch (err) {
      console.error("[QuickAction] Failed to safely get selection:", err);
    }
    return selectedText;
  };

  const showPreviewAndCallLlm = async (
    instruction: string,
    command?: QuickActionCommand,
    pointer?: { x: number; y: number },
    retainedAttachments: PreviewAttachment[] = [],
  ) => {
    const currentState = useAppStore.getState();
    const llmOutputMode = "PreviewStream";
    const selectedText = await resolveSelectedText();

    if (!selectedText) {
      await setQaInteracting(false);
      return;
    }

    await emit("neuropen://qa-suppress-current-selection", { cooldownMs: 1600 });
    await mainWindowService.clearConversation().catch((err) => {
      console.warn("[QuickAction] clear_conversation failed before LLM call:", err);
    });
    const attachments = retainedAttachments;
    const imageAttachments = attachments.filter((attachment) => attachment.kind === "image");
    const instructionToSend = buildAttachmentInstruction(instruction, selectedText, attachments);
    const category = command
      ? buildQuickActionPreferenceCategory(command)
      : buildOtherPreferenceCategory(t("history.preferenceOther"));
    const requestId = generatePreferenceRequestId();
    let b1LanguagePreferences = currentState.preferredLanguage;
    let b1PreferredLanguage = resolveLanguageVariantPromptInstructionForText(
      `${selectedText}\n${instructionToSend}`,
      b1LanguagePreferences,
      currentState.customLanguageVariants
    );
    let promptAppendix = "";
    if (currentState.contextAwareTone) {
      try {
        const windowTitle = await invoke<string>("get_foreground_window_title");
        const profileB1 = resolveAppProfile(windowTitle, currentState.appProfiles, "B1");
        if (profileB1) {
          b1LanguagePreferences = mergeLanguageVariantPreferences(
            currentState.preferredLanguage,
            profileB1.preferredLanguage,
            currentState.customLanguageVariants
          );
          b1PreferredLanguage = resolveLanguageVariantPromptInstructionForText(
            `${selectedText}\n${instructionToSend}`,
            b1LanguagePreferences,
            currentState.customLanguageVariants
          );
          promptAppendix = profileB1.promptAppendix || "";
        }
      } catch {
        // ignore — profile resolution is best-effort
      }
    }
    const focusSessionId = stableFocusSessionIdRef.current;
    if (focusSessionId) {
      await mainWindowService.bindFocusSession(requestId, focusSessionId);
    }
    await emit("neuropen://llm-session-context", {
      mode: "B1",
      selectedText,
      instruction,
      requestId,
      sessionId: focusSessionId,
      preferenceCategoryKey: category.key,
      preferenceCategoryLabel: category.label,
      quickActionCommandId: category.quickActionCommandId,
    });
    const qaWindow = getCurrentWindow();
    const [qaPos, qaSize, scaleFactor] = await Promise.all([
      qaWindow.outerPosition(),
      qaWindow.outerSize(),
      qaWindow.scaleFactor(),
    ]);
    await setWindowFocusable(false);
    await setQaInteracting(false);
    await qaWindow.hide();
    setExpanded(false);

    // Selection-based flows always use the preview workflow; the global
    // LLM output mode only applies to direct voice input and wake-word mode.
    await emitPreviewSession({
      sessionType: "text",
      sourceMode: "B1",
      selectedText,
      instruction,
      promptAppendix,
      preferredLanguage: b1PreferredLanguage,
      requestId,
      preferenceCategoryKey: category.key,
      preferenceCategoryLabel: category.label,
      quickActionCommandId: category.quickActionCommandId,
      attachments,
    });
    const previewX = pointer
      ? Math.round(qaPos.x + pointer.x * scaleFactor - 12)
      : qaPos.x;
    const previewY = pointer
      ? Math.round(qaPos.y + pointer.y * scaleFactor + 12)
      : qaPos.y + qaSize.height + 4;
    await showPreviewWindow({
      focusable: false,
      size: PREVIEW_DEFAULT_SIZE,
      position: {
        x: previewX,
        y: previewY,
      },
    });
    const learnedSummary =
      currentState.preferenceLearningEnabled
        ? await mainWindowService.preferenceGetSummary(category.key).catch(() => null)
        : null;
    const b1PromptOverride = composePromptOverride(
      currentState.modeBPrompt,
      promptAppendix,
      learnedSummary ?? "",
    );

    try {
      if (imageAttachments.length > 0) {
        await mainWindowService.callLlmWithImages({
          instruction: instructionToSend,
          images: imageAttachments.map((attachment) => ({
            imageBase64: attachment.base64Data,
            imageMimeType: attachment.mimeType,
          })),
          outputMode: llmOutputMode,
          provider: currentState.llmProvider,
          model: currentState.llmModel,
          preferredLanguage: b1PreferredLanguage,
          promptMode: "B",
          promptOverride: b1PromptOverride,
          streamOutput: currentState.modeBStreamOutput,
          requestId,
        });
      } else {
        await mainWindowService.callLlm({
          selectedText,
          instruction: instructionToSend,
          outputMode: llmOutputMode,
          provider: currentState.llmProvider,
          model: currentState.llmModel,
          preferredLanguage: b1PreferredLanguage,
          promptMode: "B",
          promptOverride: b1PromptOverride,
          streamOutput: currentState.modeBStreamOutput,
          requestId,
        });
      }
    } catch (err) {
      console.error("[QuickAction] call_llm failed:", err);
      useAppStore.getState().setLlmError(String(err));
    } finally {
      // Fallback in case llm://done event is missed.
      useAppStore.getState().setIsLlmLoading(false);
    }
  };

  const invokeCommand = async (
    command: QuickActionCommand,
    pointer?: { x: number; y: number }
  ) => {
    const retainedAttachments = (command.attachments ?? []).map(toPreviewAttachmentFromCommand);
    if (retainedAttachments.length > 0) {
      await showPreviewAndCallLlm(
        resolveRetainedDocumentInstruction(command.instruction),
        command,
        pointer,
        retainedAttachments,
      );
      return;
    }
    await showPreviewAndCallLlm(command.instruction, command, pointer);
  };

  const invokeCustom = async (pointer?: { x: number; y: number }) => {
    const instruction = customInput.trim();
    if (!instruction) return;
    await showPreviewAndCallLlm(instruction, undefined, pointer);
  };

  const startCorrection = async () => {
    // Capture the target now: later selection events must not move it.
    const wrong = correctable;
    const sessionId = stableFocusSessionIdRef.current;
    pinSelectionAnchor();
    // Read before this window takes focus, while UI Automation still sees the target.
    const seen = (await mainWindowService.getSelection().catch(() => null))?.text?.trim() ?? "";
    setCorrection({ wrong, sessionId, seen, to: "" });
    await setWindowFocusable(true, true);
  };

  const confirmCorrection = async () => {
    if (!correction) return;
    const { wrong, sessionId, seen, to } = correction;
    const correct = to.trim();
    if (!correct || correct === wrong) return;
    // Close the form first, so a second Enter cannot paste twice.
    setCorrection(null);
    setIsInputFocused(false);
    reloadSpeechCorrections();
    const state = useAppStore.getState();
    const replacementRules = upsertReplacementRule(state.replacementRules, { from: wrong, to: correct });
    const vocabularyTerms = addCorrectedTerm(state.vocabularyTerms, correct);
    state.setReplacementRules(replacementRules);
    if (vocabularyTerms !== state.vocabularyTerms) state.setVocabularyTerms(vocabularyTerms);
    await emit("neuropen://settings-saved", { replacementRules, vocabularyTerms });

    await emit("neuropen://qa-suppress-current-selection", { cooldownMs: 1600 });
    await setWindowFocusable(false);
    const replaced = await replaceSelection(sessionId, wrong, correct, seen);
    setExpanded(false);
    await setQaInteracting(false);
    const qaWindow = getCurrentWindow();
    await qaWindow.hide();
    await qaWindow.setSize(new LogicalSize(ICON_SIZE.width, ICON_SIZE.height)).catch(() => { });
    await emit("neuropen://status", {
      message: t(replaced ? "quickAction.ruleSaved" : "quickAction.ruleSavedNotReplaced"),
      force: true,
    });
  };

  const handleStartDrag = async () => {
    dragLockUntil.current = Date.now() + 1500;
    try {
      await getCurrentWindow().startDragging();
    } finally {
      dragLockUntil.current = Date.now() + 180;
    }
  };

  if (!expanded) {
    return (
      <div
        key={animKey}
        className={`flex items-center justify-center w-[36px] h-[36px] cursor-pointer transition-all duration-200 ease-out animate-scaleUp ${iconVisible ? "opacity-100 scale-100" : "opacity-0 scale-95"
          }`}
        onMouseEnter={expand}
        onClick={expand}
      >
        <img
          src="/brand-icon.svg"
          alt=""
          aria-hidden="true"
          className="h-[34px] w-[34px] rounded-[9px] shadow-[0_10px_24px_rgba(0,0,0,0.18)] select-none"
          draggable={false}
        />
      </div>
    );
  }

  return (
    <div
      ref={panelRef}
      className="flex h-screen flex-col gap-2 overflow-hidden rounded-2xl border border-zinc-200/60 bg-white p-2.5 text-sm shadow-[0_22px_50px_rgba(0,0,0,0.18)] animate-scaleUp backdrop-blur-xl dark:border-zinc-700 dark:bg-zinc-950/92 dark:text-zinc-100"
      onMouseEnter={() => {
        clearCollapseTimer();
        void setQaInteracting(true);
      }}
      onMouseLeave={() => {
        void setQaInteracting(true);
        scheduleCollapse();
      }}
    >
      <div
        className="cursor-move select-none px-1 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-zinc-400 dark:text-zinc-500"
        onMouseDown={(e) => {
          if ((e.target as HTMLElement).closest("button,input,textarea")) return;
          void handleStartDrag();
        }}
      >
        {t("quickAction.title")}
      </div>
      {correction ? (
        <form
          className="flex flex-col gap-2 px-1"
          onSubmit={(e) => {
            e.preventDefault();
            void confirmCorrection();
          }}
        >
          <label className="flex flex-col gap-1 text-xs">
            <span className="break-words">{t("quickAction.alwaysWriteLabel", { wrong: correction.wrong })}</span>
            <input
              autoFocus
              className="px-2.5 py-1.5 text-xs input-field dark:bg-zinc-900/90"
              value={correction.to}
              onChange={(e) => setCorrection({ ...correction, to: e.target.value })}
              onMouseDown={() => {
                void setWindowFocusable(true, true);
              }}
              onFocus={() => {
                setIsInputFocused(true);
                void setQaInteracting(true);
              }}
              onBlur={(e) => {
                setIsInputFocused(false);
                if (panelRef.current?.contains(e.relatedTarget)) return;
                if (!panelRef.current?.matches(":hover")) {
                  scheduleCollapse(true);
                }
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape") void collapse(correction.sessionId);
              }}
            />
          </label>
          <button
            type="submit"
            className="btn-primary px-2.5 py-1.5 text-xs"
            disabled={!correction.to.trim() || correction.to.trim() === correction.wrong}
          >
            {t("quickAction.alwaysWriteConfirm")}
          </button>
        </form>
      ) : (<>
      {correctable && (
        <button
          className="rounded-xl border border-zinc-200/60 bg-white/80 px-3 py-1.5 text-left hover:bg-zinc-100 dark:border-zinc-700 dark:bg-zinc-900/80 dark:hover:bg-zinc-800"
          onClick={() => void startCorrection()}
        >
          {t("quickAction.alwaysWrite")}
        </button>
      )}
      {visibleQuickActionCommands.length === 0 ? (
        <p className="px-2 py-1 text-xs text-slate-400 dark:text-zinc-500">{t("quickAction.empty")}</p>
      ) : (
        <div className="min-h-0 max-h-[170px] overflow-y-auto space-y-1">
          {visibleQuickActionCommands.map((command) => {
            const retainedAttachmentCount = command.attachments?.length ?? 0;
            const hasRetainedAttachments = retainedAttachmentCount > 0;
            return (
              <button
                key={command.id}
                className="flex w-full items-center gap-2 rounded-xl border border-zinc-200/60 bg-white/80 px-3 py-1.5 text-left transition-colors hover:bg-zinc-100 hover:text-zinc-900 dark:border-zinc-700 dark:bg-zinc-900/80 dark:hover:bg-zinc-800 dark:hover:text-zinc-100"
                onMouseDown={() => pinSelectionAnchor()}
                onClick={(e) =>
                  invokeCommand(command, { x: e.clientX, y: e.clientY })
                }
              >
                {hasRetainedAttachments && (
                  <svg
                    xmlns="http://www.w3.org/2000/svg"
                    width="12"
                    height="12"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                    className="shrink-0 text-zinc-500 dark:text-zinc-300"
                  >
                    <path d="M21.44 11.05 12.25 20.24a6 6 0 0 1-8.49-8.49l9.2-9.19a4 4 0 0 1 5.65 5.66l-9.2 9.19a2 2 0 0 1-2.82-2.83l8.48-8.48" />
                  </svg>
                )}
                <span className="min-w-0 flex-1 truncate">{command.label}</span>
                {hasRetainedAttachments && (
                  <span className="shrink-0 rounded-full bg-zinc-200 px-1.5 text-[10px] leading-4 text-zinc-600 dark:bg-zinc-700 dark:text-zinc-200">
                    {retainedAttachmentCount}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}
      <div className="mt-1 flex items-center gap-1.5 border-t border-slate-100 pt-2 dark:border-zinc-800">
        <input
          className="flex-1 bg-white/90 px-2.5 py-1.5 text-xs input-field dark:bg-zinc-900/90"
          placeholder={t("quickAction.customPlaceholder")}
          value={customInput}
          onChange={(e) => setCustomInput(e.target.value)}
          onMouseDown={() => {
            void setWindowFocusable(true, true);
          }}
          onFocus={() => {
            setIsInputFocused(true);
            void setQaInteracting(true);
          }}
          onBlur={() => {
            setIsInputFocused(false);
            void setWindowFocusable(false);
            if (!panelRef.current?.matches(":hover")) {
              scheduleCollapse(true);
            }
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") invokeCustom();
          }}
        />
        <button
          className="btn-primary px-2.5 py-1.5 text-xs"
          disabled={!customInput.trim()}
          onMouseDown={() => pinSelectionAnchor()}
          onClick={(e) => invokeCustom({ x: e.clientX, y: e.clientY })}
        >
          →
        </button>
      </div>
      </>)}
    </div>
  );
}
