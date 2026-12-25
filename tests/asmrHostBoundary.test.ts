import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const forbiddenPatterns = [
  /\basmr\b/i,
  /\bRJ\d{6,8}\b/,
  /\brjCode\b/,
  /\bDLsite\b/i,
  /\basmr-one\b/i,
  /\bASMR One\b/i,
  /lookup_asmr/i,
];

/**
 * ASMR 的识别、元数据和查询都在插件里（parser-asmr-folder、provider-dlsite、provider-asmr-one、library-asmr），
 * 领域服务和宿主的补全、同组列表、搜索快捷方式、文件卡片摘要都不认识这个库类型。
 */
describe("ASMR host boundary", () => {
  it("keeps ASMR-specific implementation out of the domain backend and the shared panels", () => {
    const files = [
      ...scanSourceFiles(resolve("src-backend/src"), [".rs"]),
      ...["completion", "group_list", "library_summary", "inspect_shortcuts", "inspect_search_view", "files_view/board", "files_view/cards"].flatMap((name) => [
        ...[resolve(`src-nana/src/shell/${name}.rs`)].filter((file) => statSync(file, { throwIfNoEntry: false })),
        ...scanSourceFiles(resolve("src-nana/src/shell", name), [".rs"]),
      ]),
    ].filter((file) => !/[\\/]tests(\.rs|[\\/])/.test(file));
    const violations = files.flatMap((file) => {
      // 写在文件末尾的测试拿真的清单当样本，不算实现。
      const text = readFileSync(file, "utf-8").split("#[cfg(test)]\nmod tests {")[0];
      return forbiddenPatterns
        .filter((pattern) => pattern.test(text))
        .map((pattern) => `${relative(resolve("."), file)}: ${pattern}`);
    });

    expect(files.length).toBeGreaterThan(0);
    expect(violations).toEqual([]);
  });
});

function scanSourceFiles(root: string, extensions: string[]): string[] {
  if (!statSync(root, { throwIfNoEntry: false })?.isDirectory()) return [];
  return readdirSync(root, { withFileTypes: true }).flatMap((entry) => {
    const path = join(root, entry.name);
    if (entry.isDirectory()) return scanSourceFiles(path, extensions);
    return extensions.some((extension) => entry.name.endsWith(extension)) ? [path] : [];
  });
}
