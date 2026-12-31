import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const SHA_PATTERN = /^[0-9a-f]{40}$/;

export function checkWorkflowActions(root) {
  const workflowDir = resolve(root, ".github/workflows");
  const entries = readdirSync(workflowDir, { withFileTypes: true })
    .filter((entry) => entry.isFile() && /\.ya?ml$/.test(entry.name))
    .map((entry) => entry.name)
    .sort();
  const violations = [];
  let checked = 0;
  for (const name of entries) {
    const path = resolve(workflowDir, name);
    const lines = readFileSync(path, "utf8").split(/\r?\n/);
    for (const [index, line] of lines.entries()) {
      const trimmed = line.trim();
      if (trimmed.startsWith("#")) continue;
      const match = trimmed.match(/^(?:-\s+)?uses:\s*(["']?)([^\s"'#]+)\1/);
      if (!match) continue;
      const reference = match[2];
      if (reference.startsWith("./")) continue;
      checked += 1;
      const at = reference.lastIndexOf("@");
      if (at <= 0 || !SHA_PATTERN.test(reference.slice(at + 1))) {
        violations.push(
          `.github/workflows/${name}:${index + 1}: ${reference} must be pinned to a full 40-character commit SHA`,
        );
      }
    }
  }
  return { checked, violations };
}

if (import.meta.main) {
  const root = resolve(import.meta.dirname, "..");
  const result = checkWorkflowActions(root);
  if (result.violations.length > 0) {
    console.error("GitHub Actions references are not pinned to commit SHAs:");
    for (const violation of result.violations) console.error(`  ${violation}`);
    process.exit(1);
  }
  console.log(
    `Workflow actions OK (${result.checked} third-party actions across .github/workflows, all pinned to 40-character SHAs).`,
  );
}
