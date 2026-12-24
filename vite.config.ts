import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri 在移动端调试时会注入 TAURI_DEV_HOST。
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig({
  // 视觉稿为原生 CSS（CSS 变量 + 类名），不引入 Tailwind 等工具类方案。
  plugins: [react()],

  // Tauri CLI 自己负责清屏，避免互相覆盖
  clearScreen: false,

  build: {
    // 首屏只含外壳 + 对话；第三方依赖按域拆成长期缓存 chunk（路由页面本身由 React.lazy 自动分包）。
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            { name: "vendor-react", test: /node_modules[\\/](react|react-dom|scheduler|react-router|react-router-dom)/ },
            { name: "vendor-mantine", test: /node_modules[\\/](@mantine|@floating-ui|@radix-ui)/ },
            { name: "vendor-markdown", test: /node_modules[\\/](katex|react-markdown|rehype-[^\\/]+|remark-[^\\/]+|unified|micromark[^\\/]*|mdast-[^\\/]+|hast-[^\\/]+|vfile[^\\/]*|unist-[^\\/]+|ccount|character-entities[^\\/]*|decode-named-character-reference|devlop|markdown-table|longest-streak|zwitch|html-url-attributes|estree-util[^\\/]+|style-to-js|style-to-object|inline-style-parser|property-information|space-separated-tokens|comma-separated-tokens|trim-lines|bail|trough|is-plain-obj|extend|@ungap[^\\/]+|parse5|entities)/ },
          ],
        },
      },
    },
  },

  server: {
    // Tauri 期望一个固定端口，端口被占用时直接失败而不是自动切换
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 排除后端源码、Cargo 产物与运行数据：target/ 下的 exe 被后端占用时，Windows 会报 EBUSY。
      ignored: ["**/src-tauri/**", "**/server/**", "**/target/**", "**/data/**"],
    },
  },
});
