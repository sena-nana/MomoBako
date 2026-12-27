// 和本机的 MomoBako 说话：按端口找到它、核对是不是配过的那一个，再发内容。钥匙存在扩展自己的存储里。

import { keyFromCode, lastingKey, randomNonce, signRequest, verifyResponse } from "./protocol.js";

/** MomoBako 依次试的端口，和 `external_api.rs` 的 EXTERNAL_PORTS 一致。 */
export const PORTS = Array.from({ length: 10 }, (_, index) => 47630 + index);
const TIMEOUT_MS = 2000;
/** 配对要写盘，等久一点。没等到也不要紧，同一串码可以再来一次。 */
const PAIR_TIMEOUT_MS = 10000;
/** 每个接口都马上回答，收东西也只是登记，过后再问结果。 */
const CALL_TIMEOUT_MS = 10000;
const BASE = "/external/v1/";

/** 给人看的失败。`reconnect` 是要重新贴一次码，`away` 是这会儿没问到、过会儿再问可能就好了，
 * `soon` 是 MomoBako 在、只是这会儿顾不上，隔几秒再试。 */
export class MomoError extends Error {
  constructor(message, { reconnect = false, away = false, soon = false } = {}) {
    super(message);
    this.reconnect = reconnect;
    this.away = away;
    this.soon = soon;
  }
}

/** MomoBako 开着，但它自己的名单读不出来，重新连也没用。 */
const unreadable = () => new MomoError("MomoBako 的名单读不出来，去设置里看。", { away: true });
const notFound = () => new MomoError("没找到 MomoBako，先把它打开。", { away: true });
const isUnreadable = ({ status, json }) => status === 503 && json?.code === "clientsUnreadable";

