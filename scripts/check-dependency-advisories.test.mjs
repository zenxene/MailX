import { expect, test } from "bun:test";
import {
  parseBunLock,
  parseCargoLock,
  severityOf,
  stripJsonTrailingCommas,
} from "./check-dependency-advisories.mjs";

test("strips trailing commas outside JSON strings", () => {
  expect(JSON.parse(stripJsonTrailingCommas('{"a": [1, 2,], "b": "x,}",}'))).toEqual({
    a: [1, 2],
    b: "x,}",
  });
});

test("parses registry packages from Cargo.lock", () => {
  const source = `
[[package]]
name = "workspace_crate"
version = "0.1.0"

[[package]]
name = "rustls-webpki"
version = "0.103.16"
source = "registry+https://github.com/rust-lang/crates.io-index"
`;
  expect(parseCargoLock(source)).toEqual([
    { ecosystem: "crates.io", name: "rustls-webpki", version: "0.103.16" },
  ]);
});

test("parses scoped packages from bun.lock", () => {
  const source = `{
    "lockfileVersion": 1,
    "packages": {
      "@scope/pkg": ["@scope/pkg@1.2.3", "", {}, "sha512-x"],
      "plain": ["plain@4.5.6", "", {}, "sha512-y"],
    },
  }`;
  expect(parseBunLock(source)).toEqual([
    { ecosystem: "npm", name: "@scope/pkg", version: "1.2.3" },
    { ecosystem: "npm", name: "plain", version: "4.5.6" },
  ]);
});

test("classifies GHSA severity and CVSS base scores", () => {
  expect(severityOf({ database_specific: { severity: "HIGH" } })).toBe("HIGH");
  expect(
    severityOf({
      severity: [{ type: "CVSS_V3", score: "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:H/I:N/A:N" }],
    }),
  ).toBe("MODERATE");
  expect(
    severityOf({
      affected: [{ database_specific: { cvss: "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H" } }],
    }),
  ).toBe("CRITICAL");
  expect(
    severityOf({
      affected: [{ database_specific: { informational: "unmaintained" } }],
    }),
  ).toBe("INFORMATIONAL:UNMAINTAINED");
});
