// 和本机的 MomoBako 说话：按端口找到它、核对是不是配过的那一个，再发内容。钥匙存在扩展自己的存储里。

import { keyFromCode, lastingKey, randomNonce, signRequest, verifyResponse } from "./protocol.js";

/** MomoBako 依次试的端口，和 `external_api.rs` 的 EXTERNAL_PORTS 一致。 */
export const PORTS = Array.from({ length: 10 }, (_, index) => 47630 + index);
const TIMEOUT_MS = 2000;
const BASE = "/external/v1/";

/** 给人看的失败。`reconnect` 是要重新贴一次码。 */
export class MomoError extends Error {
  constructor(message, { reconnect = false } = {}) {
    super(message);
    this.reconnect = reconnect;
  }
}

/** 发一个签名的请求。回答的签名对不上时 `genuine` 为假，正文不能信。 */
async function exchange(key, port, route, payload, timeout = TIMEOUT_MS) {
  const target = BASE + route;
  const body = JSON.stringify(payload);
  const nonce = randomNonce();
  const headers = await signRequest(key, { method: "POST", target, port, time: Date.now(), nonce, body });
  const response = await fetch(`http://127.0.0.1:${port}${target}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...headers },
    body,
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    signal: timeout ? AbortSignal.timeout(timeout) : undefined,
  });
  const answer = await response.arrayBuffer();
  const signature = response.headers.get("X-Momo-Signature");
  const genuine = await verifyResponse(key, { port, nonce, status: response.status, body: answer, signature });
  let json = null;
  try {
    json = JSON.parse(new TextDecoder().decode(answer));
  } catch {
    // 不是 JSON 的只会是别的程序，下面按 genuine 处理。
  }
  return { nonce, status: response.status, ok: response.ok, genuine, json };
}

/** 挨个端口试，上次连上的先试。返回第一个签名对得上的回答；都不对时说清是没开还是要重新连。 */
async function findServer(key, route, payload, lastPort) {
  const ports = [...new Set([lastPort, ...PORTS])].filter((port) => PORTS.includes(port));
  let refused = false;
  for (const port of ports) {
    try {
      const reply = await exchange(key, port, route, payload);
      if (reply.genuine) return { port, reply };
      refused ||= reply.status === 401 && reply.json?.code === "unauthorized";
    } catch {
      // 端口上没有程序，或者不回话，接着试下一个。
    }
  }
  return { refused };
}

export async function getConnection() {
  return (await chrome.storage.local.get("connection")).connection ?? null;
}

/** 这个扩展在哪个浏览器里，MomoBako 的名单上写它。 */
function browserName() {
  const names = { "Google Chrome": "Chrome", "Microsoft Edge": "Edge", Brave: "Brave", Opera: "Opera", Vivaldi: "Vivaldi" };
  const brands = navigator.userAgentData?.brands ?? [];
  return brands.map(({ brand }) => names[brand]).find(Boolean) ?? "浏览器";
}

/** 用贴进来的码连上。码只能用一次，换来的钥匙留着以后用。 */
export async function pair(code) {
  const codeKey = await keyFromCode(code);
  if (!codeKey) throw new MomoError("这串码不完整或者抄错了，回 MomoBako 再复制一次。");
  const { port, reply, refused } = await findServer(codeKey, "pair", { app: browserName() });
  if (!reply) {
    throw new MomoError(
      refused
        ? "这串码用过了或者过期了，回 MomoBako 点「连一个新的」。"
        : "没找到 MomoBako，先把它打开。",
    );
  }
  if (!reply.ok) throw new MomoError(`没连上：${reply.json?.message ?? reply.status}`);
  const key = await lastingKey(codeKey, reply.nonce, reply.json.salt);
  await chrome.storage.local.set({ connection: { key, port } });
}

/** 调一个接口。先用健康检查确认对面是配过的 MomoBako，再把内容发过去。 */
async function call(route, payload) {
  const connection = await getConnection();
  if (!connection) throw new MomoError("还没连上 MomoBako。", { reconnect: true });
  const { port, refused } = await findServer(connection.key, "health", {}, connection.port);
  if (!port) {
    throw refused
      ? new MomoError("MomoBako 那边已经断开了，重新连一次。", { reconnect: true })
      : new MomoError("没找到 MomoBako，先把它打开。");
  }
  if (port !== connection.port) {
    await chrome.storage.local.set({ connection: { ...connection, port } });
  }
  // 收东西要等 MomoBako 把文件下载完，不设时限。
  const reply = await exchange(connection.key, port, route, payload, 0);
  if (!reply.genuine) throw new MomoError("回答不是 MomoBako 给的，没有采用。");
  return reply;
}

export async function listRepositories() {
  const reply = await call("repositories:list", {});
  if (!reply.ok) throw new MomoError(`资源库读不出来：${reply.json?.message ?? reply.status}`);
  return reply.json;
}

/** 把几样东西收进选好的资源库，返回一句结果。 */
export async function collect(items) {
  const { repoId, parentPath } = await chrome.storage.local.get(["repoId", "parentPath"]);
  // 还没连上时先说没连上，连上了再说没选资源库。
  if (!repoId && (await getConnection())) throw new MomoError("先点扩展图标，选要收进哪个资源库。");
  const { name, version } = chrome.runtime.getManifest();
  const reply = await call("assets:add", {
    repoId,
    parentPath: parentPath ?? "",
    client: { id: "momobako.external-browser-client", name, version },
    items,
  });
  const result = reply.json;
  if (!result?.summary) throw new MomoError(`没收进来：${result?.message ?? reply.status}`);
  const { imported, failed } = result.summary;
  if (!imported) throw new MomoError(`没收进来：${result.failed?.[0]?.message ?? "原因不明"}`);
  return failed ? `收了 ${imported} 项，${failed} 项没收进来。` : `收了 ${imported} 项。`;
}
