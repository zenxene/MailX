import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import vm from "node:vm";
import { expect, test } from "bun:test";

const guardSource = readFileSync(
  resolve(import.meta.dirname, "../desktop/src/subframe_guard.js"),
  "utf8",
);

test("removes IPC bridge members in body subframes before freezing", () => {
  const window = {
    location: { protocol: "mailx-body:", hostname: "localhost" },
    top: null,
    __TAURI__: { core: { invoke() {} } },
    __TAURI_IIFE__: {},
    __TAURI_INTERNALS__: {
      invoke() {},
      postMessage() {},
      transformCallback() {},
      plugins: { fs: { readFile() {} } },
    },
    ipc: { postMessage() {} },
  };
  window.top = {};
  vm.runInNewContext(guardSource, { window });
  expect(window.__TAURI__).toBeUndefined();
  expect(window.__TAURI_IIFE__).toBeUndefined();
  expect(window.ipc).toBeUndefined();
  expect(window.__TAURI_INTERNALS__.invoke).toBeUndefined();
  expect(window.__TAURI_INTERNALS__.postMessage).toBeUndefined();
  expect(window.__TAURI_INTERNALS__.plugins).toBeUndefined();
  expect(Object.isFrozen(window.__TAURI_INTERNALS__)).toBe(true);
  expect(() => {
    window.__TAURI_INTERNALS__.invoke = () => {};
  }).toThrow();
});

test("leaves trusted top-level app windows untouched", () => {
  const window = {
    location: { protocol: "tauri:", hostname: "localhost" },
    __TAURI_INTERNALS__: { invoke() {} },
  };
  window.top = window;
  vm.runInNewContext(guardSource, { window });
  expect(typeof window.__TAURI_INTERNALS__.invoke).toBe("function");
  expect(Object.isFrozen(window.__TAURI_INTERNALS__)).toBe(false);
});
