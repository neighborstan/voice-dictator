import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { test } from "node:test";

const windowsTest = process.platform === "win32" ? test : test.skip;
const portableName = "Voice Dictator-1.2.3-win-x64-Portable.exe";
const config = JSON.stringify({ version: "1.2.3" });
const release = "release\\voice-dictator.exe";

function fixture(t, previous = false) {
  const temp = fs.realpathSync(tmpdir());
  const prefix = "voice-dictator build & test-";
  const root = fs.mkdtempSync(join(temp, prefix));
  t.after(() => {
    const resolved = fs.realpathSync(root);
    assert.equal(dirname(resolved), temp);
    assert.ok(basename(resolved).startsWith(prefix));
    assert.equal(resolved, root);
    fs.rmSync(resolved, { recursive: true, maxRetries: 3 });
  });

  const dist = join(root, "dist");
  const dest = join(dist, portableName);
  if (previous) {
    fs.mkdirSync(dist);
    fs.writeFileSync(dest, "previous");
  }
  const source = join(root, "src-tauri", "target", release);
  const vc = join(root, "Microsoft Visual Studio/2022/BuildTools/VC/Auxiliary/Build");
  fs.mkdirSync(vc, { recursive: true });
  fs.mkdirSync(dirname(source), { recursive: true });
  fs.mkdirSync(join(root, "scripts"));
  for (const file of ["build.bat", "scripts/build-portable.mjs"]) {
    fs.copyFileSync(new URL("../" + file, import.meta.url), join(root, file));
  }

  function run({ msvc = 0, json = config, npm = "write", success = false, target } = {}) {
    fs.writeFileSync(join(root, "src-tauri/tauri.conf.json"), json);
    fs.writeFileSync(join(vc, "vcvars64.bat"), `@set "MOCK_MSVC=1"\r\n@exit /b ${msvc}\r\n`);
    fs.writeFileSync(join(root, "npm.cmd"), [
      "@echo off",
      ">>calls.txt echo %MOCK_MSVC% %*",
      npm === "write" ? `>"%CARGO_TARGET_DIR%\\${release}" echo new` : "",
      npm === "fail" ? "exit /b 42" : "exit /b 0",
    ].join("\r\n"));

    const { SystemRoot, ComSpec, PATHEXT } = process.env;
    const result = spawnSync(ComSpec, ["/d", "/c", "build.bat"], {
      cwd: root, encoding: "utf8", windowsHide: true, timeout: 15_000,
      env: {
        SystemRoot, ComSpec, PATHEXT, USERPROFILE: root, APP_VERSION: "9.9.9",
        "ProgramFiles(x86)": root,
        CARGO_TARGET_DIR: target,
        PATH: [root, dirname(process.execPath), join(SystemRoot, "System32")].join(";"),
      },
    });
    assert.ifError(result.error);
    const log = result.stdout + result.stderr;
    assert.equal(result.signal, null, log);
    assert.equal(result.status === 0, success, log);
    assert.equal(log.includes("Build complete"), success, log);
    const calls = join(root, "calls.txt");
    assert.equal(fs.existsSync(calls), npm !== "skip", log);
    if (npm !== "skip") {
      assert.equal(fs.readFileSync(calls, "utf8").trim(), "1 run tauri build -- --no-bundle", log);
    }
  }

  return { root, dist, dest, source, run };
}

windowsTest("MSVC failure stops the build before npm", (t) => {
  const { dist, run } = fixture(t);
  run({ msvc: 1, npm: "skip" });
  assert.ok(!fs.existsSync(dist));
});

for (const json of [
  "{",
  "{}",
  JSON.stringify({ version: "../invalid" }),
  JSON.stringify({ version: "1.0.0-." }),
]) {
  windowsTest(`invalid config ${json} cannot reuse APP_VERSION`, (t) => {
    const { dist, run } = fixture(t);
    run({ json, npm: "skip" });
    assert.ok(!fs.existsSync(dist));
  });
}

windowsTest("prerelease and build metadata are preserved in the file name", (t) => {
  const { dist, run } = fixture(t);
  const version = "1.2.3-rc.2+build.5";
  run({ json: JSON.stringify({ version }), success: true });
  assert.deepEqual(fs.readdirSync(dist), [`Voice Dictator-${version}-win-x64-Portable.exe`]);
});

windowsTest("a custom Cargo directory takes precedence over a stale default exe", (t) => {
  const { root, dest, source, run } = fixture(t);
  const target = join(root, "custom cargo");
  fs.mkdirSync(join(target, "release"), { recursive: true });
  fs.writeFileSync(source, "stale");
  run({ target, success: true });
  assert.equal(fs.readFileSync(source, "utf8"), "stale");
  assert.equal(fs.readFileSync(dest, "utf8"), "new\r\n");
});

windowsTest("missing output in the custom Cargo directory cannot fall back to a stale exe", (t) => {
  const { root, dist, source, run } = fixture(t);
  fs.writeFileSync(source, "stale");
  run({ target: join(root, "custom cargo"), npm: "missing" });
  assert.ok(!fs.existsSync(dist));
});

for (const previous of [false, true]) {
  windowsTest(`npm failure never publishes a stale exe (previous copy: ${previous})`, (t) => {
    const { source, dist, dest, run } = fixture(t, previous);
    fs.writeFileSync(source, "stale");
    run({ npm: "fail" });
    if (previous) assert.equal(fs.readFileSync(dest, "utf8"), "previous");
    else assert.ok(!fs.existsSync(dist));
  });

  windowsTest(`successful build ${previous ? "replaces" : "creates"} the versioned exe`, (t) => {
    const { source, dist, dest, run } = fixture(t, previous);
    run({ success: true });
    assert.deepEqual(fs.readdirSync(dist), [portableName]);
    assert.equal(fs.readFileSync(source, "utf8"), "new\r\n");
    assert.deepEqual(fs.readFileSync(dest), fs.readFileSync(source));
  });
}

windowsTest("npm success without an exe does not create dist", (t) => {
  const { dist, run } = fixture(t);
  run({ npm: "missing" });
  assert.ok(!fs.existsSync(dist));
});

windowsTest("empty build output does not replace the previous portable exe", (t) => {
  const { source, dest, run } = fixture(t, true);
  fs.writeFileSync(source, "");
  run({ npm: "missing" });
  assert.equal(fs.readFileSync(dest, "utf8"), "previous");
});

windowsTest("a file blocking dist is preserved", (t) => {
  const { dist, run } = fixture(t);
  fs.writeFileSync(dist, "blocked");
  run();
  assert.equal(fs.readFileSync(dist, "utf8"), "blocked");
});

windowsTest("a directory blocking replacement stays empty and no temporary files remain", (t) => {
  const { dist, dest, run } = fixture(t);
  fs.mkdirSync(dest, { recursive: true });
  run();
  assert.deepEqual(fs.readdirSync(dist), [portableName]);
  assert.deepEqual(fs.readdirSync(dest), []);
});