/** 没有签名的回答说明不了对面是谁，但 MomoBako 在认出钥匙之前也会这样拒绝，把可能的原因说清楚。 */
function unsigned({ status, json }) {
  if (status === 413) return new MomoError("这次要收的内容太大了，MomoBako 没有接。");
  if (status === 401 && json?.code === "unauthorized") {
    return new MomoError("MomoBako 那边已经断开了，重新连一次。", { reconnect: true });
  }
  if (status === 408) return new MomoError("发得太慢，MomoBako 没有等到，再试一次。");
  if (isUnreadable({ status, json })) return unreadable();
  return new MomoError(`回答没有 MomoBako 的签名，没有采用（${status}）。`);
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
    signal: AbortSignal.timeout(timeout),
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
async function findServer(key, route, payload, { lastPort, timeout } = {}) {
  const ports = [...new Set([lastPort, ...PORTS])].filter((port) => PORTS.includes(port));
  let refused = false;
  let silent = false;
  let sealed = false;
  for (const port of ports) {
    try {
      const reply = await exchange(key, port, route, payload, timeout);
      if (reply.genuine) return { port, reply };
      refused ||= reply.status === 401 && reply.json?.code === "unauthorized";
      sealed ||= isUnreadable(reply);
    } catch (error) {
      // 端口上没有程序，或者不回话，接着试下一个。
      silent ||= error?.name === "TimeoutError";
    }
  }
  return { refused, silent, sealed };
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
  const { port, reply, refused, silent, sealed } = await findServer(
    codeKey,
    "pair",
    { app: browserName() },
    { timeout: PAIR_TIMEOUT_MS },
  );
  if (!reply && sealed) throw unreadable();
  if (!reply) {
    throw new MomoError(
      refused
        ? "这串码用过了或者过期了，回 MomoBako 点「连一个新的」。"
        : silent
          ? "MomoBako 一直没有回话。码还能用，再点一次「连接」。"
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
  const { port, refused, sealed } = await findServer(connection.key, "health", {}, { lastPort: connection.port });
  if (!port) {
    if (refused) throw new MomoError("MomoBako 那边已经断开了，重新连一次。", { reconnect: true });
    throw sealed ? unreadable() : notFound();
  }
  if (port !== connection.port) {
    await chrome.storage.local.set({ connection: { ...connection, port } });
  }
  let reply;
  try {
    reply = await exchange(connection.key, port, route, payload, CALL_TIMEOUT_MS);
  } catch (error) {
    // 发出去了没等到回答：可能已经收下了，再问一次才知道。
    console.warn("MomoBako 没有回答", error);
    throw new MomoError("MomoBako 没有回话，过会儿再试。", { away: true });
  }
  if (!reply.genuine) throw unsigned(reply);
  return reply;
}

export async function listRepositories() {
  const reply = await call("repositories:list", {});
  if (!reply.ok) throw new MomoError(`资源库读不出来：${reply.json?.message ?? reply.status}`);
  return reply.json;
}

/** 弹窗里选中哪个库：选过的一直是它，没选过才用第一个。`missing` 是选过的不在名单里。 */
export function chooseRepository(repositories, chosen) {
  const missing = Boolean(chosen) && !repositories.some(({ repoId }) => repoId === chosen);
  return { selected: chosen || (repositories[0]?.repoId ?? ""), missing };
}

/** MomoBako 自己去下载，只认得 http 和 https；网页里现拼的图（data、blob）它拿不到。 */
function checkAddress({ url }) {
  if (!/^https?:\/\//i.test(url)) {
    throw new MomoError("这一项没有网址，是网页自己画出来的，收不了。把它另存下来再拖进 MomoBako。");
  }
}

/** 收集失败的原因，后端给的是编号，这里说成话。 */
const REASONS = {
  assetTooLarge: "文件超过 512 MB",
  batchTooLarge: "这一批加起来超过 2 GB",
  downloadTimeout: "下载太久，停下了",
  downloadFailed: "文件下载不下来",
  addressRefused: "这个网址指向本机或内网，MomoBako 不去下载",
  privateAddressRefused: "这个网址在内网，和所在的网页不是同一个地址，MomoBako 不去下载",
  invalidTargetPath: "找不到选的文件夹",
  repoNotFound: "选的资源库不在了",
  repoUnavailable: "选的资源库现在打不开",
  clientDisconnected: "MomoBako 那边断开了",
};

/** 开始收几样东西，返回这次的编号，之后拿它去问结果（`collecting.js`）。`requestId` 相同的只会收一次。 */
export async function begin(requestId, { repoId, parentPath, items }) {
  const reply = await call("assets:add", { requestId, repoId, parentPath, items });
  if (!reply.ok) throw refusal(reply);
  return reply.json;
}

/** 问一次收得怎样了。 */
export async function result(requestId) {
  const reply = await call("assets:result", { requestId });
  if (!reply.ok) throw refusal(reply);
  return reply.json;
}

function refusal({ status, json }) {
  if (json?.code === "requestNotFound") {
    return new MomoError("MomoBako 重新打开过，不知道收没收成，去库里看看。");
  }
  // 没有接下，也什么都没收，过一会儿原样再发。
  if (json?.code === "busy") return new MomoError("MomoBako 正在收别的，排着队", { soon: true });
  if (json?.code === "notReady") return new MomoError("MomoBako 还没准备好，等一会儿", { soon: true });
  return new MomoError(`没收进来：${REASONS[json?.code] ?? json?.message ?? status}。`);
}

/** 把要收的东西配上选好的库和文件夹，收不了的先说。 */
export async function prepare(items) {
  items.forEach(checkAddress);
  const { repoId, parentPath } = await chrome.storage.local.get(["repoId", "parentPath"]);
  if (!(await getConnection())) throw new MomoError("还没连上 MomoBako。", { reconnect: true });
  if (!repoId) throw new MomoError("先点扩展图标，选要收进哪个资源库。");
  return { repoId, parentPath: parentPath ?? "", items };
}

/** 一次收完的结果：收了几项，库里本来就有几项，没收进来的各是为什么。 */
export function outcome(done) {
  const { failed } = done.summary;
  const known = (done.imported ?? []).filter(({ duplicate }) => duplicate).length;
  const imported = done.summary.imported - known;
  const reasons = (done.failed ?? []).map(({ code, message }) => REASONS[code] ?? message ?? "原因不明");
  while (reasons.length < failed) reasons.push("原因不明");
  return { imported, known, reasons };
}

/** 把几次的结果合成一段话，一次的不盖掉另一次的。`said` 是没走到结果就说清了的。 */
export function describe(outcomes) {
  const sum = (key) => outcomes.reduce((all, one) => all + (one[key] ?? 0), 0);
  const [imported, known] = [sum("imported"), sum("known")];
  const counts = new Map();
  for (const reason of outcomes.flatMap((one) => one.reasons ?? [])) {
    counts.set(reason, (counts.get(reason) ?? 0) + 1);
  }
  const alone = !imported && !known && counts.size === 1 && [...counts.values()][0] === 1;
  const failed = [...counts].map(([reason, count]) =>
    alone ? `没收进来：${reason}。` : `${count} 项没收进来：${reason}。`,
  );
  const said = new Set(outcomes.map((one) => one.said).filter(Boolean));
  const had = known ? [`${known} 项库里已经有了。`] : [];
  return [...(imported ? [`收了 ${imported} 项。`] : []), ...had, ...failed, ...said].join("");
}
