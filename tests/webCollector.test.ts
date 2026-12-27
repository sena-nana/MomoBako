// 浏览器扩展的配对和签名：和后端读同一份样例；冒充的程序拿不到内容。

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const EXTENSION = "../External/BrowserExtension/momobako-web-collector";
const protocol = await import(`${EXTENSION}/protocol.js`);
const client = await import(`${EXTENSION}/client.js`);
const collecting = await import(`${EXTENSION}/collecting.js`);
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
  let alarms: Set<string>;

  beforeEach(() => {
    stored = { connection: { key: vectors.lastingKey, port: 47630 }, repoId: "repo" };
    bodies = [];
    alarms = new Set();
    vi.stubGlobal("chrome", {
      alarms: {
        create: async (name: string) => void alarms.add(name),
        clear: async (name: string) => alarms.delete(name),
      },
      runtime: { getManifest: () => ({ name: "MomoBako", version: "0" }) },
      storage: {
        local: {
          get: async (keys: string | string[] | null) =>
            Object.fromEntries((keys === null ? Object.keys(stored) : [keys].flat()).map((name) => [name, stored[name]])),
          remove: async (name: string) => void delete stored[name],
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
      const done = { status: "success", summary: { imported: 1, failed: 0 } };
      const body = JSON.stringify(status >= 400 ? { code: refusal } : done);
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
    await collecting.collect([{ url: "https://example.com/a.png" }]);
    expect(stored.lastResult).toBe("收了 1 项。");
    expect(stored.connection).toEqual({ key: vectors.lastingKey, port: 47633 });
  });

  it("sends nothing to a program that took the port, not even one relaying another port", async () => {
    for (const sign of [async () => "0".repeat(64), genuine(47631)]) {
      bodies = [];
      listen(47630, sign);
      await collecting.collect([{ url: "https://example.com/secret.png" }]);
      expect(stored.lastResult).toContain("没找到");
      expect(bodies).toEqual(["{}"]);
      stored = { connection: stored.connection, repoId: "repo" };
    }
  });

  it("asks to connect again after being disconnected", async () => {
    listen(47630, async () => "", 401);
    await expect(client.listRepositories()).rejects.toMatchObject({ reconnect: true });
    expect(stored.connection).toBeTruthy();
    stored.connection = undefined;
    await expect(client.prepare([])).rejects.toMatchObject({ reconnect: true });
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
      await collecting.collect([{ url }]);
      expect(stored.lastResult).toContain("没有网址");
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
      await collecting.collect([{ url: "https://example.com/a.png" }]);
      expect(stored.lastResult).toContain(said);
    }
  });

  it("sends the user to the settings when MomoBako cannot read its list", async () => {
    listen(47630, async () => "", 503, "clientsUnreadable");
    await expect(client.listRepositories()).rejects.toThrow("名单读不出来，去设置里看");
    await expect(client.pair(vectors.code)).rejects.toThrow("名单读不出来，去设置里看");
  });

  describe("while a collection is under way", () => {
    /** 一个会答的 MomoBako，`answers` 按次序答登记和查询。空的一格是没回话。 */
    function momobako(answers: (object | null)[]) {
      const asked: { route: string; requestId: string }[] = [];
      vi.stubGlobal("fetch", async (url: string, init: { body: string; headers: Record<string, string> }) => {
        const { port, pathname } = new URL(url);
        if (port !== "47630") throw new TypeError("refused");
        const route = pathname.split("/").pop()!;
        let answer: object | null = {};
        if (route !== "health") {
          asked.push({ route, requestId: JSON.parse(init.body).requestId });
          answer = answers.shift() ?? null;
        }
        if (!answer) throw new DOMException("timed out", "TimeoutError");
        const status = "code" in answer ? (answer.code === "requestNotFound" ? 404 : 503) : 200;
        const body = JSON.stringify(answer);
        const signature = await genuine(47630)(init.headers["X-Momo-Nonce"], status, body);
        return new Response(body, { status, headers: { "X-Momo-Signature": signature } });
      });
      return asked;
    }
    const running = { status: "running" };
    const done = { status: "success", summary: { imported: 1, failed: 0 } };
    const waiting = () => Object.keys(stored).filter((key) => key.startsWith("collecting:"));

    it("says so at once and asks until it is over", async () => {
      const asked = momobako([running, running, done]);
      const collected = collecting.collect([{ url: "https://example.com/a.png" }]);
      await vi.waitFor(() => expect(asked).toHaveLength(1));
      expect(stored.lastResult).toBe("正在收…");
      expect(alarms.size).toBe(1);
      await collected;
      expect(asked.map(({ route }) => route)).toEqual(["assets:add", "assets:result", "assets:result"]);
      expect(new Set(asked.map(({ requestId }) => requestId)).size).toBe(1);
      expect(stored.lastResult).toBe("收了 1 项。");
      expect([waiting(), alarms.size]).toEqual([[], 0]);
    });

    it("sends the same number again when the answer got lost, and goes on after waking up", async () => {
      const asked = momobako([null, running, null, done]);
      await collecting.collect([{ url: "https://example.com/a.png" }]);
      expect(stored.lastResult).toContain("正在收");
      expect([waiting().length, alarms.size]).toEqual([1, 1]);
      // 后台被结束又被闹钟叫醒。
      await collecting.follow();
      expect(waiting()).toHaveLength(1);
      await collecting.follow();
      expect(asked.map(({ route }) => route)).toEqual(["assets:add", "assets:add", "assets:result", "assets:result"]);
      expect(new Set(asked.map(({ requestId }) => requestId)).size).toBe(1);
      expect(stored.lastResult).toBe("收了 1 项。");
    });

    it("tries again by itself while MomoBako is busy or not ready", async () => {
      vi.useFakeTimers({ toFake: ["setTimeout"] });
      try {
        const asked = momobako([{ code: "busy" }, { code: "notReady" }, done]);
        const collected = collecting.collect([{ url: "https://example.com/a.png" }]);
        for (const said of ["排着队", "没准备好"]) {
          await vi.waitFor(() => expect(stored.lastResult).toContain(said));
          await vi.advanceTimersByTimeAsync(3000);
        }
        await collected;
        expect(asked.map(({ route }) => route)).toEqual(["assets:add", "assets:add", "assets:add"]);
        expect(new Set(asked.map(({ requestId }) => requestId)).size).toBe(1);
        expect(stored.lastResult).toBe("收了 1 项。");
      } finally {
        vi.useRealTimers();
      }
    });

    it("keeps what every one of several collections came to", async () => {
      const failed = {
        status: "failed",
        summary: { imported: 0, failed: 1 },
        failed: [{ code: "privateAddressRefused", message: "x" }],
      };
      momobako([running, done, failed, done]);
      const image = [{ url: "https://example.com/a.png" }];
      await Promise.all([collecting.collect(image), collecting.collect(image), collecting.collect([{ url: "data:," }])]);
      await collecting.follow();
      expect(stored.lastResult).toContain("没有网址");
      expect(stored.lastResult).toContain("1 项没收进来：这个网址在内网");
      expect(stored.lastResult).toContain("收了 1 项。");
      expect(waiting()).toEqual([]);
      // 都收完以后再收，从头说起。
      momobako([done]);
      await collecting.collect(image);
      expect(stored.lastResult).toBe("收了 1 项。");
    });

    it("says what the library already had", async () => {
      const imported = [{ itemIndex: 0 }, { itemIndex: 1, duplicate: true }];
      momobako([{ status: "success", summary: { imported: 2, failed: 0 }, imported }]);
      await collecting.collect([{ url: "https://example.com/a.png" }]);
      expect(stored.lastResult).toBe("收了 1 项。1 项库里已经有了。");
    });

    it("does not call it a failure when MomoBako forgot", async () => {
      stored["collecting:one"] = { requestId: "one", startedAt: Date.now(), sent: true };
      momobako([{ code: "requestNotFound" }]);
      await collecting.follow();
      expect(stored.lastResult).toContain("不知道收没收成");
      expect(waiting()).toEqual([]);
    });
  });

  it("says the code can be used again when pairing got no answer", async () => {
    vi.stubGlobal("fetch", async () => {
      throw new DOMException("timed out", "TimeoutError");
    });
    await expect(client.pair(vectors.code)).rejects.toThrow("再点一次");
  });
});
