// 正在收的东西：先记到扩展的存储里再发出去，隔一会儿问一次结果。
//
// 浏览器会随时结束扩展的后台，MomoBako 下载又可能很久，所以做到哪一步全写在存储里：后台被结束后由闹钟叫醒，
// 接着问。编号是发出去以前就定好的，回答丢了用同一个编号再发，MomoBako 只会收一次。

import { begin, describe, prepare, result } from "./client.js";

const ALARM = "collecting";
/** 后台醒着时多久问一次；被结束以后由闹钟叫，浏览器最快半分钟一次。 */
const ASK_EVERY_MS = 1000;
const WAKE_EVERY_MINUTES = 0.5;
/** 这么久没问到就不再问：MomoBako 的结果也只留一小时。 */
const GIVE_UP_MS = 2 * 60 * 60 * 1000;

/** 一次收集一个键，几个一起收时互不覆盖。 */
const keyOf = (requestId) => `collecting:${requestId}`;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function pending() {
  const stored = await chrome.storage.local.get(null);
  return Object.entries(stored)
    .filter(([key]) => key.startsWith("collecting:"))
    .map(([, one]) => one);
}

const wakeLater = () => chrome.alarms.create(ALARM, { periodInMinutes: WAKE_EVERY_MINUTES });
const say = (lastResult) => chrome.storage.local.set({ lastResult });

/** 开始收几样东西。返回时要么记下了、在收，要么已经把为什么不行留给弹窗。 */
export async function collect(items) {
  let request;
  try {
    request = await prepare(items);
  } catch (error) {
    console.warn("MomoBako 收集失败", error);
    return say(error.message);
  }
  const one = { requestId: crypto.randomUUID(), startedAt: Date.now(), sent: false, request };
  await chrome.storage.local.set({ [keyOf(one.requestId)]: one, lastResult: "正在收…" });
  await wakeLater();
  await follow();
}

/** 往前走一步，说这次现在怎样：`done` 收完或收不成，`running` 还在收，`away` 没问到。 */
async function step(one) {
  let answer;
  try {
    answer = await (one.sent ? result(one.requestId) : begin(one.requestId, one.request));
  } catch (error) {
    // 没问到的留着下次再问；明说不行的就此为止。
    if (error.away && Date.now() - one.startedAt < GIVE_UP_MS) {
      await say(`正在收…（${error.message}）`);
      return "away";
    }
    console.warn("MomoBako 收集失败", error);
    return finish(one, error.message);
  }
  if (answer.status !== "running") return finish(one, describe(answer));
  if (!one.sent) {
    // 登记上了，里面的网址不用再留。
    const { requestId, startedAt } = one;
    await chrome.storage.local.set({ [keyOf(requestId)]: { requestId, startedAt, sent: true } });
  }
  await say("正在收…");
  return "running";
}

async function finish({ requestId }, text) {
  await chrome.storage.local.remove(keyOf(requestId));
  await say(text);
  return "done";
}

let following = null;

/** 问到都收完，或者 MomoBako 不在了。已经在问就不另起一轮，新加的那次下一圈会问到。 */
export function follow() {
  following ??= rounds().finally(() => (following = null));
  return following;
}

async function rounds() {
  for (;;) {
    const waiting = await pending();
    if (!waiting.length) {
      await chrome.alarms.clear(ALARM);
      // 关闹钟的时候可能又来了一个；在这以后来的会自己再开闹钟。
      if (!(await pending()).length) return;
      await wakeLater();
      continue;
    }
    const states = [];
    for (const one of waiting) states.push(await step(one));
    // 一个也没问到就不守着，等闹钟叫。
    if (states.every((state) => state === "away")) return;
    if (states.includes("running")) await sleep(ASK_EVERY_MS);
  }
}

/** 后台每次起来都接着问没收完的；被结束以后由闹钟叫起来。 */
export function resume() {
  chrome.alarms.onAlarm.addListener(({ name }) => {
    if (name === ALARM) follow();
  });
  follow();
}
