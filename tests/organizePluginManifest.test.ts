import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

type OrganizeTemplate = { id: string; label: string; template: string };
type Manifest = {
  pluginId: string;
  runtime: string;
  permissions: string[];
  contributes?: {
    parser?: { action?: string };
    metadataDefaults?: { action?: string };
    libraryKind?: { fields: string[]; organizeTemplates?: OrganizeTemplate[] };
  };
};

const root = resolve("External/Plugins");
const manifests = readdirSync(root)
  .map((name) => resolve(root, name, "manifest.json"))
  .filter((path) => existsSync(path))
  .map((path) => JSON.parse(readFileSync(path, "utf-8")) as Manifest);

function templatesOf(pluginId: string): OrganizeTemplate[] {
  const manifest = manifests.find((item) => item.pluginId === pluginId);
  return manifest?.contributes?.libraryKind?.organizeTemplates ?? [];
}

describe("organize templates and parser permissions", () => {
  it("offers templates for audio, image, video, ebook and manga libraries", () => {
    for (const kind of ["audio", "image", "video", "ebook", "manga"]) {
      expect(templatesOf(`momobako.library.${kind}`).length, kind).toBeGreaterThan(0);
    }
    expect(templatesOf("momobako.library.audio")[0].template)
      .toBe("音乐/{artist}/{year} {album}/{trackNumber} {title}");
  });

  it("writes templates with fields the same library kind declares", () => {
    for (const manifest of manifests) {
      const kind = manifest.contributes?.libraryKind;
      const templates = kind?.organizeTemplates ?? [];
      expect(new Set(templates.map((item) => item.id)).size).toBe(templates.length);
      for (const { label, template } of templates) {
        expect(manifest.runtime).toBe("manifest-only");
        expect(label.trim()).not.toBe("");
        expect(template).not.toMatch(/^[/\\]|\.\./);
        const fields = [...template.matchAll(/\{([^{}]+)\}/g)].map((match) => match[1].split(":")[0]);
        expect(fields.length).toBeGreaterThan(0);
        for (const field of fields.filter((item) => item !== "name")) {
          expect(kind?.fields, `${manifest.pluginId} ${template}`).toContain(field);
        }
      }
    }
  });

  it("declares readRepository for every parser the host hands paths to", () => {
    const parsers = manifests.filter(({ contributes }) =>
      contributes?.parser?.action || contributes?.metadataDefaults?.action);
    expect(parsers.length).toBeGreaterThan(1);
    for (const parser of parsers) {
      expect(parser.permissions, parser.pluginId).toContain("readRepository");
    }
  });
});
