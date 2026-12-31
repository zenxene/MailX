import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const OSV_BATCH_URL = "https://api.osv.dev/v1/querybatch";
const OSV_VULN_URL = "https://api.osv.dev/v1/vulns/";
const FAILING_SEVERITIES = new Set(["HIGH", "CRITICAL"]);

export function stripJsonTrailingCommas(source) {
  let out = "";
  let inString = false;
  let escaped = false;
  for (let i = 0; i < source.length; i += 1) {
    const ch = source[i];
    if (inString) {
      out += ch;
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      continue;
    }
    if (ch === ",") {
      let j = i + 1;
      while (j < source.length && /\s/.test(source[j])) j += 1;
      if (source[j] === "}" || source[j] === "]") continue;
    }
    out += ch;
  }
  return out;
}

export function parseCargoLock(source) {
  const packages = [];
  for (const block of source.split("[[package]]").slice(1)) {
    const name = block.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
    const version = block.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
    if (!name || !version) continue;
    if (!/^source\s*=\s*"registry\+/m.test(block)) continue;
    packages.push({ ecosystem: "crates.io", name, version });
  }
  return packages;
}

export function parseBunLock(source) {
  const parsed = JSON.parse(stripJsonTrailingCommas(source));
  const packages = new Map();
  for (const [key, value] of Object.entries(parsed.packages ?? {})) {
    if (!Array.isArray(value) || typeof value[0] !== "string") continue;
    const at = value[0].lastIndexOf("@");
    if (at <= 0) continue;
    const name = value[0].slice(0, at);
    const version = value[0].slice(at + 1);
    if (!name || !version || name.includes(" ") || version.includes(" ")) continue;
    packages.set(`${name}@${version}`, { ecosystem: "npm", name, version });
  }
  return [...packages.values()];
}

function cvssV3BaseScore(vector) {
  if (typeof vector !== "string" || !vector.startsWith("CVSS:3.")) return null;
  const metrics = Object.fromEntries(
    vector
      .split("/")
      .slice(1)
      .map((part) => part.split(":"))
      .filter((pair) => pair.length === 2),
  );
  const av = { N: 0.85, A: 0.62, L: 0.55, P: 0.2 }[metrics.AV];
  const ac = { L: 0.77, H: 0.44 }[metrics.AC];
  const scopeChanged = metrics.S === "C";
  const prTable = scopeChanged
    ? { N: 0.85, L: 0.68, H: 0.5 }
    : { N: 0.85, L: 0.62, H: 0.27 };
  const pr = prTable[metrics.PR];
  const ui = { N: 0.85, R: 0.62 }[metrics.UI];
  const cia = { H: 0.56, L: 0.22, N: 0 }[metrics.C];
  if ([av, ac, pr, ui, cia].some((value) => value === undefined)) return null;
  const mapCia = (key) => ({ H: 0.56, L: 0.22, N: 0 }[metrics[key]] ?? 0);
  const iss = 1 - (1 - mapCia("C")) * (1 - mapCia("I")) * (1 - mapCia("A"));
  const impact = scopeChanged
    ? 7.52 * (iss - 0.029) - 3.25 * Math.pow(iss - 0.02, 15)
    : 6.42 * iss;
  if (impact <= 0) return 0;
  const exploitability = 8.22 * av * ac * pr * ui;
  const raw = scopeChanged
    ? Math.min(1.08 * (impact + exploitability), 10)
    : Math.min(impact + exploitability, 10);
  return Math.ceil(raw * 10) / 10;
}

function severityFromScore(score) {
  if (score === null) return null;
  if (score >= 9) return "CRITICAL";
  if (score >= 7) return "HIGH";
  if (score >= 4) return "MODERATE";
  if (score > 0) return "LOW";
  return "NONE";
}

export function severityOf(vulnerability) {
  const candidates = [
    vulnerability.database_specific?.severity,
    ...(vulnerability.affected ?? []).map((entry) => entry.database_specific?.severity),
  ];
  for (const candidate of candidates) {
    if (typeof candidate === "string" && candidate.trim()) {
      return candidate.trim().toUpperCase();
    }
  }
  const vectors = [
    ...(vulnerability.severity ?? []).map((entry) => entry.score),
    ...(vulnerability.affected ?? []).map((entry) => entry.database_specific?.cvss),
  ];
  let bestScore = null;
  for (const vector of vectors) {
    const score = cvssV3BaseScore(vector);
    if (score !== null && (bestScore === null || score > bestScore)) bestScore = score;
  }
  const scored = severityFromScore(bestScore);
  if (scored) return scored;
  const informational = (vulnerability.affected ?? [])
    .map((entry) => entry.database_specific?.informational)
    .find(Boolean);
  if (typeof informational === "string") return `INFORMATIONAL:${informational.toUpperCase()}`;
  return "UNKNOWN";
}

export async function checkDependencyAdvisories({
  root,
  fetchImpl = fetch,
  chunkSize = 500,
}) {
  const cargo = parseCargoLock(readFileSync(resolve(root, "Cargo.lock"), "utf8"));
  const npm = parseBunLock(readFileSync(resolve(root, "bun.lock"), "utf8"));
  const packages = [...cargo, ...npm];
  const hits = [];

  for (let start = 0; start < packages.length; start += chunkSize) {
    const chunk = packages.slice(start, start + chunkSize);
    const response = await fetchImpl(OSV_BATCH_URL, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        queries: chunk.map((pkg) => ({
          package: { ecosystem: pkg.ecosystem, name: pkg.name },
          version: pkg.version,
        })),
      }),
    });
    if (!response.ok) {
      throw new Error(`OSV querybatch failed with HTTP ${response.status}`);
    }
    const payload = await response.json();
    const results = payload.results ?? [];
    for (const [index, result] of results.entries()) {
      for (const hit of result.vulns ?? []) {
        hits.push({ package: chunk[index], id: hit.id });
      }
    }
  }

  const details = new Map();
  const advisories = [];
  for (const hit of hits) {
    let vulnerability = details.get(hit.id);
    if (!vulnerability) {
      const response = await fetchImpl(`${OSV_VULN_URL}${hit.id}`);
      if (!response.ok) {
        throw new Error(`OSV vuln lookup failed for ${hit.id}: HTTP ${response.status}`);
      }
      vulnerability = await response.json();
      details.set(hit.id, vulnerability);
    }
    const severity = severityOf(vulnerability);
    advisories.push({ ...hit, severity, summary: vulnerability.summary ?? "" });
  }

  advisories.sort((a, b) => `${a.package.name}@${a.id}`.localeCompare(`${b.package.name}@${b.id}`));
  return {
    packagesChecked: packages.length,
    cargoPackages: cargo.length,
    npmPackages: npm.length,
    advisories,
    failing: advisories.filter((advisory) => FAILING_SEVERITIES.has(advisory.severity)),
  };
}

if (import.meta.main) {
  const root = resolve(import.meta.dirname, "..");
  try {
    const result = await checkDependencyAdvisories({ root });
    if (result.advisories.length > 0) {
      console.error("Dependency advisories found:");
      for (const advisory of result.advisories) {
        console.error(
          `  [${advisory.severity}] ${advisory.package.ecosystem} ${advisory.package.name}@${advisory.package.version} ${advisory.id}: ${advisory.summary}`,
        );
      }
    }
    if (result.failing.length > 0) {
      console.error(
        `Dependency advisory scan FAILED (${result.failing.length} high/critical advisories).`,
      );
      process.exit(1);
    }
    console.log(
      `Dependency advisory scan OK (${result.cargoPackages} Cargo packages and ${result.npmPackages} npm packages checked; ${result.advisories.length} non-blocking advisories).`,
    );
  } catch (error) {
    console.error(`Dependency advisory scan FAILED: ${error.message}`);
    process.exit(1);
  }
}
