// 弹窗：没连上时贴码，连上以后选收进哪个资源库和文件夹。改了就存，没有保存按钮。

import { getConnection, listRepositories, pair } from "./client.js";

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
    at("repositories").replaceChildren(
      ...repositories.map(({ repoId: id, name }) => new Option(name, id, false, id === repoId)),
    );
    show(true);
    await chrome.storage.local.set({ repoId: at("repositories").value });
    say(repositories.length ? (lastResult ?? "") : "MomoBako 里还没有能收东西的资源库。");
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

await open();
