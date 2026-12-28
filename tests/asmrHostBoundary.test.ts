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

/** 不认类型名的宿主文件：能不能播放和图标看文件格式，量词、编号字段、封面文件夹和查询结果的叫法由清单声明。 */
const kindNeutralFiles = [
  "src-nana/src/shell/files_view/cards.rs",
  "src-nana/src/shell/files_view/group_detail.rs",
  "src-nana/src/shell/files_view/groups.rs",
  "src-nana/src/shell/files_view/header.rs",
  "src-nana/src/shell/files_view/timeline.rs",
  "src-nana/src/shell/image_view/neighbors.rs",
  "src-nana/src/shell/inspect_search_view/presenter.rs",
  "src-nana/src/shell/library_kind.rs",
  "src-nana/src/shell/library_views.rs",
  "src-nana/src/shell/library_views/reduce.rs",
  "src-nana/src/shell/library_views/words.rs",
  "src-nana/src/shell/lookup/wording.rs",
  "src-nana/src/shell/media_formats.rs",
  "src-backend/src/services/audio_tags.rs",
  "src-backend/src/services/repository/asset_kind.rs",
  "src-backend/src/services/repository/facade/thumbnails.rs",
  "src-backend/src/services/repository/thumbnail.rs",
];

/** 只有某一种类型才有的元数据字段，不管写在哪种引号里。 */
const kindFields = /\b(work(Root|Id|Title)|circle|voiceActors|asmrEntryKind|lyricStatus|fansubGroup|bangumiId)\b/;

/** 写死的量词：`"首"`、`"张专辑"`、`"{count} 首"`、`"{count} 部作品"`。「本机」「集合」「位置」这些不算。 */
const countingWords = /["'][首张位台套部本集话轨卷册](["']|作品|专辑|系列)|\}\s*[首张位台套部本集话轨卷册](?![地机页分次置身周件合数题])/;

/** 写在文件末尾的测试拿真的清单当样本，不算实现。Windows 上检出的文件换行是 `\r\n`。 */
function implementation(file: string): string {
  return readFileSync(file, "utf-8").split(/#\[cfg\(test\)\]\r?\nmod \w+ \{/)[0];
}

/** `library-*` 插件声明的全部类型编号。 */
function declaredKinds(): string[] {
  const root = resolve("External/Plugins");
  return readdirSync(root)
    .filter((name) => name.startsWith("library-"))
    .map((name) => JSON.parse(readFileSync(join(root, name, "manifest.json"), "utf-8")).contributes.libraryKind.id);
}

function violations(files: string[], patterns: RegExp[]): string[] {
  return files.flatMap((file) => {
    const text = implementation(file);
    return patterns
      .filter((pattern) => pattern.test(text))
      .map((pattern) => `${relative(resolve("."), file)}: ${pattern}`);
  });
}

/**
 * ASMR 的识别、元数据和查询都在插件里（parser-asmr-folder、provider-dlsite、provider-asmr-one、library-asmr），
 * 领域服务和宿主的补全、同组列表、搜索快捷方式、文件卡片摘要、类型视图都不认识这个库类型。
 */
describe("library kind host boundary", () => {
  it("keeps ASMR-specific implementation out of the domain backend and the shared panels", () => {
    const files = [
      ...scanSourceFiles(resolve("src-backend/src"), [".rs"]),
      ...["completion", "group_list", "library_kind", "library_summary", "library_views", "inspect_shortcuts", "inspect_search_view", "files_view"].flatMap((name) => [
        ...[resolve(`src-nana/src/shell/${name}.rs`)].filter((file) => statSync(file, { throwIfNoEntry: false })),
        ...scanSourceFiles(resolve("src-nana/src/shell", name), [".rs"]),
      ]),
    ].filter((file) => !/[\\/]tests(\.rs|[\\/])/.test(file));

    expect(files.length).toBeGreaterThan(0);
    expect(violations(files, forbiddenPatterns)).toEqual([]);
  });

  it("keeps kind names and one kind's fields out of playback, cover and counting code", () => {
    const kinds = declaredKinds();
    expect(kinds).toEqual(expect.arrayContaining(["audio", "video", "anime", "image", "asmr"]));
    const patterns = [...kinds.map((kind) => new RegExp(`["']${kind}["']`)), kindFields, countingWords];
    // 这些都是真的写过的，拦不住就是上面的正则写错了。
    for (const sample of [
      'matches!(kind, "audio" | "asmr")',
      'format!("{count} 首")',
      'format!("{count}轨")',
      '=> "张专辑"',
      'return format!("{count} 部作品")',
      '"camera" | "lens" => "台"',
      "AND key = 'workRoot'",
      'work_text("workId")',
    ]) {
      expect(patterns.some((pattern) => pattern.test(sample)), sample).toBe(true);
    }
    for (const sample of ['"集合"', '"本机"', '"首页"', 'format!("{name} 位置")']) {
      expect(countingWords.test(sample), sample).toBe(false);
    }
    expect(violations(kindNeutralFiles.map((file) => resolve(file)), patterns)).toEqual([]);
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
