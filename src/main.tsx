import React from "react";
import ReactDOM from "react-dom/client";
import { MantineProvider, localStorageColorSchemeManager } from "@mantine/core";
import { Notifications } from "@mantine/notifications";
import { BrowserRouter } from "react-router-dom";
import App from "./App";
import { AccentSync } from "./lib/accent";
import { useHistoryStore } from "./stores/historyStore";
// 只为触发模块求值：settingsStore 在模块加载时同步读一次 localStorage，
// 显式引入保证「启动就读」，不依赖某个页面碰巧先 import 到它。
import "./stores/settingsStore";
import { hydrateAuth } from "./stores/authStore";
import { COLOR_SCHEME_STORAGE_KEY, theme } from "./theme";
import "@mantine/core/styles.css";
import "@mantine/notifications/styles.css";
import "katex/dist/katex.min.css";
import "@fontsource-variable/inter";
import "@fontsource-variable/noto-sans-sc";
import "./styles/tokens.css";
import "./styles/theme.css";
import "./styles/reading.css";
import "./styles/learning.css";
import "./styles/papers.css";
import "./styles/qa-history.css";

// 启动就读一次会话历史。纯浏览器里读不到会降级成内存态，不阻塞渲染。
void useHistoryStore.getState().hydrate();
// 有本地令牌时恢复当前用户信息（失效则自动清理）。
hydrateAuth();

const colorSchemeManager = localStorageColorSchemeManager({
  key: COLOR_SCHEME_STORAGE_KEY,
});

const container = document.getElementById("root");
if (!container) {
  throw new Error("root container #root not found");
}

ReactDOM.createRoot(container).render(
  <React.StrictMode>
    <MantineProvider
      theme={theme}
      defaultColorScheme="light"
      colorSchemeManager={colorSchemeManager}
    >
      <AccentSync />
      {/* 设置页用 notifications.show 提示「已保存」，容器必须挂在根部。 */}
      <Notifications position="top-right" />
      <BrowserRouter>
        <App />
      </BrowserRouter>
    </MantineProvider>
  </React.StrictMode>,
);
