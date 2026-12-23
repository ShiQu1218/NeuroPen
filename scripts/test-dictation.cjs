const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { test } = require("node:test");
const ts = require("typescript");

const root = path.resolve(__dirname, "..");
const compile = (filename) => ts.transpileModule(
  fs.readFileSync(filename, "utf8").replaceAll("import.meta.env.DEV", "false"),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } },
).outputText;

// Use the existing TypeScript dependency; no test runner or browser is required.
require.extensions[".ts"] = (module, filename) => module._compile(compile(filename), filename);

function deferred() {
  let resolve;
  const promise = new Promise((done) => { resolve = done; });
  return { promise, resolve };
}

async function until(predicate) {
  for (let i = 0; i < 100; i++) {
    if (predicate()) return;
    await new Promise((resolve) => setImmediate(resolve));
  }
  throw new Error("Expected recording lifecycle transition did not occur");
}

async function controllerHarness(mode = "hold", overrides = {}) {
  const listeners = new Map();
  const calls = { start: 0, stop: 0, cancel: 0, restored: [] };
  const state = {
    recordingMode: mode, sttEnabled: true, selectionEnabled: true,
    sttEngine: "openAi", sttModelPath: "gpt-transcribe", sttLanguage: "auto",
    isRecording: false, language: "zh-TW",
    resetSession() {}, setCurrentMode() {}, setSelectedText() {},
    setIsRecording(value) { state.isRecording = value; },
    setSttError(value) { state.sttError = value; },
  };
  const service = {
    hasSttApiKey: async () => true,
    startRecording: async () => { calls.start++; await overrides.start?.(); },
    stopRecording: async () => { calls.stop++; await overrides.stop?.(); },
    cancelRecording: async () => { calls.cancel++; await overrides.cancel?.(); },
    restoreClipboard: async (id) => { calls.restored.push(id); },
  };
  const store = Object.assign((selector) => selector(state), { getState: () => state });
  let setup;
  let isBusy;
  let takeRecording;
  const mocks = {
    react: { useEffect: (fn) => { setup = fn; }, useRef: (value) => ({ current: value }), useState: () => ["", () => {}] },
    "@tauri-apps/api/webviewWindow": { WebviewWindow: { getByLabel: async () => null } },
    "@tauri-apps/api/event": {
      listen: async (event, handler) => { listeners.set(event, handler); return () => listeners.delete(event); },
      emit: async () => {},
    },
    "../i18n": { useI18n: () => ({ t: (key) => key }) },
    "../store/useAppStore": { useAppStore: store, resolveSttModelReference: (_, value) => value },
    "../services/mainWindowService": { mainWindowService: service },
    "../utils/previewWindow": {},
    "../utils/appText": { normalizeSttEngine: (value) => value, normalizeSttLanguage: (value) => value },
    "../utils/preferenceLearning": {},
    "./mainWindow/controllerHelpers": {
      initializeMainWindowRuntime: async () => {}, createSelectionListenerState: () => ({}),
      cleanupSelectionListenerState() {}, applySettingsSavedPayload() {},
    },
    "./mainWindow/selectionListeners": {
      registerSelectionListeners: async (params) => { isBusy = params.isBusy; },
    },
    "./mainWindow/screenshotListeners": { registerScreenshotListeners: async () => {} },
    "./mainWindow/sttFinalRouter": {
      registerSttFinalRouter: async (params) => { takeRecording = params.takeRecording; },
    },
  };
  const filename = path.join(root, "src/hooks/useMainWindowController.ts");
  const module = { exports: {} };
  vm.runInNewContext(compile(filename), {
    module, exports: module.exports, require: (id) => {
      if (!(id in mocks)) throw new Error(`Unexpected controller dependency: ${id}`);
      return mocks[id];
    }, console, setTimeout: () => 0, clearTimeout() {},
  }, { filename });
  module.exports.useMainWindowController();
  const cleanup = setup();
  await until(() => listeners.has("neuropen://undo-result"));
  return {
    calls, state, cleanup, takeRecording: () => takeRecording(), isBusy: () => isBusy(),
    event: (name, payload = {}) => listeners.get(name)({ payload }),
    press: (sessionId = 42, selectedText = null) => listeners.get("neuropen://mode-start")({
      payload: { has_selection: !!selectedText, selected_text: selectedText, sessionId },
    }),
    release: () => listeners.get("neuropen://hotkey-release")({ payload: {} }),
  };
}

test("hold stops on release and retains the original injection target", async () => {
  const h = await controllerHarness();
  await h.press();
  assert.equal(h.state.isRecording, true);
  await h.release();
  assert.equal(h.calls.stop, 1);
  assert.equal(h.state.isRecording, false);
  assert.equal(h.takeRecording()?.focusSessionId, 42);
  h.cleanup();
});

