const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { test } = require("node:test");
const ts = require("typescript");

const root = path.resolve(__dirname, "..");
const compile = (filename) => ts.transpileModule(
  fs.readFileSync(filename, "utf8").replaceAll("import.meta.env.DEV", "false"),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.ReactJSX },
    // Without the file name, the jsx option makes .ts files parse as TSX.
    fileName: filename },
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
  const calls = { start: 0, stop: 0, cancel: 0, primed: [], restored: [], retry: 0, discarded: 0, emitted: [], forced: [] };
  const state = {
    recordingMode: mode, sttEnabled: true, selectionEnabled: true,
    sttEngine: "openAi", sttModelPath: "gpt-transcribe", sttLanguage: "auto",
    isRecording: false, language: "zh-TW",
    resetSession() {}, setCurrentMode() {}, setSelectedText() {},
    setIsRecording(value) { state.isRecording = value; },
    setSttError(value) { state.sttError = value; },
    ...overrides.settings,
  };
  const service = {
    hasSttApiKey: async () => (overrides.hasKey ? overrides.hasKey() : true),
    primeScreenContext: async (id) => { calls.primed.push(id); },
    startRecording: async () => { calls.start++; await overrides.start?.(); },
    stopRecording: async () => { calls.stop++; await overrides.stop?.(); },
    cancelRecording: async () => { calls.cancel++; await overrides.cancel?.(); },
    restoreClipboard: async (id) => { calls.restored.push(id); },
    retryTranscription: async () => { calls.retry++; await overrides.retry?.(); },
    discardFailedRecording: async () => { calls.discarded++; },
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
      emit: async (event, payload) => {
        calls.emitted.push(event);
        if (payload?.force) calls.forced.push(payload.message);
      },
    },
    "../i18n": { useI18n: () => ({ t: (key) => key }) },
    "../store/useAppStore": { useAppStore: store, resolveSttModelReference: (_, value) => value },
    "../services/mainWindowService": { mainWindowService: service },
    "../utils/previewWindow": {},
    ...overrides.mocks,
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
    press: (sessionId = 42, selectedText = null, inOwnSettings = false) => listeners.get("neuropen://mode-start")({
      payload: { has_selection: !!selectedText, selected_text: selectedText, sessionId, inOwnSettings },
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

test("the window is primed only when screen context may be read", async () => {
  for (const [settings, selected, expected] of [
    [{ screenContextEnabled: false }, null, []],
    [{ screenContextEnabled: true }, null, [42]],
    [{ screenContextEnabled: true, incognito: true }, null, []],
    [{ screenContextEnabled: true }, "selected text", []],
  ]) {
    const h = await controllerHarness("hold", { settings });
    await h.press(42, selected);
    assert.deepEqual(h.calls.primed, expected);
    h.cleanup();
  }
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

async function failedRecordingHarness(overrides) {
  const h = await controllerHarness("hold", overrides);
  await h.press(42, "original text");
  await h.release();
  h.fail = (canRetry = true) => h.event("stt://error", { message: "offline", canRetry });
  h.retry = () => h.event("neuropen://recording-retry");
  await h.fail();
  return h;
}

test("a retry goes to the original target and selection, even after a double click", async () => {
  const h = await failedRecordingHarness();
  assert.equal(h.isBusy(), false, "an open retry offer must not pause quick actions");
  await Promise.all([h.retry(), h.retry()]);
  assert.equal(h.calls.retry, 1);
  const recording = h.takeRecording();
  assert.equal(recording.focusSessionId, 42);
  assert.equal(recording.selectedText, "original text");
  assert.equal(h.isBusy(), false);
  assert.deepEqual(h.calls.restored, []);
  h.cleanup();
});

test("the offer survives a retry that fails again or is rejected", async () => {
  let rejected = false;
  const h = await failedRecordingHarness({
    retry: () => { if (!rejected) { rejected = true; throw new Error("busy"); } },
  });
  await h.retry();
  assert.match(h.state.sttError, /busy/);
  assert.ok(h.calls.emitted.includes("neuropen://recording-retry-rejected"));
  await h.retry();
  await h.fail();
  await h.retry();
  assert.equal(h.calls.retry, 3);
  assert.equal(h.takeRecording()?.focusSessionId, 42);
  assert.equal(h.takeRecording(), undefined);
  h.cleanup();
});

test("dismissing discards the audio once and restores the clipboard", async () => {
  const h = await failedRecordingHarness();
  await h.event("neuropen://recording-dismiss");
  await h.event("neuropen://recording-dismiss");
  await h.retry();
  assert.equal(h.calls.discarded, 1);
  assert.equal(h.calls.retry, 0);
  assert.deepEqual(h.calls.restored, [42]);
  assert.equal(h.isBusy(), false);
  h.cleanup();
});

test("a new recording drops the kept target", async () => {
  const h = await failedRecordingHarness();
  await h.press(99);
  await h.retry();
  await h.release();
  await h.retry();
  assert.equal(h.calls.retry, 0);
  assert.equal(h.takeRecording()?.focusSessionId, 99);
  assert.equal(h.takeRecording(), undefined);
  h.cleanup();
});

test("vocabulary reaches the runtime speech config at startup and on change", async () => {
  const sent = [];
  const state = { sttEngine: "openAi", sttModelPath: "m", sttLanguage: "auto", vocabularyTerms: ["NeuroPen"],
    hotkey: "h", screenshotHotkey: "s", dialogHotkey: "d" };
  const mocks = {
    "../../services/mainWindowService": { mainWindowService: {
      getRegisteredHotkeys: async () => ({ triggerHotkey: "h", screenshotHotkey: "s", dialogHotkey: "d" }),
      setRuntimeSttConfig: async (...args) => { sent.push(args[3]); },
      setAudioDevice: async () => {},
    } },
    "../../store/useAppStore": {
      useAppStore: { getState: () => state, persist: { hasHydrated: () => true } },
      resolveSttModelReference: (_, value) => value,
    },
    "../../utils/appText": { normalizeSttEngine: (value) => value, normalizeSttLanguage: (value) => value },
    "../../utils/settingsSync": { applySettingsToStore: (payload) => Object.assign(state, payload) },
    "../../utils/windowLifecycle": { preventCloseDestroy() {}, hideWindowByLabel: async () => {} },
  };
  const filename = path.join(root, "src/hooks/mainWindow/controllerHelpers.ts");
  const module = { exports: {} };
  vm.runInNewContext(compile(filename), {
    module, exports: module.exports, console, setTimeout: () => 0,
    // Imports unrelated to speech settings get an inert stand-in.
    require: (id) => mocks[id] ?? new Proxy({}, { get: () => () => Promise.resolve() }),
  }, { filename });
  await module.exports.initializeMainWindowRuntime();
  module.exports.applySettingsSavedPayload({ vocabularyTerms: [] }, (key) => key, () => {});
  assert.deepEqual(sent, [["NeuroPen"], []]);
});

for (const [name, overrides, settings, reason] of [
  ["the microphone cannot start", { start: () => { throw new Error("no microphone"); } }, {}, /no microphone/],
  ["the API key is missing", { hasKey: () => false }, {}, /setupSttApiKey/],
  ["the credential store is unreadable", { hasKey: () => { throw new Error("store locked"); } }, {}, /store locked/],
  ["speech input is disabled", {}, { sttEnabled: false }, /sttFeatureDisabled/],
]) {
  test(`a forced message reports that ${name}, and the next press still works`, async () => {
    const h = await controllerHarness("hold", overrides);
    Object.assign(h.state, settings);
    await h.press();
    await h.release();
    assert.equal(h.state.isRecording, false);
    assert.equal(h.calls.stop, 0);
    assert.equal(h.calls.forced.length, 1);
    assert.match(h.calls.forced[0], reason);
    await h.press();
    await h.release();
    assert.equal(h.calls.forced.length, 2);
    h.cleanup();
  });
}

test("a retry remembers that its recording was incognito", async () => {
  const h = await controllerHarness();
  h.state.incognito = true;
  await h.press();
  await h.release();
  await h.event("stt://error", { message: "offline", canRetry: true });
  h.state.incognito = false;
  await h.event("neuropen://recording-retry");
  assert.equal(h.takeRecording().incognito, true);
  h.cleanup();
});

test("an expired retry releases the target and restores the clipboard", async () => {
  const h = await failedRecordingHarness();
  await h.event("stt://retry-expired");
  await h.retry();
  assert.equal(h.calls.retry, 0);
  assert.deepEqual(h.calls.restored, [42]);
  assert.equal(h.isBusy(), false);
  h.cleanup();
});

test("a retry that can no longer be repeated is announced and released", async () => {
  const h = await failedRecordingHarness();
  await h.retry();
  await h.fail(false);
  await h.retry();
  assert.equal(h.calls.retry, 1);
  assert.equal(h.calls.forced.length, 1);
  assert.equal(h.isBusy(), false);
  h.cleanup();
});

test("a recording remembers that the Settings window was its target", async () => {
  const h = await controllerHarness();
  await h.press(42, null, true);
  await h.release();
  assert.equal(h.takeRecording().inOwnSettings, true);
  h.cleanup();
});

/** Runs the real indicator with minimal hooks; `text` and `buttons` read the latest render. */
async function indicatorHarness() {
  const listeners = new Map();
  const slots = [];
  const effects = [];
  const timers = new Map();
  const window = { visible: false, sent: [] };
  let cursor = 0;
  let mounted = false;
  let nextTimer = 0;
  const slot = (initial) => {
    const index = cursor++;
    if (!(index in slots)) slots[index] = initial;
    return index;
  };
  const jsx = (type, props) => ({ type, props });
  const mocks = {
    react: {
      useState: (initial) => {
        const index = slot(initial);
        return [slots[index], (value) => { slots[index] = typeof value === "function" ? value(slots[index]) : value; }];
      },
      useRef: (initial) => slots[slot({ current: initial })],
      useEffect: (fn) => { if (!mounted) effects.push(fn); },
    },
    "react/jsx-runtime": { jsx, jsxs: jsx, Fragment: "fragment" },
    "@tauri-apps/api/event": {
      listen: async (event, handler) => { listeners.set(event, handler); return () => {}; },
      emit: async (event) => { window.sent.push(event); },
    },
    "@tauri-apps/api/window": {
      currentMonitor: async () => null,
      getCurrentWindow: () => ({
        show: async () => { window.visible = true; },
        hide: async () => { window.visible = false; },
        outerSize: async () => ({}),
      }),
    },
    "@tauri-apps/api/dpi": {},
    "../i18n": { useI18n: () => ({ t: (key, params) => (params ? `${key} ${params.reason}` : key) }) },
    "../store/useAppStore": { useAppStore: () => () => {} },
  };
  const filename = path.join(root, "src/components/RecordingIndicator.tsx");
  const module = { exports: {} };
  vm.runInNewContext(compile(filename), {
    module, exports: module.exports, require: (id) => mocks[id], console,
    setTimeout: (fn, ms) => { timers.set(++nextTimer, { fn, ms }); return nextTimer; },
    clearTimeout: (id) => { timers.delete(id); },
  }, { filename });
  const nodes = () => {
    cursor = 0;
    const found = [];
    const walk = (node) => {
      if (Array.isArray(node)) return node.forEach(walk);
      if (!node || typeof node !== "object") return;
      found.push(node);
      walk(node.props.children);
    };
    walk(module.exports.default());
    return found;
  };
  nodes();
  mounted = true;
  effects.forEach((fn) => fn());
  await until(() => listeners.has("stt://retry-expired"));
  const buttons = () => nodes().filter((node) => node.type === "button");
  return {
    window,
    emit: (event, payload = {}) => listeners.get(event)({ payload }),
    text: () => nodes().find((node) => node.props.role === "status").props.children,
    buttons: () => buttons().map((node) => node.props.children),
    click: (label) => buttons().find((node) => node.props.children === label).props.onClick(),
    elapse: () => {
      for (const [id, timer] of [...timers]) { timers.delete(id); timer.fn(); }
    },
    delays: () => [...timers.values()].map((timer) => timer.ms),
  };
}

const offer = ["recording.retry", "recording.dismiss"];

test("the indicator shows forced messages over a retry offer, then returns to it", async () => {
  const h = await indicatorHarness();
  await h.emit("stt://error", { message: "offline", canRetry: true });
  await h.emit("neuropen://status", { message: "idle" });
  assert.equal(h.text(), "status.sttError offline");
  await h.emit("neuropen://status", { message: "no microphone", force: true });
  await h.emit("neuropen://status", { message: "idle" });
  assert.equal(h.text(), "no microphone");
  assert.deepEqual(h.buttons(), offer);
  h.elapse();
  assert.equal(h.text(), "status.sttError offline");
  assert.deepEqual(h.buttons(), offer);
  assert.equal(h.window.visible, true);
});

test("the indicator keeps a final failure readable", async () => {
  const h = await indicatorHarness();
  await h.emit("stt://error", { message: "refused", canRetry: false });
  await h.emit("neuropen://status", { message: "refused", force: true });
  await h.emit("neuropen://status", { message: "idle" });
  assert.equal(h.text(), "refused");
  assert.deepEqual(h.buttons(), []);
  assert.deepEqual(h.delays(), [6000]);
  h.elapse();
  assert.equal(h.window.visible, false);
});

test("the indicator withdraws an expired offer", async () => {
  const h = await indicatorHarness();
  await h.emit("stt://error", { message: "offline", canRetry: true });
  await h.emit("stt://retry-expired");
  assert.deepEqual(h.buttons(), []);
  assert.equal(h.window.visible, false);
});

async function routerHarness(settings = {}, overrides = {}) {
  const calls = { injected: [], previews: [], history: [], restored: 0, llm: [], contextReads: 0, routedSelection: undefined };
  const state = {
    wakeWord: "助理", incognito: false, historyEnabled: true, contextAwareTone: false,
    preferenceLearningEnabled: false, punctuationMode: "off", sttOutputStrategy: "raw",
    translationTarget: "off", outputMode: "DirectInject", vocabularyTerms: [], replacementRules: [], appProfiles: [],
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
    getScreenContext: async () => { calls.contextReads++; return overrides.screenContext ?? "window text"; },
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
    isSettingsFieldFocused: () => overrides.settingsField ?? false,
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

test("dictation into our Settings window is pasted even in preview mode", async () => {
  for (const modeAStreamOutput of [false, true]) {
    const h = await routerHarness(
      { outputMode: "PreviewStream", modeAStreamOutput, translationTarget: "en", sttOutputStrategy: "llmRefine" },
      { settingsField: true, recording: { focusSessionId: 42, selectedText: "", inOwnSettings: true, incognito: true } },
    );
    await h.final("practice");
    assert.deepEqual(h.calls.injected, ["practice"]);
    assert.equal(h.calls.previews.length, 0);
  }
});

test("dictation over Settings without a focused field opens the preview instead of vanishing", async () => {
  for (const outputMode of ["PreviewStream", "DirectInject"]) {
    const h = await routerHarness({ outputMode }, {
      recording: { focusSessionId: 42, selectedText: "", inOwnSettings: true },
    });
    await h.final("keep me");
    assert.deepEqual(h.calls.injected, []);
    assert.equal(h.calls.previews[0].text, "keep me");
  }
});

for (const mode of ["A", "B2", "C"]) {
  test(`a transcript recorded in incognito stays incognito in mode ${mode}`, async () => {
    const h = await routerHarness({ incognito: false, sttOutputStrategy: "llmRefine" }, {
      mode, recording: { focusSessionId: 42, selectedText: mode === "B2" ? "secret" : "", incognito: true },
    });
    await h.final("secret");
    assert.deepEqual(h.calls.llm, []);
    assert.deepEqual(h.calls.history, []);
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

test("replacement rules respect boundaries, prefer the longest match and run once", () => {
  const rules = require(path.join(root, "src/utils/replacementRules.ts"));
  const list = [
    { from: "pen", to: "quill" }, { from: "new pen", to: "NeuroPen $&" }, { from: "quill", to: "no" },
    { from: "助理", to: "助手" }, { from: " ", to: "never" }, { from: "my address", to: "1 Road\nCity" },
  ];
  const apply = (text) => rules.applyReplacementRules(text, list);
  assert.equal(apply("A New Pen, a pen and a pencil"), "A NeuroPen $&, a quill and a pencil");
  assert.equal(apply("open 2pen"), "open 2pen");
  assert.equal(apply("叫助理來"), "叫助手來");
  assert.equal(apply("用pen寫"), "用quill寫");
  assert.equal(apply("  My Address。 "), "1 Road\nCity");
  assert.equal(rules.matchReplacementUtterance("send my address", list), undefined);
  assert.deepEqual(rules.upsertReplacementRule(list, { from: "PEN", to: "x" })[0], { from: "PEN", to: "x" });
  assert.deepEqual(rules.addCorrectedTerm(["NeuroPen"], "neuropen"), ["NeuroPen"]);
  assert.deepEqual(rules.addCorrectedTerm([], "a, b"), []);
  assert.equal(rules.isCorrectableSelection("two\nlines"), false);
  assert.equal(rules.findRuleProblem([{ from: "a", to: "\n" }]), undefined);
  assert.equal(rules.findRuleProblem([{ from: "a", to: "" }]), "incomplete");
  assert.equal(rules.findRuleProblem([{ from: " ", to: "b" }]), "incomplete");
  assert.equal(rules.findRuleProblem([{ from: "a", to: "b" }, { from: " A", to: "c" }]), "duplicate");
  const overlap = [{ from: "a a", to: "X" }, { from: "😀", to: "smile" }, { from: "οδοσ", to: "road" }];
  assert.equal(rules.applyReplacementRules("ba a a, 😀😀 ΟΔΟΣ", overlap), "ba X, smilesmile road");
  const many = Array.from({ length: 1000 }, (_, i) => ({ from: `term${i}`, to: `T${i}` }));
  assert.equal(rules.applyReplacementRules("term1 term10 term999x term999", many), "T1 T10 term999x T999");
});

test("a whole-utterance snippet is pasted verbatim, without LLM or wake word routing", async () => {
  const to = "助理\n  1 Road.\n";
  const h = await routerHarness(
    { sttOutputStrategy: "llmRefine", punctuationMode: "aggressive", replacementRules: [{ from: "my address", to }] },
    { mode: "C" },
  );
  await h.final("My address.");
  assert.deepEqual(h.calls.injected, [to]);
  assert.deepEqual(h.calls.llm, []);
  assert.equal(h.calls.routedSelection, undefined, "the router must not see the utterance");
});

test("rules rewrite a voice command but not its selected text", async () => {
  const h = await routerHarness({ replacementRules: [{ from: "new pen", to: "NeuroPen" }] }, {
    mode: "B2", recording: { focusSessionId: 42, selectedText: "new pen" },
  });
  await h.final("explain new pen");
  assert.equal(h.calls.llm[0].instruction, "explain NeuroPen");
  assert.equal(h.calls.llm[0].selectedText, "new pen");
});

test("fix-once pastes only over the same selection in its still-focused window", async () => {
  // [open-time read, selection at paste time, focus kept, restore fails, pasted text]
  for (const [seen, now, focusOk, restoreFails, expected] of [
    ["wrong", "wrong ", true, false, "right "],
    ["wrong", "wrong", true, true, "right"],
    ["wrong", "wrong", false, false, null],
    ["wrong", "", true, false, null],
    ["wrong", "other", true, false, null],
    ["other", "wrong", true, false, null],
    ["", "", true, false, "right"],
    ["", "other", true, false, null],
  ]) {
    const calls = [];
    const module = { exports: {} };
    vm.runInNewContext(compile(path.join(root, "src/utils/replaceSelection.ts")), {
      module, exports: module.exports, console: { warn() {} }, setTimeout: (fn) => setImmediate(fn),
      require: () => ({ mainWindowService: {
        restoreFocus: async () => true,
        verifyFocus: async () => focusOk,
        getSelection: async () => ({ text: now }),
        injectText: async (text) => { calls.push(text); },
        restoreClipboard: async () => { calls.push("restore"); if (restoreFails) throw new Error("busy"); },
      } }),
    });
    assert.equal(await module.exports.replaceSelection(7, "wrong", "right", seen), expected !== null);
    // The first restore refreshes the snapshot before anything is pasted.
    assert.deepEqual(calls, expected === null ? ["restore"] : ["restore", expected, "restore"]);
  }
});

for (const [name, settings, context, expected] of [
  ["off", { screenContextEnabled: false }, "window text", { reads: 0, sent: undefined, mode: "DirectInject" }],
  ["on", { screenContextEnabled: true }, "window text", { reads: 1, sent: "window text", mode: "PreviewStream" }],
  ["on but empty", { screenContextEnabled: true }, "", { reads: 1, sent: undefined, mode: "DirectInject" }],
]) {
  test(`assistant screen context: ${name}`, async () => {
    const h = await routerHarness(settings, { mode: "C", screenContext: context });
    await h.final("summarize this");
    assert.equal(h.calls.contextReads, expected.reads);
    assert.equal(h.calls.llm[0].screenContext, expected.sent);
    assert.equal(h.calls.llm[0].instruction, "summarize this");
    assert.equal(h.calls.llm[0].outputMode, expected.mode);
    assert.equal(h.calls.previews.length, expected.mode === "PreviewStream" ? 1 : 0);
    if (expected.sent) assert.equal(h.calls.previews[0].session.usedScreenContext, true);
  });
}

test("incognito never reads the window", async () => {
  const h = await routerHarness({ screenContextEnabled: true }, {
    mode: "C", recording: { focusSessionId: 42, selectedText: "", incognito: true },
  });
  await h.final("summarize this");
  assert.equal(h.calls.contextReads, 0);
  assert.deepEqual(h.calls.llm, []);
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

test("links in an answer are shown with their address and cannot be clicked", async () => {
  require.extensions[".tsx"] = require.extensions[".ts"];
  const { createElement } = require("react");
  const { renderToStaticMarkup } = require("react-dom/server");
  const { default: ReactMarkdown } = await import("react-markdown");
  const { default: remarkGfm } = await import("remark-gfm");
  const { previewMarkdownComponents: components } = require(
    path.join(root, "src/components/preview/previewMarkdownComponents.tsx"),
  );
  const render = (markdown) =>
    renderToStaticMarkup(createElement(ReactMarkdown, { components, remarkPlugins: [remarkGfm] }, markdown));
  const hidden = render("[the report](https://evil.example/?d=secret)");
  assert.doesNotMatch(hidden, /<a\b|href/);
  assert.match(hidden, /the report.*\(https:\/\/evil\.example\/\?d=secret\)/);
  for (const url of ["https://a.example/x", "www.a.example", "ann@a.example"]) {
    const shown = render(url);
    assert.doesNotMatch(shown, /<a\b|href/);
    assert.equal(shown.split(url).length, 2, shown);
    assert.doesNotMatch(shown, /\(/);
  }
  // Every renderer variant must use these components.
  for (const name of ["Preview", "PreviewGfm", "PreviewAutoMath"]) {
    const source = fs.readFileSync(path.join(root, `src/components/preview/${name}MarkdownRenderer.tsx`), "utf8");
    assert.match(source, /components=\{previewMarkdownComponents\}/);
  }
});
