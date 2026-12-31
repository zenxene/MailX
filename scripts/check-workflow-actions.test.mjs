import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test } from "bun:test";
import { checkWorkflowActions } from "./check-workflow-actions.mjs";

function withWorkflow(content) {
  const root = mkdtempSync(join(tmpdir(), "mailx-actions-check-"));
  mkdirSync(join(root, ".github/workflows"), { recursive: true });
  writeFileSync(join(root, ".github/workflows/ci.yml"), content);
  return checkWorkflowActions(root);
}

test("accepts full SHAs, local actions and comments", () => {
  const result = withWorkflow(`
    on: push
    jobs:
      check:
        steps:
          - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7
          - uses: ./local-action
          # - uses: actions/setup-node@v4
  `);
  expect(result.violations).toEqual([]);
  expect(result.checked).toBe(1);
});

test("rejects tags, branches and short SHAs", () => {
  const result = withWorkflow(`
    on: push
    jobs:
      check:
        steps:
          - uses: actions/checkout@v7
          - uses: actions/setup-node@main
          - uses: actions/cache@3d3c42e5
          - uses: "oven-sh/setup-bun@0c5077e51419868618aeaa5fe8019c62421857d6"
  `);
  expect(result.checked).toBe(4);
  expect(result.violations).toHaveLength(3);
  expect(result.violations.join("\n")).toContain("actions/checkout@v7");
  expect(result.violations.join("\n")).toContain("actions/setup-node@main");
  expect(result.violations.join("\n")).toContain("actions/cache@3d3c42e5");
});
