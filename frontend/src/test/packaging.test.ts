import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, beforeEach, expect, it } from "vitest";

const root = resolve(import.meta.dirname, "../../..");
let dir: string;
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "workbench-packaging-"));
});
afterEach(() => rmSync(dir, { force: true, recursive: true }));

it("excludes agent files from source archives even with mixed case", () => {
  const git = (...args: string[]) => execFileSync("git", ["-C", dir, ...args], { encoding: "utf8" }).trim();
  mkdirSync(join(dir, "nested", "deep"), { recursive: true });
  copyFileSync(join(root, ".gitattributes"), join(dir, ".gitattributes"));
  for (const name of ["AGENTS.md", "nested/agents.MD", "nested/deep/AgEnTs.mD", "nested/keep.txt"]) {
    writeFileSync(join(dir, name), "fixture");
  }
  git("init", "-q");
  git("add", "-f", ".");
  const tree = git("write-tree");
  for (const format of ["zip", "tar"]) {
    const archive = join(dir, "source." + format);
    git("archive", "--format=" + format, "-o", archive, tree);
    const names = execFileSync("tar.exe", ["-tf", archive], { encoding: "utf8" });
    expect(names).toContain("nested/keep.txt");
    expect(names).not.toMatch(/agents\.md/i);
  }
});

it("keeps application data by default during uninstall", () => {
  const script = readFileSync(join(root, "packaging/windows/installer.iss"), "utf8");
  expect(script).toContain("procedure CurUninstallStepChanged");
  expect(script).toContain("MB_YESNO or MB_DEFBUTTON2, IDNO");
  expect(script).toContain("ExpandConstant('{localappdata}\\DBA Workbench')");
  expect(script).toContain("DelTree(DataDirectory, True, True, True)");
  expect(script).toContain("数据库、密码保险箱恢复密钥、日志和目录授权配置");
});

it("requires a unique changelog entry and only includes requested assets", () => {
  const input = join(dir, "changes.md");
  const output = join(dir, "notes.md");
  const entry = "## 2.0.0 - 2026-10-25\n\n新版本功能\n";
  function notes(content: string, ...args: string[]) {
    writeFileSync(input, content);
    execFileSync(
      "pwsh",
      [
        "-NoProfile",
        "-File",
        join(root, "tools/release-notes.ps1"),
        "-Version",
        "v2.0.0",
        "-Repository",
        "owner/repo",
        "-OutputPath",
        output,
        "-Changelog",
        input,
        ...args,
      ],
      { stdio: "pipe" },
    );
    return readFileSync(output, "utf8");
  }
  const result = notes(entry + "\n## 1.0.0 - 2026-10-20\n\n旧版本功能\n", "-Sha256", "ab".repeat(32));
  expect(result).toContain("新版本功能");
  expect(result).not.toContain("旧版本功能");
  expect(result).toContain("releases/download/v2.0.0/DBA-Workbench-Setup-2.0.0-x64.exe.sha256");
  expect(result).toContain("AB".repeat(32));
  expect(notes(entry, "-NoAssets")).not.toContain("releases/download/");
  for (const invalid of [entry + entry, entry.split("\n")[0], "## 1.0.0 - 2026-10-20\n旧版本"]) {
    expect(() => notes(invalid)).toThrow();
  }
  expect(() => notes(entry, "-Sha256", "invalid")).toThrow();
}, 30000);
