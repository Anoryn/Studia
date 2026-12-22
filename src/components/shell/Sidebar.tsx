import { Menu, Modal, TextInput, Tooltip, useComputedColorScheme, useMantineColorScheme } from "@mantine/core";
import {
  IconBell,
  IconBooks,
  IconCalendarCheck,
  IconChevronRight,
  IconDownload,
  IconHistory,
  IconKeyboard,
  IconLayoutDashboard,
  IconLayoutSidebarLeftCollapse,
  IconLayoutSidebarLeftExpand,
  IconLogout,
  IconMessageCircle,
  IconMessageDots,
  IconMoon,
  IconNotebook,
  IconRepeat,
  IconRulerMeasure,
  IconSearch,
  IconSettings,
  IconSun,
  IconTarget,
  IconUser,
} from "@tabler/icons-react";
import { useEffect, useState, type ComponentType, type ReactElement } from "react";
import { Link, NavLink, useLocation, useNavigate } from "react-router-dom";
import { globalSearch, listMessages, type SearchResultItem } from "../../lib/studyApi";
import { useAuthStore } from "../../stores/authStore";
import { useUiStore } from "../../stores/uiStore";
import BrandMark from "../BrandMark";
import UpdateDialog from "../UpdateDialog";

interface NavItemDef {
  to: string;
  label: string;
  icon: ComponentType<{ size?: number; stroke?: number }>;
  active: (pathname: string, search: URLSearchParams) => boolean;
}

const SECTIONS: { title?: string; items: NavItemDef[] }[] = [
  {
    items: [
      { to: "/", label: "对话", icon: IconMessageCircle, active: (p) => p === "/" },
      { to: "/documents", label: "知识库", icon: IconBooks, active: (p) => p.startsWith("/documents") },
    ],
  },
  {
    title: "学习",
    items: [
      { to: "/study", label: "学习空间", icon: IconLayoutDashboard, active: (p) => p === "/study" },
      { to: "/plans", label: "学习计划", icon: IconTarget, active: (p) => p === "/plans" },
      { to: "/checkin", label: "打卡", icon: IconCalendarCheck, active: (p) => p === "/checkin" },
      { to: "/mistakes", label: "错题本", icon: IconNotebook, active: (p) => p === "/mistakes" },
      { to: "/review", label: "复习", icon: IconRepeat, active: (p) => p === "/review" },
    ],
  },
  {
    title: "AI 助手",
    items: [
      {
        to: "/assistant?tab=qa",
        label: "智能答疑",
        icon: IconMessageDots,
        active: (p, s) => p.startsWith("/assistant") && s.get("tab") !== "diagnosis",
      },
      {
        to: "/assistant?tab=diagnosis",
        label: "学习诊断",
        icon: IconRulerMeasure,
        active: (p, s) => p.startsWith("/assistant") && s.get("tab") === "diagnosis",
      },
    ],
  },
];

const COLLAPSE_KEY = "studia:sidebar-collapsed";

