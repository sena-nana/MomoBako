// 检查 Cargo.lock 里每个 Git 依赖的提交都在上游默认分支的历史里。
// 不在的提交（上游改写历史后留下的）迟早会被清理，到时候没有缓存的机器就拉不下来。
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

/** 允许停在非默认分支上的仓库和原因。提交仍要在某个分支或标签上。 */
const BRANCH_ALLOWED: Record<string, string> = {
  "https://github.com/sena-nana/accesskit": "NanaUI 带进来的，等 AccessKit/accesskit#816 合并",
};

/** 提交在上游的位置：默认分支、别的分支或标签、哪里都不在。 */
export type Placement = "default" | "branch" | "orphan";

export interface GitDependency {
  url: string;
  rev: string;
}

/** 从 Cargo.lock 文本里取出 Git 依赖，同一仓库的同一提交只留一条。 */
export function gitDependencies(lock: string): GitDependency[] {
  const found = new Map<string, GitDependency>();
  for (const line of lock.split(/\r?\n/)) {
    if (!line.startsWith('source = "git+')) continue;
    const match = /^source = "git\+([^?#"]+)(?:\?[^#"]*)?#([0-9a-f]{40})"$/.exec(line);
    // 认不出的写法不能当成没有，否则检查会悄悄漏掉它。
    if (!match) throw new Error(`认不出的 Git 依赖：${line}`);
    const [, url, rev] = match;
    found.set(`${url}#${rev}`, { url, rev });
  }
  return [...found.values()];
}

/** 跑一条 git 命令，返回退出码；起不来或被信号打断时抛错。 */
function git(args: string[]): number {
  const result = spawnSync("git", args, { stdio: ["ignore", "ignore", "inherit"] });
  if (result.status === null) {
    throw new Error(`git ${args[0]} 没有正常结束：${result.error?.message ?? result.signal}`);
  }
  return result.status;
}

/** 克隆提交历史。上游偶尔连不上，最多试三次。 */
function clone(url: string, directory: string): void {
  const args = ["clone", "--quiet", "--bare", "--filter=tree:0", url, directory];
  for (let attempt = 1; attempt <= 3; attempt += 1) {
    if (git(args) === 0) return;
    console.error(`克隆失败（第 ${attempt} 次）：${url}`);
  }
  throw new Error(`克隆失败：${url}`);
}

/** 从 `from` 出发的历史里有没有 `rev`。 */
function inHistory(directory: string, from: string, rev: string): boolean {
  const history = spawnSync("git", ["-C", directory, "rev-list", from], {
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (history.status !== 0) {
    throw new Error(`读不出历史：${history.error?.message ?? history.stderr}`);
  }
  return history.stdout.split("\n").includes(rev);
}

/** 查提交在上游的位置。只取提交历史，不要目录树和文件。 */
export function placement({ url, rev }: GitDependency): Placement {
  const directory = mkdtempSync(join(tmpdir(), "momobako-git-deps-"));
  try {
    clone(url, directory);
    if (inHistory(directory, "HEAD", rev)) return "default";
    return inHistory(directory, "--all", rev) ? "branch" : "orphan";
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function main(): void {
  const lock = resolve(import.meta.dirname, "../Cargo.lock");
  const dependencies = gitDependencies(readFileSync(lock, "utf8"));
  let failed = false;
  for (const dependency of dependencies) {
    const place = placement(dependency);
    const reason = BRANCH_ALLOWED[dependency.url];
    const text = `${dependency.url} ${dependency.rev}`;
    if (place === "default") {
      console.log(`在默认分支上：${text}`);
    } else if (place === "branch" && reason) {
      console.log(`在别的分支上，已登记（${reason}）：${text}`);
    } else {
      failed = true;
      const where = place === "branch" ? "只在别的分支上" : "不在任何分支上";
      console.error(`${where}，请换成默认分支上的提交：${text}`);
    }
  }
  if (failed) process.exitCode = 1;
}

if (import.meta.main) main();
