import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { useI18n } from "../../i18n";
import { reloadSetupGuideState, useAppStore } from "../../store/useAppStore";
import { checkSpeechEngine, createDictationDetector } from "../../utils/setupGuide";
import type { LocalSttModel } from "./settingsShared";

interface SettingsSetupGuideProps {
  sttApiKeySet: boolean;
  localModels: LocalSttModel[];
  onChooseLocal: () => void;
  onChooseCloud: () => void;
  t: ReturnType<typeof useI18n>["t"];
}

export default function SettingsSetupGuide({
  sttApiKeySet,
  localModels,
  onChooseLocal,
  onChooseCloud,
  t,
}: SettingsSetupGuideProps) {
  const { setupGuideState, setSetupGuideState, sttEngine, sttModelPath, hotkey, recordingMode } = useAppStore();
  const [usable, setUsable] = useState<boolean | null>(null);
  const [practice, setPractice] = useState("");
  const [succeeded, setSucceeded] = useState(false);
  const fieldRef = useRef<HTMLTextAreaElement>(null);
  const [detector] = useState(() => createDictationDetector());

  useEffect(() => {
    reloadSetupGuideState();
    window.addEventListener("focus", reloadSetupGuideState);
    window.addEventListener("storage", reloadSetupGuideState);
    return () => {
      window.removeEventListener("focus", reloadSetupGuideState);
      window.removeEventListener("storage", reloadSetupGuideState);
    };
  }, []);

  useEffect(() => {
    const unlisten = listen<{ text: string }>("stt://final", (event) => {
      detector.transcript(
        event.payload.text,
        document.hasFocus() && document.activeElement === fieldRef.current,
      );
    });
    return () => {
      void unlisten.then((dispose) => dispose());
    };
  }, [detector]);

  // The key and model list are only triggers: saving a key or installing a model re-runs the check.
  useEffect(() => {
    let stale = false;
    void checkSpeechEngine(sttEngine, sttModelPath).then((result) => {
      if (!stale) setUsable(result);
    });
    return () => {
      stale = true;
    };
  }, [sttEngine, sttModelPath, sttApiKeySet, localModels]);

  // Success keeps the card on screen until closed, although the state is already saved.
  if (!succeeded && setupGuideState !== "inProgress") {
    return null;
  }

  const stepStatus = (done: boolean) => (
    <span className="settings-chip">{done ? `✓ ${t("settings.guide.done")}` : t("settings.guide.todo")}</span>
  );

  return (
    <section className="settings-shell-card shrink-0 px-5 py-3" aria-labelledby="setup-guide-title">
      <div className="flex items-center justify-between gap-3">
        <h2 id="setup-guide-title" className="text-base font-semibold text-zinc-900">
          {t("settings.guide.title")}
        </h2>
        <button
          type="button"
          className="btn-secondary px-3 py-1.5 text-xs"
          onClick={() => {
            setSucceeded(false);
            setSetupGuideState("done");
          }}
        >
          {t(succeeded ? "settings.guide.close" : "settings.guide.dismiss")}
        </button>
      </div>

      <div className="mt-2 grid gap-4 lg:grid-cols-2">
        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <h3 className="text-sm font-medium text-zinc-900">{t("settings.guide.engineStep")}</h3>
            {stepStatus(usable === true)}
          </div>
          <div className="flex flex-wrap gap-2">
            <button type="button" className="btn-primary px-3 py-2 text-xs" onClick={onChooseLocal}>
              {t("settings.guide.local")}
            </button>
            <button type="button" className="btn-secondary px-3 py-2 text-xs" onClick={onChooseCloud}>
              {t("settings.guide.cloud")}
            </button>
          </div>
          <p className="text-xs text-zinc-500">{t("settings.guide.localHint")}</p>
        </div>

        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <h3 className="text-sm font-medium text-zinc-900">{t("settings.guide.tryStep")}</h3>
            {stepStatus(succeeded)}
          </div>
          <label htmlFor="setup-guide-practice" className="block text-xs text-zinc-500">
            {hotkey
              ? t(recordingMode === "toggle" ? "settings.guide.tryToggle" : "settings.guide.tryHold", { hotkey })
              : t("settings.guide.noHotkey")}
          </label>
          <textarea
            ref={fieldRef}
            id="setup-guide-practice"
            className="input-field w-full resize-none px-3 py-2 text-sm"
            rows={2}
            value={practice}
            placeholder={t("settings.guide.practicePlaceholder")}
            onKeyDown={(event) => detector.keyDown(event.code)}
            onBlur={() => detector.blur()}
            onChange={(event) => {
              setPractice(event.target.value);
              if (detector.change(event.target.value)) {
                setSucceeded(true);
                setSetupGuideState("done");
              }
            }}
          />
          <p role="status" className="text-xs font-medium text-emerald-700 empty:hidden">
            {succeeded ? `✓ ${t("settings.guide.success")}` : ""}
          </p>
        </div>
      </div>
    </section>
  );
}
