import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  constants,
  copyFileSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
} from "node:fs";
import { join, resolve } from "node:path";

const versionPattern = /^\d+\.\d+\.\d+(?:-[a-z0-9-]+(?:\.[a-z0-9-]+)*)?(?:\+[a-z0-9-]+(?:\.[a-z0-9-]+)*)?$/i;

function buildPortable() {
  console.log("[2/4] Reading version from tauri.conf.json...");
  const config = readFileSync("src-tauri/tauri.conf.json", "utf8");
  const { version } = JSON.parse(config.replace(/^\uFEFF/, ""));
  if (typeof version !== "string" || !versionPattern.test(version)) {
    throw new Error("Invalid version in src-tauri/tauri.conf.json");
  }

  console.log("[3/4] Building release " + version + " without an installer...");
  // Для сборки и копирования нужен один и тот же каталог, включая внешний кеш Cargo.
  const target = resolve("src-tauri", process.env.CARGO_TARGET_DIR || "target");
  execFileSync(
    process.env.ComSpec || "cmd.exe",
    ["/d", "/c", "npm.cmd", "run", "tauri", "build", "--", "--no-bundle"],
    { stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: target } },
  );

  const source = join(target, "release", "voice-dictator.exe");
  const exe = lstatSync(source);
  if (!exe.isFile() || !exe.size) {
    throw new Error("Expected a non-empty executable at " + source);
  }

  console.log("[4/4] Copying portable exe...");
  const output = resolve("dist", `Voice Dictator-${version}-win-x64-Portable.exe`);
  mkdirSync("dist", { recursive: true });

  // Меняем готовый файл только после полного копирования на тот же диск.
  const temporary = join("dist", `.portable-${randomUUID()}.tmp`);
  copyFileSync(source, temporary, constants.COPYFILE_EXCL);
  try {
    renameSync(temporary, output);
  } catch (error) {
    rmSync(temporary, { force: true });
    throw error;
  }

  console.log("=== Build complete ===");
  console.log("File:", output);
}

try {
  buildPortable();
} catch (error) {
  console.error("BUILD FAILED:", error.message);
  process.exitCode = 1;
}
