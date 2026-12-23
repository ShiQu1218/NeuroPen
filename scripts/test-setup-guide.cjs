const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { test } = require("node:test");
const ts = require("typescript");

const source = ts.transpileModule(
  fs.readFileSync(path.resolve(__dirname, "../src/utils/setupGuide.ts"), "utf8"),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } },
).outputText;

async function startup({ state = "undecided", engine = "openAi", modelPath = "", key = false, models = [], fail = false }) {
  const result = { opened: false, state };
  const mocks = {
    "@tauri-apps/api/webviewWindow": {
      WebviewWindow: { getByLabel: async () => ({ show: async () => { result.opened = true; }, unminimize: async () => {}, setFocus: async () => {} }) },
    },
    "../services/settingsService": {
      settingsService: {
        hasSttApiKey: async () => { if (fail) throw new Error("keyring"); return key; },
        getSttCapabilities: async () => ({ localAvailable: true }),
        listLocalSttModels: async () => models,
      },
    },
    "../store/useAppStore": {
      useAppStore: {
        getState: () => ({
          setupGuideState: state, sttEngine: engine, sttModelPath: modelPath,
          setSetupGuideState: (value) => { result.state = value; },
        }),
      },
    },
    "./appText": { normalizeSttEngine: (value) => value },
  };
  await load(mocks).openSetupGuideIfNeeded();
  return result;
}

function load(mocks) {
  const module = { exports: {} };
  vm.runInNewContext(source, { module, exports: module.exports, require: (id) => mocks[id] ?? {}, console: { warn() {} } });
  return module.exports;
}

test("startup state table", async () => {
  const cases = [
    [{ key: true }, "done", false],
    [{}, "inProgress", true],
    [{ state: "inProgress" }, "inProgress", true],
    [{ state: "inProgress", key: true }, "inProgress", false],
    [{ state: "done" }, "done", false],
    [{ fail: true }, "undecided", false],
    [{ state: "inProgress", fail: true }, "inProgress", false],
  ];
  for (const [input, state, opened] of cases) {
    assert.deepEqual(await startup(input), { state, opened }, JSON.stringify(input));
  }
  const models = [{ installed: true, modelPath: "a" }];
  assert.equal((await startup({ engine: "senseVoice", modelPath: "a", models })).opened, false);
  assert.equal((await startup({ engine: "senseVoice", modelPath: "b", models })).opened, true);
});

test("only dictated text completes the practice step", () => {
  let time = 0;
  const detector = load({}).createDictationDetector(() => time);
  const dictate = (between = () => {}, focused = true, text = "hello") => {
    detector.transcript(text, focused);
    between();
    return detector.change("hello");
  };
  assert.equal(detector.change("typed or pasted"), false);
  assert.equal(dictate(), true);
  assert.equal(dictate(() => ["ControlLeft", "KeyV", ""].forEach((code) => detector.keyDown(code))), true);
  assert.equal(dictate(() => {}, false), false);
  assert.equal(dictate(() => {}, true, "  "), false);
  assert.equal(dictate(() => detector.keyDown("KeyA")), false);
  assert.equal(dictate(() => detector.blur()), false);
  assert.equal(dictate(() => { time += 120_000; }), false);
});