test("hands-free ignores release and key repeat, then finishes on a new press", async () => {
  const h = await controllerHarness("toggle");
  await h.press();
  await h.event("neuropen://recording-press");
  assert.equal(h.calls.stop, 0);
  await h.release();
  assert.equal(h.state.isRecording, true);
  await h.event("neuropen://recording-press");
  assert.equal(h.calls.start, 1);
  assert.equal(h.calls.stop, 1);
  assert.equal(h.takeRecording()?.focusSessionId, 42);
  h.cleanup();
});

test("a release during slow hold startup stops as soon as capture is ready", async () => {
  const startup = deferred();
  const h = await controllerHarness("hold", { start: () => startup.promise });
  const starting = h.press();
  await until(() => h.calls.start === 1);
  await h.release();
  startup.resolve();
  await starting;
  assert.equal(h.calls.stop, 1);
  assert.equal(h.state.isRecording, false);
  h.cleanup();
});

test("hands-free stays active after release during slow device startup", async () => {
  const startup = deferred();
  const h = await controllerHarness("toggle", { start: () => startup.promise });
  const starting = h.press();
  await until(() => h.calls.start === 1);
  await h.release();
  startup.resolve();
  await starting;
  assert.equal(h.calls.stop, 0);
  assert.equal(h.state.isRecording, true);
  await h.event("neuropen://recording-finish");
  assert.equal(h.calls.stop, 1);
  h.cleanup();
});

test("cancelling during startup discards audio and never queues a transcript", async () => {
  const startup = deferred();
  const h = await controllerHarness("toggle", { start: () => startup.promise });
  const starting = h.press();
  await until(() => h.calls.start === 1);
  await h.event("neuropen://recording-cancel");
  startup.resolve();
  await starting;
  assert.equal(h.calls.cancel, 1);
  assert.equal(h.calls.stop, 0);
  assert.equal(h.takeRecording()?.focusSessionId, undefined);
  assert.deepEqual(h.calls.restored, [42]);
  assert.equal(h.state.isRecording, false);
  h.cleanup();
});

test("cancellation restores the captured target and the next session can record", async () => {
  const h = await controllerHarness("toggle");
  await h.press(42);
  await h.release();
  await h.event("neuropen://recording-cancel");
  assert.equal(h.calls.stop, 0);
  assert.deepEqual(h.calls.restored, [42]);
  await h.press(99);
  await h.release();
  await h.event("neuropen://recording-finish");
  assert.equal(h.takeRecording()?.focusSessionId, 99);
  assert.equal(h.takeRecording()?.focusSessionId, undefined);
  h.cleanup();
});

test("failed cancellation is surfaced and allows finishing the recording", async () => {
  const h = await controllerHarness("toggle", { cancel: () => { throw new Error("cancel failed"); } });
  await h.press();
  await h.release();
  await h.event("neuropen://recording-cancel");
  assert.equal(h.state.isRecording, true);
  assert.match(h.state.sttError, /cancel failed/);
  await h.event("neuropen://recording-finish");
  assert.equal(h.calls.stop, 1);
  h.cleanup();
});

test("changing the preference during capture takes effect on the next session", async () => {
  const h = await controllerHarness("toggle");
  await h.press();
  h.state.recordingMode = "hold";
  await h.release();
  assert.equal(h.calls.stop, 0);
  await h.event("neuropen://recording-finish");
  await h.press(99);
  await h.release();
  assert.equal(h.calls.stop, 2);
  h.cleanup();
});

test("a second press during startup finishes once and overlapping finish/cancel cannot submit twice", async () => {
  const startup = deferred();
  const stopping = deferred();
  const h = await controllerHarness("toggle", { start: () => startup.promise, stop: () => stopping.promise });
  const starting = h.press();
  await until(() => h.calls.start === 1);
  await h.release();
  await h.press(99);
  startup.resolve();
  await until(() => h.calls.stop === 1);
  await h.event("neuropen://recording-finish");
  await h.event("neuropen://recording-cancel");
  stopping.resolve();
  await starting;
  assert.equal(h.calls.stop, 1);
  assert.equal(h.calls.cancel, 0);
  assert.equal(h.takeRecording()?.focusSessionId, 42);
  h.cleanup();
});

