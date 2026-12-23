/**
 * Recording Indicator
 *
 * - Floating overlay shown during voice capture
 * - Listens to `stt://start` and `stt://stop` Tauri events
 * - Pulsing red dot animation while recording
 * - Auto-shows/hides the recording-indicator window
 * - Shows the live input level and warns about a silent microphone
 * - Offers Retry/Dismiss after a failed transcription that kept its audio
 * - Sends finish/cancel/retry/dismiss actions to the main window without taking input focus
 */
import { useEffect, useRef, useState } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { currentMonitor, getCurrentWindow } from "@tauri-apps/api/window";
import { PhysicalPosition } from "@tauri-apps/api/dpi";
import { useI18n } from "../i18n";
import { useAppStore, type AppLanguage, type ThemePreference } from "../store/useAppStore";

const AUDIBLE_LEVEL = 0.05;
const SILENCE_WARNING_MS = 3000;
const NOTICE_MS = 6000;

/** Draws through a ref so level events (up to 15 Hz) do not re-render the indicator. */
function LevelMeter({ onSilentChange }: { onSilentChange: (silent: boolean) => void }) {
  const barRef = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    let warning: ReturnType<typeof setTimeout> | undefined = setTimeout(
      () => onSilentChange(true),
      SILENCE_WARNING_MS,
    );

    void listen<{ level: number }>("stt://level", ({ payload }) => {
      const level = Math.min(1, Math.max(0, payload.level));
      if (barRef.current) barRef.current.style.transform = `scaleX(${level})`;
      if (warning !== undefined && level >= AUDIBLE_LEVEL) {
        clearTimeout(warning);
        warning = undefined;
        onSilentChange(false);
      }
    }).then((stop) => {
      if (cancelled) stop(); else unlisten = stop;
    });

    return () => {
      cancelled = true;
      clearTimeout(warning);
      unlisten?.();
    };
  }, [onSilentChange]);

  return (
    <span aria-hidden="true" className="h-1.5 w-8 shrink-0 overflow-hidden rounded-full bg-white/20">
      <span
        ref={barRef}
        className="block h-full w-full origin-left bg-emerald-400 motion-safe:transition-transform"
        style={{ transform: "scaleX(0)" }}
      />
    </span>
  );
}

