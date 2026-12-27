// 浏览器扩展的配对和签名：和后端读同一份样例；冒充的程序拿不到内容。

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const EXTENSION = "../External/BrowserExtension/momobako-web-collector";
const protocol = await import(`${EXTENSION}/protocol.js`);
const client = await import(`${EXTENSION}/client.js`);
const vectors = JSON.parse(readFileSync(resolve("tests/fixtures/external-api-signing.json"), "utf-8"));

describe("web collector protocol", () => {
  it("matches the vectors shared with the backend", async () => {
    const { key, port, request, response, salt } = vectors;
    expect(await protocol.keyFromCode(vectors.code)).toBe(key);
    expect(await protocol.signRequest(key, { ...request, port })).toEqual({
      "X-Momo-Key": vectors.keyId,
      "X-Momo-Time": request.time,
      "X-Momo-Nonce": request.nonce,
      "X-Momo-Signature": request.signature,
    });
    const answer = { ...response, port, nonce: request.nonce };
    expect(await protocol.verifyResponse(key, answer)).toBe(true);
    for (const changed of [{ port: port + 1 }, { status: 500 }, { body: "{}" }, { signature: null }]) {
      expect(await protocol.verifyResponse(key, { ...answer, ...changed })).toBe(false);
    }
    expect(await protocol.lastingKey(key, request.nonce, salt)).toBe(vectors.lastingKey);
  });

  it("reads a code however it was copied and catches a typo", async () => {
    const { code, key } = vectors;
    expect(await protocol.keyFromCode(`  ${code.toLowerCase().replaceAll("-", " ")}\n`)).toBe(key);
    expect(await protocol.keyFromCode(code.replaceAll("0", "O").replaceAll("1", "l"))).toBe(key);
    expect(await protocol.keyFromCode(code.slice(0, -1))).toBeNull();
    expect(await protocol.keyFromCode("")).toBeNull();
  });
});

describe("web collector client", () => {
  let stored: Record<string, unknown>;
  let bodies: string[];

  beforeEach(() => {
    stored = { connection: { key: vectors.lastingKey, port: 47630 }, repoId: "repo" };
    bodies = [];
    vi.stubGlobal("chrome", {
      runtime: { getManifest: () => ({ name: "MomoBako", version: "0" }) },
      storage: {
        local: {
          get: async (keys: string | string[]) =>
            Object.fromEntries([keys].flat().map((name) => [name, stored[name]])),
          set: async (values: object) => void Object.assign(stored, values),
        },
      },
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  /** 在 `port` 上听着的程序，`sign` 决定它签不签得出回答，`refusal` 是不成时的编号。 */
  function listen(
    port: number,
    sign: (nonce: string, status: number, body: string) => Promise<string>,
    status = 200,
    refusal = "unauthorized",
  ) {
    vi.stubGlobal("fetch", async (url: string, init: { body: string; headers: Record<string, string> }) => {
      if (new URL(url).port !== String(port)) throw new TypeError("refused");
      bodies.push(init.body);
      const body = JSON.stringify(status >= 400 ? { code: refusal } : { summary: { imported: 1, failed: 0 } });
      const signature = await sign(init.headers["X-Momo-Nonce"], status, body);
      return new Response(body, { status, headers: { "X-Momo-Signature": signature } });
    });
  }

  const genuine = (port: number) => async (nonce: string, status: number, body: string) => {
    const { createHash, createHmac } = await import("node:crypto");
    const hash = createHash("sha256").update(body).digest("hex");
    return createHmac("sha256", Buffer.from(vectors.lastingKey, "hex"))
      .update(`MOMO1-RESPONSE\n${port}\n${nonce}\n${status}\n${hash}`)
      .digest("hex");
  };

  it("follows MomoBako to another port and remembers it", async () => {
    listen(47633, genuine(47633));
    expect(await client.collect([{ url: "https://example.com/a.png" }])).toBe("收了 1 项。");
    expect(stored.connection).toEqual({ key: vectors.lastingKey, port: 47633 });
  });

  it("sends nothing to a program that took the port, not even one relaying another port", async () => {
    for (const sign of [async () => "0".repeat(64), genuine(47631)]) {
      bodies = [];
      listen(47630, sign);
      await expect(client.collect([{ url: "https://example.com/secret.png" }])).rejects.toThrow("没找到");
      expect(bodies).toEqual(["{}"]);
    }
  });

  it("asks to connect again after being disconnected", async () => {
    listen(47630, async () => "", 401);
    await expect(client.listRepositories()).rejects.toMatchObject({ reconnect: true });
    expect(stored.connection).toBeTruthy();
    stored.connection = undefined;
    await expect(client.collect([])).rejects.toMatchObject({ reconnect: true });
  });

  it("does not try a mistyped code", async () => {
    listen(47630, genuine(47630));
    await expect(client.pair("momo-1234")).rejects.toThrow("不完整");
    expect(bodies).toEqual([]);
  });

  it("keeps the chosen library while it is away instead of switching", () => {
    const listed = [{ repoId: "a" }, { repoId: "b" }];
    expect(client.chooseRepository(listed, "b")).toEqual({ selected: "b", missing: false });
    expect(client.chooseRepository(listed, "gone")).toEqual({ selected: "gone", missing: true });
    expect(client.chooseRepository(listed, undefined)).toEqual({ selected: "a", missing: false });
    expect(client.chooseRepository([], undefined)).toEqual({ selected: "", missing: false });
  });

  it("stops an address MomoBako cannot download before asking it", async () => {
    listen(47630, genuine(47630));
    for (const url of ["data:image/png;base64,AA", "blob:https://example.com/1", "file:///a.png"]) {
      await expect(client.collect([{ url }])).rejects.toThrow("没有网址");
    }
    expect(bodies).toEqual([]);
  });

  it("explains refusals that carry no signature", async () => {
    const health = genuine(47630);
    for (const [status, said] of [[413, "太大"], [408, "太慢"], [502, "没有 MomoBako 的签名"]] as const) {
      listen(47630, health);
      const answer = globalThis.fetch;
      vi.stubGlobal("fetch", (url: string, init: never) =>
        url.endsWith("assets:add") ? Promise.resolve(new Response("{}", { status })) : answer(url, init),
      );
      await expect(client.collect([{ url: "https://example.com/a.png" }])).rejects.toThrow(said);
    }
  });

  it("says MomoBako is busy instead of showing the code", async () => {
    listen(47630, genuine(47630), 503, "busy");
    await expect(client.collect([{ url: "https://example.com/a.png" }])).rejects.toThrow("等一会儿再试");
  });

  it("says the code can be used again when pairing got no answer", async () => {
    vi.stubGlobal("fetch", async () => {
      throw new DOMException("timed out", "TimeoutError");
    });
    await expect(client.pair(vectors.code)).rejects.toThrow("再点一次");
  });
});