test("recording mode persists, survives reload, and runtime updates preserve another window's preference", () => {
  const storage = new Map();
  global.window = { localStorage: {
    getItem: (key) => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, value),
    removeItem: (key) => storage.delete(key),
  } };
  const filename = path.join(root, "src/store/useAppStore.ts");
  const freshStore = () => {
    delete require.cache[require.resolve(filename)];
    return require(filename).useAppStore;
  };
  const first = freshStore();
  assert.equal(first.getState().recordingMode, "hold");
  first.getState().setRecordingMode("toggle");
  assert.equal(JSON.parse(storage.get("neuropen-settings")).state.recordingMode, "toggle");
  const second = freshStore();
  assert.equal(second.getState().recordingMode, "toggle");
  second.getState().setRecordingMode("hold");
  first.getState().setIsRecording(true);
  first.getState().setThemePreference("dark");
  assert.equal(freshStore().getState().recordingMode, "hold");
  const saved = JSON.parse(storage.get("neuropen-settings"));
  saved.state.recordingMode = "invalid";
  storage.set("neuropen-settings", JSON.stringify(saved));
  assert.equal(freshStore().getState().recordingMode, "hold");
  window.localStorage.setItem = () => { throw new Error("storage full"); };
  assert.throws(() => first.getState().setRecordingMode("toggle"), /storage full/);
  delete global.window;
});

test("the selection captured at the start survives later selection changes", async () => {
  const h = await controllerHarness();
  await h.press(42, "original text");
  h.state.selectedText = "something else";
  assert.equal(h.isBusy(), true);
  await h.release();
  assert.equal(h.isBusy(), true, "the transcript is still pending");
  const recording = h.takeRecording();
  assert.equal(recording.focusSessionId, 42);
  assert.equal(recording.selectedText, "original text");
  assert.equal(h.isBusy(), false);
  h.cleanup();
});

async function routerHarness(settings = {}, overrides = {}) {
  const calls = { injected: [], previews: [], history: [], restored: 0, llm: [], routedSelection: undefined };
  const state = {
    wakeWord: "助理", incognito: false, historyEnabled: true, contextAwareTone: false,
    preferenceLearningEnabled: false, punctuationMode: "off", sttOutputStrategy: "raw",
    translationTarget: "off", outputMode: "DirectInject", vocabularyTerms: [], appProfiles: [],
    preferredLanguage: {}, customLanguageVariants: [], sttLanguage: "auto", llmProvider: "openAi",
    llmModel: "model", modeAPrompt: "", modeBPrompt: "", modeCPrompt: "", selectedText: "live selection",
    llmOutput: "", llmTruncated: false, currentRequestId: "",
    ...settings,
  };
  for (const key of ["LlmOutput", "LlmError", "LastSelectedText", "LastInstruction", "CurrentMode", "IsLlmLoading", "CurrentFeedbackRating"]) {
    state[`set${key}`] = () => {};
  }
  state.setCurrentRequestContext = ({ requestId }) => { state.currentRequestId = requestId; };
  const service = {
    routeTranscript: async (transcript, selectedText) => {
      calls.routedSelection = selectedText;
      return { mode: overrides.mode ?? "A", transcript };
    },
    bindFocusSession: async () => { if (overrides.bindFails) throw new Error("target gone"); },
    verifyFocus: async () => overrides.focusOk ?? true,
    injectText: async (text) => {
      if (overrides.injectFails) throw new Error("paste blocked");
      calls.injected.push(text);
    },
    restoreClipboard: async () => { calls.restored++; },
    historySave: async (entry) => { calls.history.push(entry.output); },
    callLlm: async (payload) => { calls.llm.push(payload); await overrides.callLlm?.(state); },
  };
  const mocks = {
    mainWindowService: { mainWindowService: service },
    useAppStore: { useAppStore: { getState: () => state } },
    previewWindow: {
      emitPreviewSession: async (session) => { calls.previews.push({ session }); },
      showPreviewWindow: async () => {},
      emitPreviewStaticOutput: async (text, truncated) => {
        Object.assign(calls.previews.at(-1), { text, truncated });
      },
    },
  };
  // Real router, helpers and text utilities; only the native edges are replaced.
  const load = (filename) => {
    const module = { exports: {} };
    vm.runInNewContext(compile(filename), {
      module, exports: module.exports, console: { ...console, warn() {}, error() {} }, setTimeout: (fn) => { setImmediate(fn); return 0; },
      require: (id) => {
        const mock = mocks[path.basename(id)];
        if (mock) return mock;
        return load(path.resolve(path.dirname(filename), `${id}.ts`));
      },
    }, { filename });
    return module.exports;
  };
  const { registerSttFinalRouter } = load(path.join(root, "src/hooks/mainWindow/sttFinalRouter.ts"));
  let onFinal;
  await registerSttFinalRouter({
    safeRegister: async (_, handler) => { onFinal = handler; },
    t: (key) => key, setStatusMsg() {}, setSttError() {},
    takeRecording: () => overrides.recording ?? { focusSessionId: 42, selectedText: "" },
  });
  return { calls, state, final: (text) => onFinal({ payload: { text } }) };
}

test("dictation is pasted and saved once when the target is still focused", async () => {
  const h = await routerHarness();
  await h.final("hello");
  assert.deepEqual(h.calls.injected, ["hello"]);
  assert.deepEqual(h.calls.history, ["hello"]);
  assert.equal(h.calls.previews.length, 0);
  assert.equal(h.calls.routedSelection, null, "the live selection must not turn dictation into a command");
});

