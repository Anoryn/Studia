import { useEffect } from "react";
import { Outlet, useLocation, useNavigate } from "react-router-dom";
import { driver } from "driver.js";
import "driver.js/dist/driver.css";
import HistoryDrawer from "../components/drawer/HistoryDrawer";
import ErrorBoundary from "../components/ErrorBoundary";
import TopNavigation from "../components/shell/Sidebar";
import { useHistoryStore } from "../stores/historyStore";

const TOUR_KEY = "studia:tour-completed";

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

  // 首次启动：还没走过首启向导时，自动跳到全屏向导页。
  useEffect(() => {
    if (!localStorage.getItem("studia:onboarded")) {
      navigate("/welcome", { replace: true });
    }
  }, [navigate]);

  // 首次进入对话时启动引导，确保输入框等目标已经挂载。
  useEffect(() => {
    if (location.pathname === "/chat" && !localStorage.getItem(TOUR_KEY)) {
      const id = setTimeout(() => startTour(), 300);
      return () => clearTimeout(id);
    }
  }, [location.pathname]);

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
