// 正在收的东西：先记到扩展的存储里再发出去，隔一会儿问一次结果。
//
// 浏览器会随时结束扩展的后台，MomoBako 下载又可能很久，所以做到哪一步全写在存储里：后台被结束后由闹钟叫醒，
// 接着问。编号是发出去以前就定好的，回答丢了用同一个编号再发，MomoBako 只会收一次。

import { begin, describe, outcome, prepare, result } from "./client.js";

const ALARM = "collecting";
/** 后台醒着时多久问一次；被结束以后由闹钟叫，浏览器最快半分钟一次。 */
const ASK_EVERY_MS = 1000;
/** MomoBako 顾不上时隔多久再试。 */
const RETRY_MS = 3000;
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

let turn = Promise.resolve();

/** 存储里先读再写的事排着队做，几次一起收时不会互相盖掉。 */
function inTurn(work) {
  const done = turn.then(work);
  turn = done.catch(() => {});
  return done;
}

/** 弹窗里那一行：还有几次在收、卡在哪，加上这一阵已经收完的结果。 */
async function show(notes = []) {
  const { outcomes = [] } = await chrome.storage.local.get("outcomes");
  const left = (await pending()).length;
  const why = notes.length ? `（${[...new Set(notes)].join("；")}）` : "";
  const running = left ? `${left > 1 ? `正在收 ${left} 批…` : "正在收…"}${why}` : "";
  await chrome.storage.local.set({ lastResult: running + describe(outcomes) });
}

/** 记下一次的结果，`one` 有编号的就不再问它。 */
const settle = (one, ended) =>
  inTurn(async () => {
    const { outcomes = [] } = await chrome.storage.local.get("outcomes");
    await chrome.storage.local.set({ outcomes: [...outcomes, ended] });
    if (one) await chrome.storage.local.remove(keyOf(one.requestId));
    await show();
  });

/** 上一阵都收完了，它的结果不用再留。 */
async function startAfresh() {
  if (!(await pending()).length) await chrome.storage.local.set({ outcomes: [] });
}

/** 开始收几样东西。返回时要么记下了、在收，要么已经把为什么不行留给弹窗。 */
export async function collect(items) {
  let request;
  try {
    request = await prepare(items);
  } catch (error) {
    console.warn("MomoBako 收集失败", error);
    await inTurn(startAfresh);
    return settle(null, { said: error.message });
  }
  const one = { requestId: crypto.randomUUID(), startedAt: Date.now(), sent: false, request };
  await inTurn(async () => {
    await startAfresh();
    await chrome.storage.local.set({ [keyOf(one.requestId)]: one });
    await show();
  });
  await wakeLater();
  await follow();
}

/** 往前走一步，说这次现在怎样：`done` 收完或收不成，`running` 还在收，`soon` 过几秒再试，`away` 没问到。
 * `note` 是没问到、没接下的原因。 */
async function step(one) {
  let answer;
  try {
    answer = await (one.sent ? result(one.requestId) : begin(one.requestId, one.request));
  } catch (error) {
    // 没问到、没接下的留着再来；明说不行的就此为止。
    if ((error.away || error.soon) && Date.now() - one.startedAt < GIVE_UP_MS) {
      return { state: error.soon ? "soon" : "away", note: error.message.replace(/。$/, "") };
    }
    console.warn("MomoBako 收集失败", error);
    await settle(one, { said: error.message.replace(/([^。])$/, "$1。") });
    return { state: "done" };
  }
  if (answer.status !== "running") {
    await settle(one, outcome(answer));
    return { state: "done" };
  }
  if (!one.sent) {
    // 登记上了，里面的网址不用再留。
    const { requestId, startedAt } = one;
    await chrome.storage.local.set({ [keyOf(requestId)]: { requestId, startedAt, sent: true } });
  }
  return { state: "running" };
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
    const steps = [];
    for (const one of waiting) steps.push(await step(one));
    const notes = steps.map(({ note }) => note).filter(Boolean);
    await inTurn(() => show(notes));
    const states = steps.map(({ state }) => state);
    // 一个也没问到就不守着，等闹钟叫。
    if (states.every((state) => state === "away")) return;
    if (states.includes("running")) await sleep(ASK_EVERY_MS);
    else if (states.includes("soon")) await sleep(RETRY_MS);
  }
}

/** 后台每次起来都接着问没收完的；被结束以后由闹钟叫起来。 */
export function resume() {
  chrome.alarms.onAlarm.addListener(({ name }) => {
    if (name === ALARM) follow();
  });
  follow();
}
