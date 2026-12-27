// 右键菜单：把图片或链接收进 MomoBako，进展和结果留给弹窗显示。

import { collect, resume } from "./collecting.js";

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
  // 文件名由 MomoBako 从网址里取，它会换掉存不下的字。
  await collect([
    {
      kind: "remoteUrl",
      url,
      // 内网的地址只有内网的网页能指过去，MomoBako 靠这两个判断。
      pageUrl: info.pageUrl ?? tab?.url,
      frameUrl: info.frameUrl,
      metadata: {
        sourceUrl: url,
        originTitle: tab?.title ?? "",
        originReferrer: info.pageUrl ?? tab?.url ?? "",
      },
    },
  ]);
});

resume();
