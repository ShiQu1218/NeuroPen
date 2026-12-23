import type { useI18n } from "../../i18n";
import type { ReplacementRule } from "../../utils/replacementRules";

interface ReplacementRulesEditorProps {
  rules: ReplacementRule[];
  dirty: boolean;
  onChange: (rules: ReplacementRule[]) => void;
  onSave: () => void;
  t: ReturnType<typeof useI18n>["t"];
}

export default function ReplacementRulesEditor({ rules, dirty, onChange, onSave, t }: ReplacementRulesEditorProps) {
  const update = (index: number, patch: Partial<ReplacementRule>) =>
    onChange(rules.map((rule, i) => (i === index ? { ...rule, ...patch } : rule)));

  return (
    <fieldset className="space-y-2">
      <legend className="font-medium">{t("settings.stt.rules")}</legend>
      <p className="text-xs text-zinc-500">{t("settings.stt.rulesHint")}</p>
      {rules.map((rule, index) => (
        <div key={index} className="flex items-start gap-2">
          <label className="flex-1 space-y-1 text-xs">
            <span>{t("settings.stt.rulesFrom")}</span>
            <input
              className="w-full input-field px-3 py-2"
              value={rule.from}
              onChange={(event) => update(index, { from: event.target.value })}
            />
          </label>
          <label className="flex-[2] space-y-1 text-xs">
            <span>{t("settings.stt.rulesTo")}</span>
            <textarea
              className="block w-full input-field px-3 py-2"
              rows={2}
              value={rule.to}
              onChange={(event) => update(index, { to: event.target.value })}
            />
          </label>
          <button
            type="button"
            className="mt-5 px-2 py-2 text-xs"
            aria-label={`${t("settings.stt.rulesRemove")} ${rule.from}`}
            onClick={() => onChange(rules.filter((_, i) => i !== index))}
          >
            {t("settings.stt.rulesRemove")}
          </button>
        </div>
      ))}
      <div className="flex justify-between gap-3">
        <button type="button" className="px-3 py-1.5 text-xs underline" onClick={() => onChange([...rules, { from: "", to: "" }])}>
          {t("settings.stt.rulesAdd")}
        </button>
        <button type="button" className="btn-primary px-3 py-1.5 text-xs disabled:opacity-40" disabled={!dirty} onClick={onSave}>
          {t("settings.save")}
        </button>
      </div>
    </fieldset>
  );
}
