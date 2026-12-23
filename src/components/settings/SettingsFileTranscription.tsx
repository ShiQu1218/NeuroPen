import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import type { useI18n } from "../../i18n";
import { useAppStore } from "../../store/useAppStore";

type ErrorCode =
  | "busy"
  | "engineChanged"
  | "noEngine"
  | "missingKey"
  | "missingModel"
  | "unsupported"
  | "noAudio"
  | "decode"
  | "engine"
  | "save"
  | "settingsChanged"
  | "noMediaFoundation";

interface JobError {
  code: ErrorCode;
  detail: string;
}

interface Snapshot {
  status: "idle" | "running" | "done" | "cancelled" | "failed";
  fileName: string;
  processedSeconds: number;
  totalSeconds: number;
  text: string;
  error: JobError | null;
}

const IDLE: Snapshot = {
  status: "idle",
  fileName: "",
  processedSeconds: 0,
  totalSeconds: 0,
  text: "",
  error: null,
};

const clock = (seconds: number) => new Date(seconds * 1000).toISOString().slice(11, 19);

export default function SettingsFileTranscription({ t }: { t: ReturnType<typeof useI18n>["t"] }) {
  const cloud = useAppStore((state) => state.sttEngine === "openAi");
  const [job, setJob] = useState<Snapshot>(IDLE);
  const [error, setError] = useState<JobError | null>(null);
  const [notice, setNotice] = useState<"" | "copied" | "saved">("");
  const [picking, setPicking] = useState(false);
  const [cancelling, setCancelling] = useState(false);

  // The job lives in the backend; this component only mirrors it, so it can be remounted anytime.
  useEffect(() => {
    let active = true;
    let received = false;
    const unlisten = listen<Snapshot>("file-transcription://changed", (event) => {
      received = true;
      setJob(event.payload);
    });
    void unlisten
      .then(() => invoke<Snapshot>("get_file_transcription"))
      .then((snapshot) => {
        if (active && !received) setJob(snapshot);
      });
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, []);

  const attempt = async (action: () => Promise<void>) => {
    setError(null);
    setNotice("");
    try {
      await action();
    } catch (cause) {
      setError(
        typeof cause === "object" && cause !== null && "code" in cause
          ? (cause as JobError)
          : { code: "engine", detail: String(cause) },
      );
    }
  };

  const choose = () =>
    attempt(async () => {
      setPicking(true);
      setCancelling(false);
      try {
        await invoke("start_file_transcription", { allowCloud: cloud });
      } finally {
        setPicking(false);
      }
    });

  const save = (format: "txt" | "srt") =>
    attempt(async () => {
      if (await invoke<boolean>("save_file_transcript", { format })) setNotice("saved");
    });

  const running = job.status === "running";
  const percent =
    job.totalSeconds > 0 ? Math.round((job.processedSeconds / job.totalSeconds) * 100) : undefined;
  const shownError = error ?? job.error;

  return (
    <section className="settings-card space-y-3" aria-labelledby="file-stt-title">
      <div>
        <h3 id="file-stt-title" className="font-medium">{t("settings.fileStt.title")}</h3>
        <p className="mt-1 text-xs text-zinc-500">{t("settings.fileStt.hint")}</p>
        <p id="file-stt-privacy" className={`mt-1 text-xs ${cloud ? "text-amber-700" : "text-zinc-500"}`}>
          {t(cloud ? "settings.fileStt.cloudNotice" : "settings.fileStt.localNotice")}
        </p>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          className="btn-primary px-3 py-1.5 text-xs disabled:opacity-40"
          onClick={() => void choose()}
          disabled={running || picking}
          aria-describedby="file-stt-privacy"
        >
          {t("settings.fileStt.choose")}
        </button>
        {running && (
          <button
            type="button"
            className="btn-secondary px-3 py-1.5 text-xs disabled:opacity-40"
            disabled={cancelling}
            onClick={() => {
              setCancelling(true);
              void attempt(() => invoke("cancel_file_transcription"));
            }}
          >
            {t("settings.cancel")}
          </button>
        )}
      </div>

      <p role="status" className="text-xs text-zinc-600">
        {job.status !== "idle" && `${job.fileName}: ${t(`settings.fileStt.status.${job.status}`)}`}
        {job.status === "done" && !job.text && ` ${t("settings.fileStt.empty")}`}
      </p>

      {running && (
        <div className="space-y-1">
          <div
            role="progressbar"
            aria-label={t("settings.fileStt.progress")}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent}
            className="h-1.5 w-full overflow-hidden rounded bg-zinc-200"
          >
            <div
              className={`h-full bg-blue-500 transition-all ${percent === undefined ? "animate-pulse" : ""}`}
              style={{ width: `${percent ?? 100}%` }}
            />
          </div>
          <p className="text-[11px] text-zinc-500">
            {clock(job.processedSeconds)}
            {job.totalSeconds > 0 && ` / ${clock(job.totalSeconds)}`}
          </p>
        </div>
      )}

      {shownError && (
        <p role="alert" className="text-xs text-red-600">
          {t(`settings.fileStt.error.${shownError.code}`)} {shownError.detail}
        </p>
      )}

      {job.text && (
        <div className="space-y-2">
          <textarea
            readOnly
            className="w-full min-h-[160px] input-field px-3 py-2 text-xs"
            value={job.text}
            aria-label={t("settings.fileStt.transcript")}
          />
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="btn-secondary px-3 py-1.5 text-xs"
              onClick={() =>
                void attempt(async () => {
                  await invoke("copy_to_clipboard", { text: job.text });
                  setNotice("copied");
                })
              }
            >
              {t("settings.fileStt.copy")}
            </button>
            <button type="button" className="btn-secondary px-3 py-1.5 text-xs" onClick={() => void save("txt")}>
              {t("settings.fileStt.saveTxt")}
            </button>
            <button type="button" className="btn-secondary px-3 py-1.5 text-xs" onClick={() => void save("srt")}>
              {t("settings.fileStt.saveSrt")}
            </button>
            <span role="status" className="text-xs text-green-600">
              {notice && t(`settings.fileStt.${notice}`)}
            </span>
          </div>
          <p className="text-xs text-zinc-500">{t("settings.fileStt.keepHint")}</p>
        </div>
      )}
    </section>
  );
}
