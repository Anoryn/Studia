import { createTheme, type MantineColorsTuple } from "@mantine/core";

/** 首次加载的松绿色板，后续由用户的强调色选择同步。 */
const brand: MantineColorsTuple = [
  "#e3f0e7", "#d3ebdc", "#b4d7c5", "#9ddabc", "#88cfaf",
  "#418971", "#1c6555", "#114d41", "#123f35", "#0c342c",
];

/** 中性暖灰：与 tokens.css 的 ink / line 对齐，避免冷灰「后台感」。 */
const gray: MantineColorsTuple = [
  "#fafaf9",
  "#f5f4f2",
  "#edebe8",
  "#e7e5e4",
  "#d6d3d1",
  "#a8a29e",
  "#78716c",
  "#57534e",
  "#44403c",
  "#1c1917",
];

/** 夜间墨绿。 */
const dark: MantineColorsTuple = [
  "#f4f4f5",
  "#e4e4e7",
  "#bfcdc6",
  "#71857e",
  "#465e56",
  "#2e4740",
  "#223934",
  "#1b2d29",
  "#172622",
  "#14211f",
];

const FONT_FAMILY =
  "'Inter Variable', 'Inter', 'Noto Sans SC Variable', 'Noto Sans SC', -apple-system, 'Segoe UI', 'PingFang SC', 'Microsoft YaHei UI', 'Microsoft YaHei', sans-serif";

/** 全局主题：色板 / 圆角 / 字阶 / 组件默认值。 */
export const theme = createTheme({
  primaryColor: "brand",
  primaryShade: { light: 6, dark: 4 },
  colors: { brand, gray, dark },
  defaultRadius: "sm",
  radius: {
    xs: "4px",
    sm: "10px",
    md: "12px",
    lg: "18px",
    xl: "20px",
  },
  fontFamily: FONT_FAMILY,
  fontFamilyMonospace: "ui-monospace, SFMono-Regular, 'Cascadia Mono', Consolas, monospace",
  fontSizes: {
    xs: "12px",
    sm: "13px",
    md: "14px",
    lg: "16px",
    xl: "20px",
  },
  headings: {
    fontFamily: FONT_FAMILY,
    fontWeight: "700",
    sizes: {
      h1: { fontSize: "24px", lineHeight: "1.3" },
      h2: { fontSize: "20px", lineHeight: "1.35" },
      h3: { fontSize: "16px", lineHeight: "1.4" },
      h4: { fontSize: "14px", lineHeight: "1.45" },
      h5: { fontSize: "13px", lineHeight: "1.5" },
    },
  },
  black: "#1c1917",
  white: "#ffffff",
  cursorType: "pointer",
  components: {
    Button: {
      defaultProps: { radius: "sm" },
    },
    ActionIcon: {
      defaultProps: { variant: "subtle", color: "gray" },
    },
    TextInput: { defaultProps: { radius: "sm", size: "sm" } },
    Textarea: { defaultProps: { radius: "sm", size: "sm" } },
    Select: { defaultProps: { radius: "sm", size: "sm" } },
    NumberInput: { defaultProps: { radius: "sm", size: "sm" } },
    Input: { defaultProps: { radius: "sm", size: "sm" } },
    Modal: { defaultProps: { radius: "lg", centered: true, overlayProps: { backgroundOpacity: 0.45, blur: 2 } } },
    Menu: { defaultProps: { radius: "md", shadow: "md" } },
    Tooltip: { defaultProps: { withArrow: true, openDelay: 300 } },
    Progress: { defaultProps: { radius: "xl" } },
    Switch: { defaultProps: { radius: "sm" } },
  },
});

/** localStorage 持久化用的 key，沿用旧键名，用户的选择继续生效。 */
export const COLOR_SCHEME_STORAGE_KEY = "studia:theme";