/** 唯一的导航面：左侧边栏按模块分组（对话 / 知识库 / 学习 / AI 助手），底部是消息、历史、设置与账号。 */
export default function Sidebar() {
  const { setColorScheme } = useMantineColorScheme();
  const scheme = useComputedColorScheme("light");
  const openDrawer = useUiStore((state) => state.openDrawer);
  const navigate = useNavigate();
  const location = useLocation();
  const search = new URLSearchParams(location.search);
  const token = useAuthStore((state) => state.token);
  const user = useAuthStore((state) => state.user);
  const logout = useAuthStore((state) => state.logout);
  const [unread, setUnread] = useState(0);
  const [updateOpen, setUpdateOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  // 跨模块全局搜索（知识库 / 错题 / 复习 / 计划 / 消息 / 对话）。
  const [searchOpen, setSearchOpen] = useState(false);
  const [keyword, setKeyword] = useState("");
  const [searchResults, setSearchResults] = useState<SearchResultItem[]>([]);
  const [searching, setSearching] = useState(false);

  useEffect(() => {
    if (!searchOpen) return;
    const trimmed = keyword.trim();
    if (!trimmed) {
      setSearchResults([]);
      setSearching(false);
      return;
    }
    let cancelled = false;
    setSearching(true);
    const id = setTimeout(() => {
      globalSearch(trimmed)
        .then((items) => {
          if (!cancelled) setSearchResults(items);
        })
        .catch(() => {
          if (!cancelled) setSearchResults([]);
        })
        .finally(() => {
          if (!cancelled) setSearching(false);
        });
    }, 250);
    return () => {
      cancelled = true;
      clearTimeout(id);
    };
  }, [keyword, searchOpen]);

  const openSearchResult = (item: SearchResultItem) => {
    setSearchOpen(false);
    setKeyword("");
    setSearchResults([]);
    navigate(item.route);
    if (item.kind === "chat") openDrawer();
  };

  const SEARCH_KIND_LABEL: Record<SearchResultItem["kind"], string> = {
    document: "知识库",
    mistake: "错题",
    review: "复习",
    plan: "计划",
    task: "任务",
    message: "消息",
    chat: "对话",
  };
  const [collapsed, setCollapsed] = useState(() => {
    try {
      return localStorage.getItem(COLLAPSE_KEY) === "true";
    } catch {
      return false;
    }
  });

  const isDark = scheme === "dark";
  const displayName = user?.nickname || user?.username || "已登录";
  const initial = displayName.slice(0, 1).toUpperCase();

  useEffect(() => {
    try {
      localStorage.setItem(COLLAPSE_KEY, String(collapsed));
    } catch {
      /* 忽略存储失败 */
    }
  }, [collapsed]);

  // 全局快捷键：在非输入状态下按 ? 打开快捷键说明（Esc 由 Mantine Modal 负责关闭）。
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "?" || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName?.toLowerCase();
      if (tag === "input" || tag === "textarea" || tag === "select" || target?.isContentEditable) return;
      event.preventDefault();
      setShortcutsOpen(true);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  useEffect(() => {
    if (!token) {
      setUnread(0);
      return;
    }
    let cancelled = false;
    listMessages()
      .then((items) => {
        if (!cancelled) setUnread(items.filter((item) => !item.read).length);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [token, location.pathname]);

  // 后台轮询发现新提醒（RootLayout 派发事件）时刷新未读角标。
  useEffect(() => {
    if (!token) return;
    const reload = () => {
      listMessages()
        .then((items) => setUnread(items.filter((item) => !item.read).length))
        .catch(() => undefined);
    };
    window.addEventListener("studia:messages-changed", reload);
    return () => window.removeEventListener("studia:messages-changed", reload);
  }, [token]);

  const withTip = (label: string, node: ReactElement) =>
    collapsed ? (
      <Tooltip label={label} position="right" offset={10} withArrow openDelay={200}>
        {node}
      </Tooltip>
    ) : (
      node
    );

  return (
    <>
    <aside className="ls-sidebar" data-collapsed={collapsed ? "true" : "false"} aria-label="侧边导航">
      <div className="ls-side-head">
        <Link to="/" className="ls-brand" aria-label="Studia 首页">
          <BrandMark size={26} />
          <span className="ls-brand-name">Studia</span>
        </Link>
      </div>

      <button
        type="button"
        className="ls-side-toggle"
        aria-label={collapsed ? "展开侧栏" : "收起侧栏"}
        title={collapsed ? "展开侧栏" : "收起侧栏"}
        onClick={() => setCollapsed((value) => !value)}
      >
        {collapsed ? (
          <IconLayoutSidebarLeftExpand size={14} stroke={1.9} />
        ) : (
          <IconLayoutSidebarLeftCollapse size={14} stroke={1.9} />
        )}
      </button>

      <nav className="ls-side-nav" aria-label="主导航">
        {SECTIONS.map((section, index) => (
          <div className="ls-side-group" key={section.title ?? `group-${index}`}>
            {section.title && <div className="ls-side-label">{section.title}</div>}
            {section.items.map(({ to, label, icon: Icon, active }) => {
              const isActive = active(location.pathname, search);
              return (
                <span key={to} style={{ display: "contents" }}>
                  {withTip(
                    label,
                    <NavLink
                      to={to}
                      className={`ls-side-item${isActive ? " is-active" : ""}`}
                      aria-current={isActive ? "page" : undefined}
                    >
                      <span className="ls-side-icon">
                        <Icon size={17} stroke={1.8} />
                      </span>
                      <span className="ls-side-text">{label}</span>
                    </NavLink>,
                  )}
                </span>
              );
            })}
          </div>
        ))}
      </nav>

      <div className="ls-side-foot">
        {withTip(
          "全局搜索",
          <button
            type="button"
            className="ls-side-item"
            onClick={() => setSearchOpen(true)}
          >
            <span className="ls-side-icon">
              <IconSearch size={17} stroke={1.8} />
            </span>
            <span className="ls-side-text">全局搜索</span>
          </button>,
        )}

        {withTip(
          unread > 0 ? `消息中心（${unread} 条未读）` : "消息中心",
          <NavLink
            to="/messages"
            className={`ls-side-item${location.pathname === "/messages" ? " is-active" : ""}`}
            aria-current={location.pathname === "/messages" ? "page" : undefined}
          >
            <span className="ls-side-icon">
              <IconBell size={17} stroke={1.8} />
              {unread > 0 &&
                (collapsed ? (
                  <span className="ls-side-dot" />
                ) : (
                  <span className="ls-side-badge">{unread > 99 ? "99+" : unread}</span>
                ))}
            </span>
            <span className="ls-side-text">消息中心</span>
          </NavLink>,
        )}

        {withTip(
          "历史对话",
          <button
            type="button"
            className="ls-side-item"
            data-tour="history-btn"
            onClick={openDrawer}
          >
            <span className="ls-side-icon">
              <IconHistory size={17} stroke={1.8} />
            </span>
            <span className="ls-side-text">历史对话</span>
          </button>,
        )}

        {withTip(
          "检查更新",
          <button
            type="button"
            className="ls-side-item"
            onClick={() => setUpdateOpen(true)}
          >
            <span className="ls-side-icon">
              <IconDownload size={17} stroke={1.8} />
            </span>
            <span className="ls-side-text">检查更新</span>
          </button>,
        )}

        <div className="ls-side-user-wrap">
          <Menu position="top-start" offset={8} width={208} radius="md" shadow="md" withArrow>
            <Menu.Target>
              {token
                ? withTip(
                    displayName,
                    <button type="button" className="ls-user" aria-label="账号菜单">
                      <span className="ls-avatar">{initial}</span>
                      <span className="ls-user-meta">
                        <span className="ls-user-name">{displayName}</span>
                        <span className="ls-user-sub">本地账号</span>
                      </span>
                      <IconChevronRight className="ls-user-chevron" size={14} stroke={1.9} />
                    </button>,
                  )
                : withTip(
                    "登录 / 注册",
                    <button type="button" className="ls-user" data-guest="true" aria-label="账号菜单">
                      <span className="ls-avatar" data-guest="true">
                        <IconUser size={15} stroke={1.8} />
                      </span>
                      <span className="ls-user-meta">
                        <span className="ls-user-name">未登录</span>
                        <span className="ls-user-sub">登录 / 注册</span>
                      </span>
                      <IconChevronRight className="ls-user-chevron" size={14} stroke={1.9} />
                    </button>,
                  )}
            </Menu.Target>
            <Menu.Dropdown>
              {token ? <Menu.Label>{displayName}</Menu.Label> : null}
              {!token && (
                <Menu.Item
                  leftSection={<IconUser size={15} stroke={1.8} />}
                  onClick={() => navigate("/login")}
                >
                  登录 / 注册
                </Menu.Item>
              )}
              <Menu.Item
                leftSection={<IconSettings size={15} stroke={1.8} />}
                onClick={() => navigate("/settings")}
              >
                设置
              </Menu.Item>
              <Menu.Item
                leftSection={<IconKeyboard size={15} stroke={1.8} />}
                onClick={() => setShortcutsOpen(true)}
              >
                快捷键
              </Menu.Item>
              <Menu.Item
                leftSection={
                  isDark ? (
                    <IconSun size={15} stroke={1.8} />
                  ) : (
                    <IconMoon size={15} stroke={1.8} />
                  )
                }
                onClick={() => setColorScheme(isDark ? "light" : "dark")}
              >
                {isDark ? "切换到浅色" : "切换到深色"}
              </Menu.Item>
              {token && (
                <>
                  <Menu.Divider />
                  <Menu.Item
                    color="red"
                    leftSection={<IconLogout size={15} stroke={1.8} />}
                    onClick={() => {
                      void logout().then(() => navigate("/"));
                    }}
                  >
                    退出登录
                  </Menu.Item>
                </>
              )}
            </Menu.Dropdown>
          </Menu>
        </div>
      </div>
    </aside>

    <UpdateDialog opened={updateOpen} onClose={() => setUpdateOpen(false)} />

    <Modal
      opened={searchOpen}
      onClose={() => setSearchOpen(false)}
      title="全局搜索"
      size="lg"
    >
      <TextInput
        autoFocus
        placeholder="搜索知识库文档、错题、复习、计划、消息、对话…"
        leftSection={<IconSearch size={15} stroke={1.8} />}
        value={keyword}
        onChange={(event) => setKeyword(event.currentTarget.value)}
      />
      <div style={{ marginTop: 12, display: "flex", flexDirection: "column", gap: 6, maxHeight: 420, overflowY: "auto" }}>
        {!token && (
          <div className="ls-muted" style={{ padding: "8px 2px" }}>
            登录后可使用跨模块全局搜索。
          </div>
        )}
        {token && searching && (
          <div className="ls-muted" style={{ padding: "8px 2px" }}>
            搜索中…
          </div>
        )}
        {token && !searching && keyword.trim() && searchResults.length === 0 && (
          <div className="ls-muted" style={{ padding: "8px 2px" }}>
            没有找到与「{keyword.trim()}」相关的内容
          </div>
        )}
        {searchResults.map((item) => (
          <button
            key={`${item.kind}-${item.id}`}
            type="button"
            className="ls-side-item"
            style={{ alignItems: "flex-start", textAlign: "left", height: "auto", padding: "8px 10px", gap: 8 }}
            onClick={() => openSearchResult(item)}
          >
            <span className="ls-side-icon" style={{ marginTop: 1 }}>
              <IconSearch size={14} stroke={1.8} />
            </span>
            <span style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
              <span style={{ fontWeight: 600, fontSize: 13 }}>
                {item.title}
                <span className="ls-chip" style={{ marginLeft: 6 }}>
                  {SEARCH_KIND_LABEL[item.kind]}
                </span>
              </span>
              <span className="ls-muted" style={{ fontSize: 12, whiteSpace: "normal", wordBreak: "break-word" }}>
                {item.snippet}
              </span>
            </span>
          </button>
        ))}
      </div>
    </Modal>

    <Modal
      opened={shortcutsOpen}
      onClose={() => setShortcutsOpen(false)}
      title="快捷键与操作提示"
      size="md"
    >
      <div className="ls-shortcut-list">
        {(
          [
            ["Enter", "发送消息（对话输入框内）"],
            ["Shift + Enter", "输入框内换行"],
            ["?", "打开本页（不在输入框内时）"],
            ["Esc", "关闭弹窗、抽屉与菜单"],
            ["点击停止", "生成回答过程中随时中断"],
            ["点击引用", "打开原文抽屉并高亮对应片段"],
          ] as const
        ).map(([keys, desc]) => (
          <div key={keys} className="ls-shortcut-row">
            <span className="ls-shortcut-keys">
              {keys.split(" + ").map((key) => (
                <kbd key={key}>{key}</kbd>
              ))}
            </span>
            <span className="ls-shortcut-desc">{desc}</span>
          </div>
        ))}
      </div>
    </Modal>
    </>
  );
}