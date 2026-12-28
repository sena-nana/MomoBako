import { defineConfig } from "vitepress";

const repository = process.env.GITHUB_REPOSITORY?.split("/")[1];
const isProjectPages = repository && !repository.endsWith(".github.io");
const base = process.env.GITHUB_ACTIONS && isProjectPages ? `/${repository}/` : "/";

export default defineConfig({
  title: "MomoBako",
  description: "NanaUI native desktop resource library workspace.",
  base,
  themeConfig: {
    nav: [
      { text: "架构", link: "/architecture" },
      { text: "API", link: "/api-design" },
      { text: "样式", link: "/design/style-standard" },
    ],
    sidebar: [
      {
        text: "MomoBako",
        items: [
          { text: "概览", link: "/" },
          { text: "产品定位", link: "/product" },
          { text: "插件界面方案", link: "/plugin-ui-proposal" },
          { text: "架构", link: "/architecture" },
          { text: "API 设计", link: "/api-design" },
          { text: "样式标准", link: "/design/style-standard" },
          { text: "行为和外观约定", link: "/nana-behavior" },
          { text: "整体检查", link: "/project-review" },
          { text: "接下来的方案", link: "/next-plan" },
          { text: "接下来的架构变更", link: "/next-architecture" },
          { text: "补齐 Eagle 差距的方案", link: "/eagle-gap-plan" },
        ],
      },
    ],
    socialLinks: [],
  },
});