export default function RecordingIndicator() {
  const [isRecording, setIsRecording] = useState(false);
  const [elapsed, setElapsed] = useState(0);
  const [statusText, setStatusText] = useState("");
  const [animKey, setAnimKey] = useState(0);
  const [controlPending, setControlPending] = useState(false);
  const [silent, setSilent] = useState(false);
  // Reason of a failed transcription that can still be retried.
  const [failure, setFailure] = useState<string | null>(null);
  const failureRef = useRef<string | null>(null);
  const lastFailureRef = useRef<string | null>(null);
  // A forced status: shown over everything else and protected from other messages.
  const [notice, setNotice] = useState<string | null>(null);
  const noticeRef = useRef<string | null>(null);
  const noticeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const statusTextRef = useRef("");
  const isRecordingRef = useRef(false);
  const hideTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const setLanguage = useAppStore((s) => s.setLanguage);
  const setThemePreference = useAppStore((s) => s.setThemePreference);
  const { t } = useI18n();

  // Sync latest values into refs so setTimeout callbacks read current state
  // without stale closures. Assigning refs during render is safe and avoids
  // the overhead of two extra effects.
  statusTextRef.current = statusText;
  isRecordingRef.current = isRecording;

  const clearHideTimer = () => {
    if (hideTimerRef.current) {
      clearTimeout(hideTimerRef.current);
      hideTimerRef.current = null;
    }
  };

  const clearNotice = () => {
    if (noticeTimerRef.current) clearTimeout(noticeTimerRef.current);
    noticeTimerRef.current = null;
    noticeRef.current = null;
    setNotice(null);
  };

  const closeOffer = () => {
    clearNotice();
    setFailure(null);
    failureRef.current = null;
  };

  const showNotice = (message: string) => {
    clearHideTimer();
    clearNotice();
    setNotice(message);
    noticeRef.current = message;
    noticeTimerRef.current = setTimeout(() => {
      clearNotice();
      if (!isRecordingRef.current && failureRef.current === null) void getCurrentWindow().hide();
    }, NOTICE_MS);
  };

  const scheduleHide = (delayMs: number) => {
    clearHideTimer();
    hideTimerRef.current = setTimeout(() => {
      if (!isRecordingRef.current && failureRef.current === null && noticeRef.current === null) {
        setStatusText("");
        statusTextRef.current = "";
        void getCurrentWindow().hide();
      }
    }, delayMs);
  };

  const showAtBottomCenter = async () => {
    const win = getCurrentWindow();
    try {
      const monitor = await currentMonitor();
      const size = await win.outerSize();
      if (monitor) {
        const x = monitor.position.x + Math.floor((monitor.size.width - size.width) / 2);
        const y = monitor.position.y + monitor.size.height - size.height - 36;
        await win.setPosition(new PhysicalPosition(x, y));
      }
    } catch (err) {
      console.warn("[RecordingIndicator] positioning failed:", err);
    }
    await win.show();
  };

  useEffect(() => {
    let cancelled = false;
    const unlisten: Array<() => void> = [];

    (async () => {
      const u1 = await listen("stt://start", async () => {
        clearHideTimer();
        setIsRecording(true);
        isRecordingRef.current = true;
        setControlPending(false);
        setElapsed(0);
        setStatusText("");
        statusTextRef.current = "";
        setSilent(false);
        closeOffer();
        setAnimKey((k) => k + 1);
        await showAtBottomCenter();
      });
      if (cancelled) { u1(); } else { unlisten.push(u1); }

      const u2 = await listen("stt://stop", () => {
        setIsRecording(false);
        isRecordingRef.current = false;
        setControlPending(false);
        setElapsed(0);
        setSilent(false);
        if (!statusTextRef.current) {
          scheduleHide(350);
        }
      });
      if (cancelled) { u2(); } else { unlisten.push(u2); }

      const u3 = await listen<{ language?: AppLanguage; themePreference?: ThemePreference }>(
        "neuropen://settings-saved",
        (event) => {
          if (event.payload.language) {
            setLanguage(event.payload.language);
          }
          if (event.payload.themePreference) {
            setThemePreference(event.payload.themePreference);
          }
        }
      );
      if (cancelled) { u3(); } else { unlisten.push(u3); }

      const u5 = await listen<{ message?: string; force?: boolean }>("neuropen://status", async (event) => {
        const message = (event.payload.message ?? "").trim();
        if (!message) {
          return;
        }
        if (event.payload.force) {
          showNotice(message);
          await showAtBottomCenter();
          return;
        }
        // Ordinary messages replace neither a retry offer nor a forced notice.
        if (failureRef.current !== null || noticeRef.current !== null) {
          return;
        }
        clearHideTimer();
        setStatusText(message);
        statusTextRef.current = message;
        await showAtBottomCenter();
        if (!isRecordingRef.current) {
          scheduleHide(1800);
        }
      });
      if (cancelled) { u5(); } else { unlisten.push(u5); }

      const u6 = await listen<{ message: string; canRetry?: boolean }>("stt://error", async (event) => {
        const reason = event.payload.canRetry ? event.payload.message : null;
        setFailure(reason);
        failureRef.current = reason;
        lastFailureRef.current = reason;
        if (reason === null) return;
        clearHideTimer();
        clearNotice();
        setStatusText("");
        statusTextRef.current = "";
        await showAtBottomCenter();
      });
      if (cancelled) { u6(); } else { unlisten.push(u6); }

      const u7 = await listen("neuropen://recording-retry-rejected", () => {
        if (isRecordingRef.current) return;
        clearHideTimer();
        setFailure(lastFailureRef.current);
        failureRef.current = lastFailureRef.current;
      });
      if (cancelled) { u7(); } else { unlisten.push(u7); }

      const u8 = await listen("stt://retry-expired", async () => {
        if (failureRef.current === null) return;
        closeOffer();
        await getCurrentWindow().hide();
      });
      if (cancelled) { u8(); } else { unlisten.push(u8); }
    })();

    return () => {
      cancelled = true;
      clearHideTimer();
      clearNotice();
      unlisten.forEach((fn) => fn());
    };
  }, [setLanguage, setThemePreference]);

  // Elapsed timer
  useEffect(() => {
    if (!isRecording) return;
    const interval = setInterval(() => {
      setElapsed((prev) => prev + 1);
    }, 1000);
    return () => clearInterval(interval);
  }, [isRecording]);

  const formatTime = (seconds: number) => {
    const m = Math.floor(seconds / 60);
    const s = seconds % 60;
    return `${m}:${s.toString().padStart(2, "0")}`;
  };

  const sendRecordingAction = async (action: "finish" | "cancel" | "retry" | "dismiss") => {
    setControlPending(true);
    // A retry has no start event: show processing until its result arrives.
    if (action === "retry") {
      closeOffer();
      setStatusText("");
      statusTextRef.current = "";
    }
    try {
      // Only the main window owns the capture and its original input target.
      await emit(`neuropen://recording-${action}`);
      // Dismissing produces no backend event, so close the offer here.
      if (action === "dismiss") {
        closeOffer();
        await getCurrentWindow().hide();
      }
    } catch (error) {
      setStatusText(String(error));
    } finally {
      setControlPending(false);
    }
  };

  const message = notice ?? (failure !== null
    ? t("status.sttError", { reason: failure })
    : isRecording && silent
      ? t("recording.noSound")
      : statusText || (isRecording ? t("recording.recording") : t("recording.processing")));

  const actionButton = (action: "finish" | "cancel" | "retry" | "dismiss") => (
    <button
      type="button"
      disabled={controlPending}
      onClick={() => void sendRecordingAction(action)}
      className="shrink-0 rounded-full px-2 py-1 text-xs hover:bg-white/20 focus-visible:outline focus-visible:outline-2 disabled:opacity-50"
      aria-label={t(`recording.${action}`)}
    >
      {t(`recording.${action}`)}
    </button>
  );

  return (
    <div className="flex items-center justify-center w-full h-full bg-transparent">
      <div key={animKey} className="flex max-w-[400px] items-center gap-2 rounded-full bg-black/80 px-4 py-2 text-sm text-white shadow-lg backdrop-blur-sm animate-scaleUp dark:bg-zinc-950/90 dark:text-zinc-100">
        <span
          className={`w-2.5 h-2.5 rounded-full shrink-0 ${isRecording
            ? "bg-red-500 animate-pulse"
            : "bg-gray-400 dark:bg-zinc-500"
            }`}
        />
        <span role="status" title={message} className="line-clamp-2 min-w-0 break-words text-xs leading-tight">
          {message}
        </span>
        {isRecording && (
          <>
            <LevelMeter onSilentChange={setSilent} />
            <span className="ml-1 shrink-0 text-xs text-white/60 dark:text-zinc-500">
              {formatTime(elapsed)}
            </span>
            {actionButton("finish")}
            {actionButton("cancel")}
          </>
        )}
        {!isRecording && failure !== null && (
          <>
            {actionButton("retry")}
            {actionButton("dismiss")}
          </>
        )}
      </div>
    </div>
  );
}
