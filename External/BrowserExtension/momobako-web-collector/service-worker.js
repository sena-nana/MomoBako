// 右键菜单：把图片或链接收进 MomoBako，结果留给弹窗显示。

import { collect } from "./client.js";

// 钥匙只给扩展自己的页面读。
chrome.storage.local.setAccessLevel({ accessLevel: "TRUSTED_CONTEXTS" });

chrome.runtime.onInstalled.addListener(async () => {
  // 0.1 用的地址和令牌已经不管用，删掉。
  await chrome.storage.local.remove(["baseUrl", "token"]);
  await chrome.contextMenus.removeAll();
  chrome.contextMenus.create({ id: "image", title: "把图片收进 MomoBako", contexts: ["image"] });
  chrome.contextMenus.create({ id: "link", title: "把链接指向的文件收进 MomoBako", contexts: ["link"] });
});

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  const url = info.menuItemId === "link" ? info.linkUrl : info.srcUrl;
  if (!url) return;
  await chrome.storage.local.set({ lastResult: await collectUrl(url, info, tab) });
});

async function collectUrl(url, info, tab) {
  try {
    return await collect([
      {
        kind: "remoteUrl",
        url,
        filename: filenameFromUrl(url),
        metadata: {
          sourceUrl: url,
          originTitle: tab?.title ?? "",
          originReferrer: info.pageUrl ?? tab?.url ?? "",
        },
      },
    ]);
  } catch (error) {
    console.warn("MomoBako 收集失败", error);
    return error.message;
  }
}

function filenameFromUrl(url) {
  try {
    return decodeURIComponent(new URL(url).pathname.split("/").filter(Boolean).pop() ?? "") || undefined;
  } catch {
    return undefined;
  }
}
