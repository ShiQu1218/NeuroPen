import { mainWindowService } from "../services/mainWindowService";

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Pastes over the selection in its original window; false when that is no longer safe or possible.
 * `seenAtOpen` is what UI Automation read when the correction started, "" where it cannot read.
 */
export async function replaceSelection(
  sessionId: number | undefined,
  wrong: string,
  correct: string,
  seenAtOpen: string,
) {
  if (!sessionId) return false;
  const restore = () => mainWindowService.restoreClipboard(sessionId).catch((err) => {
    console.warn("[QuickAction] restore clipboard:", err);
  });
  try {
    // Drop the snapshot taken at selection time, so the paste captures what the user has copied since.
    // An unmodified snapshot is discarded without writing to the clipboard.
    await restore();
    if (!(await mainWindowService.restoreFocus(sessionId))) return false;
    await wait(100);
    if (!(await mainWindowService.verifyFocus(sessionId))) return false;
    // Never paste elsewhere: a readable selection must still be the wrong word.
    const raw = (await mainWindowService.getSelection().catch(() => null))?.text ?? "";
    const current = raw.trim();
    if (current && current !== wrong) return false;
    if (seenAtOpen && (seenAtOpen !== wrong || current !== wrong)) return false;
    // The tracked selection is trimmed; keep the space a double-click selects with a word.
    const text = current ? raw.replace(wrong, () => correct) : correct;
    try {
      await mainWindowService.injectText(text, false, sessionId);
      await wait(150);
    } finally {
      // A failed restore must not report a finished paste as failed.
      await restore();
    }
    return true;
  } catch (err) {
    console.warn("[QuickAction] replace selection failed:", err);
    return false;
  }
}
