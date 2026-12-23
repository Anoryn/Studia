import { notifications } from "@mantine/notifications";
import { useEffect } from "react";
import { Outlet, useLocation, useNavigate } from "react-router-dom";
import { driver } from "driver.js";
import "driver.js/dist/driver.css";
import HistoryDrawer from "../components/drawer/HistoryDrawer";
import ErrorBoundary from "../components/ErrorBoundary";
import TopNavigation from "../components/shell/Sidebar";
import { listMessages } from "../lib/studyApi";
import { useAuthStore } from "../stores/authStore";
import { useHistoryStore } from "../stores/historyStore";

const TOUR_KEY = "studia:tour-completed";
const REMINDER_SEEN_KEY = "studia:reminder-seen";
const REMINDER_POLL_MS = 60_000;
/** 同一轮最多弹 3 条，其余留给「消息」页查看。 */
const REMINDER_TOAST_LIMIT = 3;

function readSeenReminders(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(REMINDER_SEEN_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

function writeSeenReminders(ids: string[]): void {
  try {
    localStorage.setItem(REMINDER_SEEN_KEY, JSON.stringify(ids.slice(-200)));
  } catch {
    // 存不下就算了，最多重复弹一次
  }
}

/** 通过 Tauri 通知插件发 Windows 系统通知；首次会请求权限，失败或非桌面环境静默跳过。 */
async function pushNativeNotifications(items: { title: string; content: string }[]): Promise<void> {
  try {
    const mod = await import("@tauri-apps/plugin-notification");
    let granted = await mod.isPermissionGranted();
    if (!granted) granted = (await mod.requestPermission()) === "granted";
    if (!granted) return;
    for (const item of items) {
      mod.sendNotification({ title: item.title, body: item.content });
    }
  } catch {
    // 浏览器预览 / 冒烟测试没有 Tauri 插件
  }
}

function getTourSteps() {
  const allSteps = [
    {
      element: '[data-tour="history-btn"]',
      popover: {
        title: "历史会话",
        description: "过往问答记录保存在这里，随时回顾。",
        side: "bottom" as const,
        align: "start" as const,
      },
    },
    {
      element: '[data-tour="new-chat-btn"]',
      popover: {
        title: "新建对话",
        description: "创建新的独立会话，上下文互不干扰。",
        side: "bottom" as const,
        align: "end" as const,
      },
    },
    {
      element: '[data-tour="chat-input"]',
      popover: {
        title: "开始提问",
        description: "输入问题，系统基于本地知识库检索回答。",
        side: "top" as const,
      },
    },
    {
      element: '[data-tour="chat-attach"]',
      popover: {
        title: "上传文档",
        description: "选择要加入知识库的文件。也可以在知识库页面拖入资料。",
        side: "top" as const,
      },
    },
  ];
  // 只保留当前 DOM 中实际存在的目标元素（如「新对话」仅在聊天页出现）。
  return allSteps.filter((step) => document.querySelector(step.element) !== null);
}

function startTour() {
  const steps = getTourSteps();
  if (steps.length === 0) return;

  const driverObj = driver({
    showProgress: true,
    progressText: "{{current}} / {{total}}",
    popoverClass: "study-tour",
    nextBtnText: "下一步",
    prevBtnText: "上一步",
    doneBtnText: "完成",
    steps,
    onDestroyed: () => localStorage.setItem(TOUR_KEY, "true"),
  });
  driverObj.drive();
}

export default function RootLayout() {
  const navigate = useNavigate();
  const location = useLocation();
  const token = useAuthStore((state) => state.token);

  // 学习提醒：登录后每 60 秒拉一次消息，把新的未读提醒以系统内通知弹窗呈现（点击进入消息页）。
  // 不依赖 Tauri 系统通知权限；应用在前台时即可看到。已弹过的提醒记在 localStorage，避免重复打扰。
  useEffect(() => {
    if (!token) return;
    let cancelled = false;

    const poll = async () => {
      try {
        const items = await listMessages();
        if (cancelled) return;
        const unseen = items.filter(
          (item) => item.type === "reminder" && !item.read,
        );
        if (unseen.length === 0) return;
        const seen = readSeenReminders();
        const fresh = unseen.filter((item) => !seen.includes(item.id));
        if (fresh.length === 0) return;
        const shown = fresh.slice(0, REMINDER_TOAST_LIMIT);
        for (const item of shown) {
          notifications.show({
            id: `reminder-${item.id}`,
            title: item.title,
            message: item.content,
            color: "orange",
            autoClose: 8000,
            onClick: () => navigate("/messages"),
          });
        }
        // 同时发系统原生通知：窗口隐藏到托盘时也能看到提醒（非 Tauri 环境自动忽略）。
        void pushNativeNotifications(shown);
        // 只标记实际发出的提醒，其余留待下一轮，避免漏弹。
        writeSeenReminders([...seen, ...shown.map((item) => item.id)]);
        // 通知顶栏刷新未读角标。
        window.dispatchEvent(new CustomEvent("studia:messages-changed"));
      } catch {
        // 后端未就绪或离线：下一轮再试
      }
    };

    void poll();
    const timer = setInterval(() => void poll(), REMINDER_POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [token, navigate]);

  // 首次启动：还没走过首启向导时，自动跳到全屏向导页。
  useEffect(() => {
    if (!localStorage.getItem("studia:onboarded")) {
      navigate("/welcome", { replace: true });
    }
  }, [navigate]);

  // 首次打开时自动启动新手引导。
  useEffect(() => {
    if (!localStorage.getItem(TOUR_KEY)) {
      const id = setTimeout(() => startTour(), 300);
      return () => clearTimeout(id);
    }
  }, []);

  // 关窗时把还在 debounce 里的会话变更立刻写盘。
  useEffect(() => {
    const flush = () => {
      void useHistoryStore.getState().flush();
    };
    window.addEventListener("beforeunload", flush);
    return () => window.removeEventListener("beforeunload", flush);
  }, []);

  return (
    <>
      <HistoryDrawer />
      <div className="ls-shell">
        <TopNavigation />
        <main className="ls-main">
          <ErrorBoundary resetKey={`${location.pathname}${location.search}`}>
            <Outlet />
          </ErrorBoundary>
        </main>
      </div>
    </>
  );
}