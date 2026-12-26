import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

function externalRuntimeRoutes() {
  const source = readFileSync(resolve("src-backend/src/services/runtime/external_api.rs"), "utf-8");
  return [...source.matchAll(/\(&Method::([A-Za-z]+),\s*"([^"]+)"\)\s*=>/g)]
    .map((match) => `${match[1].toUpperCase()} ${match[2]}`)
    .filter((route) => route.includes(" /external/v1/"));
}

function externalDefinitionRoutes() {
  const source = readFileSync(resolve("src-backend/src/services/repository/api_design.rs"), "utf-8");
  return [...source.matchAll(/external_api_definition\(\s*"([^"]+)",\s*"([^"]+)"/g)]
    .map((match) => `${match[1].toUpperCase()} ${match[2]}`);
}

function pluginDirs() {
  return readdirSync(resolve("External/Plugins"), { withFileTypes: true })
    .filter(
      (entry) =>
        entry.isDirectory() && existsSync(resolve("External/Plugins", entry.name, "manifest.json")),
    )
    .map((entry) => entry.name)
    .sort();
}

function backendPluginMethods(pluginDir: string) {
  const sourcePath = resolve("External/Plugins", pluginDir, "src/lib.rs");
  if (!existsSync(sourcePath)) return [];
  const source = readFileSync(sourcePath, "utf-8");
  return [...source.matchAll(/"([^"]+)"\s*=>/g)]
    .map((match) => match[1])
    .filter((method) => method.includes("."));
}

function manifestApiMethods(pluginDir: string) {
  const manifest = JSON.parse(
    readFileSync(resolve("External/Plugins", pluginDir, "manifest.json"), "utf-8"),
  ) as {
    contributes?: {
      apiTests?: Array<{ method?: string }>;
      provider?: { action?: string; lookup?: { action?: string } };
      metadataDefaults?: { action?: string };
    };
  };
  const contributes = manifest.contributes;
  return [
    ...(contributes?.apiTests ?? []).map((test) => test.method),
    contributes?.provider?.action,
    contributes?.provider?.lookup?.action,
    contributes?.metadataDefaults?.action,
  ].filter((method): method is string => Boolean(method?.trim()));
}

function manifestRuntime(pluginDir: string) {
  const manifest = JSON.parse(
    readFileSync(resolve("External/Plugins", pluginDir, "manifest.json"), "utf-8"),
  ) as { runtime?: string };
  return manifest.runtime;
}

describe("API design snapshot contract", () => {
  it("lists only transports a client outside the host can call", () => {
    const source = readFileSync(resolve("src-backend/src/services/repository/api_design.rs"), "utf-8");
    const transports = [...source.matchAll(/transport: "([^"]+)"/g)].map((match) => match[1]);

    expect(transports.sort()).toEqual(["external-http", "plugin-call"]);
    expect(source).not.toMatch(/tauri/i);
  });

  it("keeps all external HTTP routes represented in the API snapshot definitions", () => {
    const expected = externalRuntimeRoutes();
    const covered = new Set(externalDefinitionRoutes());

    expect(expected.filter((route) => !covered.has(route))).toEqual([]);
  });

  it("keeps every backend manifest API declaration represented by its dispatch table", () => {
    const missing = pluginDirs().flatMap((pluginDir) => {
      const dispatchMethods = new Set(backendPluginMethods(pluginDir));
      return manifestApiMethods(pluginDir)
        .filter((method) => !dispatchMethods.has(method))
        .map((method) => `${pluginDir}:${method}`);
    });

    expect(missing).toEqual([]);
  });

  it("registers only online providers that declare the network permission and a complete query", () => {
    // 规则和后端 lookup/contribution.rs 一致：不合规则的声明宿主会拒绝，随附插件不能带着一份用不了的声明发布。
    const providers = pluginDirs()
      .map((pluginDir) => JSON.parse(readFileSync(resolve("External/Plugins", pluginDir, "manifest.json"), "utf-8")))
      .filter((manifest) => manifest.contributes?.provider?.action);

    expect(providers.map((manifest) => manifest.pluginId)).toEqual([
      "momobako.service.provider.bangumi",
      "momobako.service.provider.musicbrainz",
      "momobako.service.provider.tmdb",
    ]);
    for (const { permissions, runtime, contributes } of providers) {
      const { libraryKinds, queryFields, requiredFields = [], matchFields = [], requestsPerSecond } = contributes.provider;
      expect(permissions).toContain("network");
      expect(runtime).toBe("process");
      expect(libraryKinds.length).toBeGreaterThan(0);
      expect(queryFields).toEqual(expect.arrayContaining(requiredFields));
      expect(matchFields.filter((key: string) => !["durationMs", "episodeNumber"].includes(key))).toEqual([]);
      expect(requestsPerSecond).toBeGreaterThan(0);
      expect(requestsPerSecond).toBeLessThanOrEqual(2);
    }
  });

  it("names the same runner in every manifest of a process plugin", () => {
    // 打包脚本照 plugin.project.json 找编好的程序，宿主照另外两份清单找包里的文件，写岔了要到打包才发现。
    for (const pluginDir of pluginDirs().filter((dir) => manifestRuntime(dir) === "process")) {
      const read = (name: string) => readFileSync(resolve("External/Plugins", pluginDir, name), "utf-8");
      const { binaryName, artifactPath } = JSON.parse(read("plugin.project.json")).build;

      expect(read("Cargo.toml"), pluginDir).toContain(`name = "${binaryName}"`);
      expect(read("plugin.toml"), pluginDir).toContain(`path = "${artifactPath}"`);
      expect(JSON.parse(read("manifest.json")).entry.backend.executable, pluginDir).toBe(artifactPath);
    }
  });

  it.each(["bangumi", "musicbrainz", "tmdb"])("sends %s the project homepage as contact, never a person", (service) => {
    const source = readFileSync(resolve(`External/Plugins/service-provider-${service}/src/request.rs`), "utf-8");
    const agent = source.match(/const USER_AGENT: &str = concat!\(([\s\S]*?)\);/)?.[1] ?? "";

    expect(agent).toContain("MomoBako/");
    expect(agent).toContain("https://github.com/sena-nana/MomoBako");
    expect(agent).not.toContain("@");
  });

  it("keeps manifest-only plugins free of callable API declarations", () => {
    // manifest-only 插件没有可执行体，声明的方法谁也接不住，调用只会报插件不可用。
    const callable = pluginDirs()
      .filter((pluginDir) => manifestRuntime(pluginDir) === "manifest-only")
      .flatMap((pluginDir) => manifestApiMethods(pluginDir).map((method) => `${pluginDir}:${method}`));

    expect(callable).toEqual([]);
  });
});
