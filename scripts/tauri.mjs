import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const command = args[0];

function run(cmd, cmdArgs, options = {}) {
  const result = spawnSync(cmd, cmdArgs, { cwd: root, stdio: "inherit", ...options });
  if (result.error) {
    console.error(`${cmd} 실행 실패: ${result.error.message}`);
    process.exit(1);
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
  return result;
}

function hostTriple() {
  const result = spawnSync("rustc", ["-vV"], { cwd: root, encoding: "utf8" });
  const match = result.status === 0 && /^host: (.+)$/m.exec(result.stdout);
  if (!match) {
    console.error("rustc -vV에서 host target을 읽지 못했습니다.");
    process.exit(result.status || 1);
  }
  return match[1].trim();
}

let finalArgs = args;
if (command === "build") {
  const debug = args.includes("--debug");
  const profile = debug ? "debug" : "release";
  run("cargo", ["build", ...(debug ? [] : ["--release"]), "-p", "ssh-jumper-helper"]);
  const dest = join(root, "src-tauri", "binaries", `ssh-jumper-helper-${hostTriple()}`);
  try {
    mkdirSync(dirname(dest), { recursive: true });
    copyFileSync(join(root, "target", profile, "ssh-jumper-helper"), dest);
  } catch (error) {
    console.error(`헬퍼 복사 실패: ${error.message}`);
    process.exit(1);
  }
  finalArgs = [...args, "--config", "src-tauri/tauri.bundle.conf.json"];
} else if (command === "dev") {
  run("cargo", ["build", "-p", "ssh-jumper-helper"]);
}

const cli = join(root, "node_modules", "@tauri-apps", "cli", "tauri.js");
run(process.execPath, [cli, ...finalArgs]);
