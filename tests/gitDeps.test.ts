// Git 依赖检查：从锁文件取依赖，以及用本地仓库判断提交在不在默认分支上。
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { gitDependencies, placement } from "../scripts/check-git-deps.ts";

const REV = "a".repeat(40);
const directories: string[] = [];

afterEach(() => {
  for (const directory of directories.splice(0)) rmSync(directory, { recursive: true, force: true });
});

describe("gitDependencies", () => {
  it("去掉重复的提交，跳过注册表依赖，认得没有查询串的写法", () => {
    const lock = [
      'source = "registry+https://github.com/rust-lang/crates.io-index"',
      `source = "git+https://example.com/a.git?rev=${REV}#${REV}"`,
      `source = "git+https://example.com/a.git?rev=${REV}#${REV}"`,
      `source = "git+https://example.com/b#${REV}"`,
    ].join("\r\n");
    expect(gitDependencies(lock)).toEqual([
      { url: "https://example.com/a.git", rev: REV },
      { url: "https://example.com/b", rev: REV },
    ]);
  });

  it("认不出的 Git 依赖直接报错", () => {
    expect(() => gitDependencies('source = "git+https://example.com/a#main"')).toThrow("认不出");
  });
});

describe("placement", () => {
  it("分得清默认分支、别的分支和孤立的提交", () => {
    const directory = mkdtempSync(join(tmpdir(), "momobako-git-deps-test-"));
    directories.push(directory);
    const git = (...args: string[]) =>
      execFileSync("git", ["-C", directory, ...args], { encoding: "utf8" }).trim();
    const commit = (message: string) => {
      git("commit", "-q", "--allow-empty", "-m", message);
      return git("rev-parse", "HEAD");
    };
    git("init", "-q", "-b", "main");
    git("config", "user.name", "test");
    git("config", "user.email", "test@example.com");
    git("config", "commit.gpgsign", "false");
    const first = commit("first");
    git("checkout", "-q", "-b", "side");
    const side = commit("side");
    git("checkout", "-q", "main");
    commit("second");
    git("checkout", "-q", "--detach");
    const orphan = commit("orphan");
    git("checkout", "-q", "main");
    const url = pathToFileURL(directory).href;
    expect(placement({ url, rev: first })).toBe("default");
    expect(placement({ url, rev: side })).toBe("branch");
    expect(placement({ url, rev: orphan })).toBe("orphan");
  });
});
