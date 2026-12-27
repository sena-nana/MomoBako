// 弹窗：没连上时贴码，连上以后选收进哪个资源库和文件夹。改了就存，没有保存按钮。

import { chooseRepository, getConnection, listRepositories, pair } from "./client.js";

const at = (id) => document.getElementById(id);
const say = (text) => (at("status").textContent = text);

function show(connected) {
  at("pairing").hidden = connected;
  at("connected").hidden = !connected;
}

/** 读资源库名单。读不到说明断开了还是没打开。 */
async function open() {
  if (!(await getConnection())) return show(false);
  say("正在连接…");
  const { repoId, parentPath, lastResult } = await chrome.storage.local.get([
    "repoId",
    "parentPath",
    "lastResult",
  ]);
  at("parentPath").value = parentPath ?? "";
  try {
    const repositories = await listRepositories();
    const { selected, missing } = chooseRepository(repositories, repoId);
    // 原来选的暂时不在名单里：留着它，不悄悄换成别的。
    const options = missing ? [{ repoId, name: "原来选的（现在用不了）" }, ...repositories] : repositories;
    at("repositories").replaceChildren(
      ...options.map(({ repoId: id, name }) => new Option(name, id, false, id === selected)),
    );
    show(true);
    if (selected && selected !== repoId) await chrome.storage.local.set({ repoId: selected });
    if (missing) say("原来选的资源库现在用不了，等它恢复，或者换一个。");
    else say(repositories.length ? (lastResult ?? "") : "MomoBako 里还没有能收东西的资源库。");
  } catch (error) {
    show(!error.reconnect);
    say(error.message);
  }
}

at("pairing").addEventListener("submit", async (event) => {
  event.preventDefault();
  say("正在连接…");
  try {
    await pair(at("code").value);
    at("code").value = "";
    say("");
    await open();
  } catch (error) {
    say(error.message);
  }
});

at("repositories").addEventListener("change", (event) =>
  chrome.storage.local.set({ repoId: event.target.value }),
);
at("parentPath").addEventListener("change", (event) =>
  chrome.storage.local.set({ parentPath: event.target.value.trim() }),
);

// 开着弹窗时进展跟着变。没连上时那一行要说怎么连，不盖掉。
chrome.storage.onChanged.addListener(({ lastResult }) => {
  if (lastResult?.newValue && !at("connected").hidden) say(lastResult.newValue);
});

await open();
