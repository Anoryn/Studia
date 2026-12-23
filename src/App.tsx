import { lazy, Suspense, useEffect, type ReactNode } from "react";
import { notifications } from "@mantine/notifications";
import { Navigate, Route, Routes, useLocation } from "react-router-dom";
import { SkeletonCard } from "./components/Skeleton";
import { checkForUpdateOnStartup, isUpdaterSupported } from "./lib/updater";
import RootLayout from "./layouts/RootLayout";
import ChatPage from "./pages/ChatPage";
import { useAuthStore } from "./stores/authStore";

// 除首屏对话页外全部按路由懒加载：首包只含外壳 + 对话，其余页面与 KaTeX / 图标按需加载。
const AssistantPage = lazy(() => import("./pages/AssistantPage"));
const CheckinPage = lazy(() => import("./pages/CheckinPage"));
const DocumentsPage = lazy(() => import("./pages/DocumentsPage"));
const LoginPage = lazy(() => import("./pages/LoginPage"));
const MessagesPage = lazy(() => import("./pages/MessagesPage"));
const MistakesPage = lazy(() => import("./pages/MistakesPage"));
const PapersPage = lazy(() => import("./pages/PapersPage"));
const PlansPage = lazy(() => import("./pages/PlansPage"));
const ReviewPage = lazy(() => import("./pages/ReviewPage"));
const SettingsPage = lazy(() => import("./pages/SettingsPage"));
const StudyPage = lazy(() => import("./pages/StudyPage"));
const WelcomePage = lazy(() => import("./pages/WelcomePage"));

/** 学习相关页面需要本地账号登录；未登录时跳转到登录页并记住来路。 */
function RequireAuth({ children }: { children: ReactNode }) {
  const token = useAuthStore((state) => state.token);
  const location = useLocation();
  if (!token) {
    return <Navigate to="/login" replace state={{ from: location.pathname + location.search }} />;
  }
  return <>{children}</>;
}

/** 路由懒加载时的占位骨架（与内容页同宽的扫光骨架屏，避免切换时白屏闪动）。 */
function RouteFallback() {
  return (
    <div className="ls-page">
      <div className="ls-page-inner">
        <div className="ls-stack">
          <SkeletonCard lines={2} padding={20} linesWidth={["22%", "56%"]} />
          <SkeletonCard lines={4} />
        </div>
      </div>
    </div>
  );
}

export default function App() {
  useEffect(() => {
    if (!isUpdaterSupported()) return;
    let cancelled = false;
    void checkForUpdateOnStartup()
      .then((update) => {
        if (cancelled || !update) return;
        notifications.show({
          id: "studia-update-available",
          title: "发现新版本",
          message: `Studia v${update.version} 已发布，前往「设置 → 关于与更新」查看更新内容。`,
          color: "blue",
          autoClose: 10000,
        });
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <Suspense fallback={<RouteFallback />}>
      <Routes>
        {/* 首启向导独立全屏（独立于主导航） */}
        <Route path="/welcome" element={<WelcomePage />} />
        <Route path="/login" element={<LoginPage />} />
        <Route element={<RootLayout />}>
          <Route path="/" element={<ChatPage />} />
          <Route path="/documents" element={<DocumentsPage />} />
          {/* 创作论文：草稿保存在本机，游客也可使用 */}
          <Route path="/papers" element={<PapersPage />} />
          {/* 兼容旧链接：统一收敛到新入口 */}
          <Route path="/models" element={<Navigate to="/settings" replace />} />
          <Route path="/qa" element={<Navigate to="/assistant?tab=qa" replace />} />
          <Route path="/diagnosis" element={<Navigate to="/assistant?tab=diagnosis" replace />} />
          <Route path="/study" element={<RequireAuth><StudyPage /></RequireAuth>} />
          <Route path="/plans" element={<RequireAuth><PlansPage /></RequireAuth>} />
          <Route path="/checkin" element={<RequireAuth><CheckinPage /></RequireAuth>} />
          <Route path="/mistakes" element={<RequireAuth><MistakesPage /></RequireAuth>} />
          <Route path="/review" element={<RequireAuth><ReviewPage /></RequireAuth>} />
          <Route path="/messages" element={<RequireAuth><MessagesPage /></RequireAuth>} />
          {/* AI 助手：答疑 + 诊断合并为同一入口，由顶栏切换（?tab=qa|diagnosis） */}
          <Route path="/assistant" element={<RequireAuth><AssistantPage /></RequireAuth>} />
          <Route path="/settings" element={<SettingsPage />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Route>
      </Routes>
    </Suspense>
  );
}
