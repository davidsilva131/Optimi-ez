import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const committed = join(root, "ui", "styles.css");

const hash = (path) =>
  createHash("sha256")
    .update(readFileSync(path, "utf8").replace(/\r\n/g, "\n"))
    .digest("hex");

let cli;
try {
  const packagePath = createRequire(import.meta.url).resolve("@tailwindcss/cli/package.json");
  const { bin } = JSON.parse(readFileSync(packagePath, "utf8"));
  cli = join(dirname(packagePath), bin.tailwindcss);
} catch {
  console.error("Tailwind CSS CLI is not installed. Run npm install first.");
  process.exit(1);
}

if (!existsSync(committed)) {
  console.error("ui/styles.css is missing. Run npm run css:build and commit it.");
  process.exit(1);
}

const temporary = mkdtempSync(join(tmpdir(), "optimi-css-check-"));
const generated = join(temporary, "styles.css");

try {
  const build = spawnSync(
    process.execPath,
    [cli, "-i", join(root, "ui", "app.css"), "-o", generated],
    { cwd: root, stdio: "inherit" },
  );

  if (build.error) throw build.error;

  if (build.status !== 0) {
    process.exitCode = build.status ?? 1;
  } else {
    const committedHash = hash(committed);
    const generatedHash = hash(generated);

    if (committedHash === generatedHash) {
      console.log(`ui/styles.css is in sync (sha256 ${committedHash}).`);
    } else {
      console.error("ui/styles.css is out of sync with ui/app.css and the UI sources.");
      console.error(`  committed: ${committedHash}`);
      console.error(`  generated: ${generatedHash}`);
      console.error("Run npm run css:build and commit ui/styles.css.");
      process.exitCode = 1;
    }
  }
} finally {
  rmSync(temporary, { recursive: true, force: true });
}
