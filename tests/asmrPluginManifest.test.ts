import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

function readManifest<T = Record<string, unknown>>(pluginDir: string): T {
  return JSON.parse(readFileSync(resolve("External/Plugins", pluginDir, "manifest.json"), "utf-8")) as T;
}

describe("ASMR plugin contracts", () => {
  it("declares Kikoeru-equivalent ASMR library fields and views", () => {
    const manifest = readManifest<{
      pluginId: string;
      version: string;
      sdk: string;
      runtime: string;
      entry: Record<string, unknown>;
      optional: string[];
      contributes: {
        libraryExtension: {
          libraryKind: string;
          searchShortcuts: Array<{ id: string; label: string; metadataFilters: string }>;
        };
        libraryKind: {
          match: Array<{ extensions?: string[]; fields?: string[] }>;
          fields: string[];
          facets: string[];
          sortFields: string[];
          views: string[];
          recognition: Record<string, unknown>;
        };
      };
    }>("library-asmr");

    expect(manifest.pluginId).toBe("momobako.library.asmr");
    expect(manifest.version).toBe("0.3.0");
    expect(manifest.sdk).toBe("backend");
    expect(manifest.runtime).toBe("manifest-only");
    expect(manifest.entry).toEqual({});
    // 普通音频不能归进来：只认带作品编号的文件。
    expect(manifest.contributes.libraryKind.match).toHaveLength(1);
    expect(manifest.contributes.libraryKind.match[0].extensions).toContain("mp3");
    expect(manifest.contributes.libraryKind.match[0].fields).toEqual(["workId", "rjCode"]);
    // 筛什么、怎么排都写在清单里，宿主不认名字。
    expect(manifest.contributes.libraryExtension.libraryKind).toBe("asmr");
    const shortcuts = manifest.contributes.libraryExtension.searchShortcuts;
    expect(shortcuts.map((shortcut) => shortcut.id)).toEqual(["works", "lyrics", "continue", "random"]);
    for (const shortcut of shortcuts) {
      expect(shortcut.label).not.toBe("");
      expect(shortcut.metadataFilters).toContain("libraryKind=asmr");
    }
    expect(manifest.optional).toEqual(expect.arrayContaining([
      "momobako.parser.audio",
      "momobako.parser.asmr-folder",
      "momobako.service.provider.dlsite",
      "momobako.service.provider.asmr-one",
      "momobako.player.audio",
    ]));
    expect(manifest.optional).not.toEqual([]);
    expect(manifest.contributes.libraryKind.recognition).toMatchObject({
      folderPattern: "(?i)RJ\\d{6,8}",
      duplicatePolicy: "candidate-warning",
      nonMatchingFolderPolicy: "recurse",
    });
    expect(manifest.contributes.libraryKind.fields).toEqual(expect.arrayContaining([
      "workId",
      "rjCode",
      "circle",
      "voiceActors",
      "lyricStatus",
      "listeningStatus",
      "lastListenedAt",
    ]));
    expect(manifest.contributes.libraryKind.views.map((view: { id: string }) => view.id)).toEqual([
      "works",
      "circles",
      "voiceActors",
      "series",
      "recent",
      "missingMetadata",
    ]);
    expect(manifest.contributes.libraryKind.sortFields).toEqual(expect.arrayContaining([
      "releaseDate",
      "dlCount",
      "price",
      "rateAverage",
      "reviewCount",
    ]));
    expect(manifest.contributes.libraryKind.sortFields).not.toContain("random");
    expect(manifest.contributes.libraryKind).not.toHaveProperty("progress");
    expect(manifest.contributes.ui.items).toEqual([
      expect.objectContaining({ slot: "inspector", kinds: ["asmr"], label: "作品信息" }),
    ]);
  });

  it("declares ASMR folder parser and network providers as candidate-only plugins", () => {
    const parser = readManifest<{
      pluginId: string;
      enabled: boolean;
      sdk: string;
      runtime: string;
      entry: { backend: { library: string } };
      contributes: {
        metadataDefaults: { action: string; preserveExisting: boolean };
        parser: { candidateOnly: boolean; trackExtensions: string[]; lyricExtensions: string[] };
      };
    }>("parser-asmr-folder");
    const dlsite = readManifest<{
      pluginId: string;
      enabled: boolean;
      sdk: string;
      runtime: string;
      entry: { backend: { library: string } };
      requires: string[];
      contributes: {
        provider: {
          candidateOnly: boolean;
          manualTrigger: boolean;
          fields: string[];
          settings: Record<string, unknown>;
          lookup: { action: string };
        };
      };
    }>("service-provider-dlsite");
    const asmrOne = readManifest<{
      pluginId: string;
      enabled: boolean;
      sdk: string;
      runtime: string;
      entry: { backend: { library: string } };
      requires: string[];
      contributes: { provider: { candidateOnly: boolean; manualTrigger: boolean; fields: string[]; lookup: { action: string } } };
    }>("service-provider-asmr-one");

    expect(parser.pluginId).toBe("momobako.parser.asmr-folder");
    expect(parser.enabled).toBe(true);
    expect(parser.sdk).toBe("backend");
    expect(parser.runtime).toBe("native-dylib");
    expect(parser.entry.backend.library).toBe("momobako_parser_asmr_folder");
    expect(parser.contributes.metadataDefaults).toMatchObject({
      action: "metadata.defaults.batch",
      preserveExisting: true,
    });
    expect(parser.contributes.parser.candidateOnly).toBe(true);
    expect(parser.contributes.parser.trackExtensions).toEqual(expect.arrayContaining(["mp3", "flac", "m4a", "mka"]));
    expect(parser.contributes.parser.lyricExtensions).toEqual(expect.arrayContaining(["lrc", "srt", "ass", "vtt"]));

    for (const provider of [dlsite, asmrOne]) {
      expect(provider.enabled).toBe(true);
      expect(provider.sdk).toBe("backend");
      expect(provider.runtime).toBe("native-dylib");
      expect(provider.requires).toEqual([]);
      expect(provider.contributes.provider.lookup.action).toBe("provider.lookupMetadataCandidate");
      expect(provider.contributes.provider.candidateOnly).toBe(true);
      expect(provider.contributes.provider.manualTrigger).toBe(true);
      expect(provider.contributes.provider.fields).toEqual(expect.arrayContaining(["workId", "rjCode", "title", "circle", "voiceActors"]));
    }
    expect(dlsite.entry.backend.library).toBe("momobako_provider_dlsite");
    expect(asmrOne.entry.backend.library).toBe("momobako_provider_asmr_one");
    expect(dlsite.contributes.provider.fields).toEqual(expect.arrayContaining(["dlCount", "price", "coverSourceWorkId"]));
    expect(dlsite.contributes.provider.settings).toHaveProperty("proxy");
  });
});