for (const [name, overrides] of [
  ["the focus changed", { focusOk: false }],
  ["the focus lock is gone", { recording: { selectedText: "" } }],
  ["the paste fails", { injectFails: true }],
]) {
  test(`dictation is shown in the preview when ${name}`, async () => {
    const h = await routerHarness({}, overrides);
    await h.final("keep me");
    assert.deepEqual(h.calls.injected, []);
    assert.equal(h.calls.previews.length, 1);
    assert.equal(h.calls.previews[0].text, "keep me");
    assert.deepEqual(h.calls.history, ["keep me"]);
    assert.equal(h.calls.restored, 1);
  });
}

test("a voice command uses the selection captured with its recording", async () => {
  const h = await routerHarness({}, {
    mode: "B2", bindFails: true, recording: { focusSessionId: 42, selectedText: "captured" },
  });
  await h.final("translate this");
  assert.equal(h.calls.routedSelection, "captured");
  assert.equal(h.calls.llm[0].selectedText, "captured");
});

test("an answer that could not be pasted is shown, and stays marked when cut off", async () => {
  const h = await routerHarness({}, {
    mode: "C",
    callLlm: async (state) => {
      state.llmOutput = "partial answer";
      state.llmTruncated = true;
      throw new Error("cut off");
    },
  });
  await h.final("question");
  assert.equal(h.calls.previews.length, 1);
  assert.equal(h.calls.previews[0].text, "partial answer");
  assert.equal(h.calls.previews[0].truncated, true);
});

test("an assistant answer without a paste target goes to the preview", async () => {
  const h = await routerHarness({}, { mode: "C", bindFails: true });
  await h.final("question");
  assert.equal(h.calls.llm[0].outputMode, "PreviewStream");
  assert.equal(h.calls.previews.length, 1);
});

test("math repair leaves ordinary text alone and still fixes bare formulas", () => {
  const { normalizeMathBlocks } = require(path.join(root, "src/utils/appText.ts"));
  for (const text of [
    "Released 2026-12-23 as planned", "2026-12-23", "Call +886 912-345-678 now", "02-2345-6789",
    "The TCP/IP stack", "TCP/IP", "See https://example.com/a-b?x=1&y=2 for more", "https://example.com/x=1",
    "Open C:\\text\\pi.txt", "/usr/local/bin", "a well-known end-to-end test", "日期：2026-12-23，版本 1.2.3-beta",
  ]) {
    assert.equal(normalizeMathBlocks(text), text);
  }
  assert.equal(normalizeMathBlocks("The root is \\sqrt{x} here"), "The root is $\\sqrt{x}$ here");
  assert.equal(normalizeMathBlocks("so E = mc^2, as shown"), "so $E = mc^2$, as shown");
  assert.equal(normalizeMathBlocks("當x=5時成立"), "當$x=5$時成立");
  assert.match(normalizeMathBlocks("x = \\frac{1}{2}"), /^\$\$\nx = \\frac\{1\}\{2\}\n\$\$/);
  assert.equal(
    normalizeMathBlocks("where {\\displaystyle a^{2}+b} holds"),
    "where $a^{2}+b$ holds",
  );
  assert.equal(normalizeMathBlocks("```\nx = 5\n```"), "```\nx = 5\n```");
});

test("saved settings reach every window and retained documents stay within budget", () => {
  const storage = new Map();
  global.window = { localStorage: {
    getItem: (key) => storage.get(key) ?? null,
    setItem: (key, value) => storage.set(key, value),
    removeItem: (key) => storage.delete(key),
  } };
  const { useAppStore } = require(path.join(root, "src/store/useAppStore.ts"));
  const { applySettingsToStore } = require(path.join(root, "src/utils/settingsSync.ts"));
  applySettingsToStore({ incognito: true, wakeWord: "", llmProvider: "claude", llmModel: "picked-model" });
  const state = useAppStore.getState();
  assert.equal(state.incognito, true);
  assert.equal(state.wakeWord, "助理");
  assert.equal(state.llmProvider, "claude");
  assert.equal(state.llmModel, "picked-model");
  delete global.window;

  const { MAX_RETAINED_ATTACHMENT_CHARS, retainedAttachmentsFit } = require(path.join(root, "src/utils/previewAttachments.ts"));
  const command = (size) => ({
    id: "d", label: "d", instruction: "",
    attachments: [{ kind: "text", name: "d", mimeType: "text/plain", textContent: "x".repeat(size), truncated: false }],
  });
  assert.equal(retainedAttachmentsFit([command(MAX_RETAINED_ATTACHMENT_CHARS - 1), command(1)]), true);
  assert.equal(retainedAttachmentsFit([command(MAX_RETAINED_ATTACHMENT_CHARS), command(1)]), false);
});
