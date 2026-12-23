import { Menu, Modal, TextInput, Tooltip, useComputedColorScheme, useMantineColorScheme } from "@mantine/core";
import {
  IconBell,
  IconBooks,
  IconCalendarCheck,
  IconChevronDown,
  IconFeather,
  IconHistory,
  IconKeyboard,
  IconSchool,
  IconLogout,
  IconMessageCircle,
  IconMessageDots,
  IconMoon,
  IconNotebook,
  IconRepeat,
  IconChartLine,
  IconSearch,
  IconSettings,
  IconSun,
  IconTarget,
  IconUser,
} from "@tabler/icons-react";
import { useEffect, useState } from "react";
import { Link, NavLink, useLocation, useNavigate } from "react-router-dom";
import { globalSearch, listMessages, type SearchResultItem } from "../../lib/studyApi";
import { useAuthStore } from "../../stores/authStore";
import { useUiStore } from "../../stores/uiStore";
import BrandMark from "../BrandMark";

const lessons = [
  { to: "/plans", label: "学习计划", icon: IconTarget },
  { to: "/checkin", label: "每日打卡", icon: IconCalendarCheck },
  { to: "/mistakes", label: "错题本", icon: IconNotebook },
  { to: "/review", label: "复习计划", icon: IconRepeat },
];
const assistant = [
  { to: "/assistant?tab=qa", label: "智能答疑", icon: IconMessageDots },
  { to: "/assistant?tab=diagnosis", label: "学习诊断", icon: IconChartLine },
];

/** 保留学习空间的直达入口，箭头菜单可直接跳转到具体工具。 */
export default function TopNavigation() {
  const { setColorScheme } = useMantineColorScheme();
  const scheme = useComputedColorScheme("light");
  const openDrawer = useUiStore((state) => state.openDrawer);
  const navigate = useNavigate();
  const location = useLocation();
  const { pathname } = location;
  const token = useAuthStore((state) => state.token);
  const user = useAuthStore((state) => state.user);
  const logout = useAuthStore((state) => state.logout);
  const [unread, setUnread] = useState(0);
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
  const isDark = scheme === "dark";
  const displayName = user?.nickname || user?.username || "已登录";
  const initial = displayName.slice(0, 1).toUpperCase();
  // 全局快捷键：在非输入状态下按 ? 打开快捷键说明（Esc 由 Mantine Modal 负责关闭）。
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setSearchOpen(true);
        return;
      }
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

  return (
    <>
      <header className="masthead">
        <Link to="/" className="wordmark" aria-label="Studia 首页">
          <BrandMark size={35} />
          Studia
        </Link>
        <nav className="primary-nav" aria-label="主导航">
          <NavLink to="/" end><IconMessageCircle />对话</NavLink>
          <NavLink to="/documents"><IconBooks />知识库</NavLink>
          <NavLink to="/papers"><IconFeather />创作论文</NavLink>
          {[
            { title: "学习空间", menu: "学习工具", icon: IconSchool, to: "/study", items: lessons,
              active: pathname === "/study" || lessons.some((item) => item.to === pathname) },
            { title: "AI 助手", menu: "AI 助手功能", icon: IconMessageDots, to: assistant[0].to, items: assistant,
              active: pathname === "/assistant" },
          ].map(({ title, menu, icon: Icon, to, items, active }) => (
            <div className={active ? "nav-group active" : "nav-group"} key={to}>
              <Link to={to} aria-current={active ? "location" : undefined}><Icon />{title}</Link>
              <Menu position="bottom" offset={12} width={174}>
                <Menu.Target>
                  <button type="button" aria-label={menu}><IconChevronDown size={14} /></button>
                </Menu.Target>
                <Menu.Dropdown>
                  {items.map(({ to, label, icon: ItemIcon }) => (
                    <Menu.Item key={to} component={Link} to={to} leftSection={<ItemIcon size={17} stroke={1.7} />}>
                      {label}
                    </Menu.Item>
                  ))}
                </Menu.Dropdown>
              </Menu>
            </div>
          ))}
        </nav>

        <div className="utility-nav">
          <Tooltip label="全局搜索 · Ctrl + K">
            <button type="button" aria-label="全局搜索" onClick={() => setSearchOpen(true)}><IconSearch /></button>
          </Tooltip>
          <Tooltip label="历史对话">
            <button type="button" aria-label="历史对话" data-tour="history-btn" onClick={openDrawer}><IconHistory /></button>
          </Tooltip>
          <Tooltip label="消息中心">
            <NavLink to="/messages" aria-label={unread ? `消息中心，${unread} 条未读` : "消息中心"}>
              <IconBell />
              {unread > 0 && <span className="unread">{unread > 99 ? "99+" : unread}</span>}
            </NavLink>
          </Tooltip>
          <Menu position="bottom-end" offset={12} width={210}>
            <Menu.Target>
              <button type="button" className="account" aria-label="账号菜单">
                {token ? (
                  <span className="ls-avatar">{user?.avatarUrl ? <img src={user.avatarUrl} alt="" /> : initial}</span>
                ) : <IconUser />}
                <span>{token ? displayName : "登录"}</span>
                <IconChevronDown size={14} />
              </button>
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
      </header>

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
            <button className="text-link" type="button" onClick={() => navigate("/login")}>登录</button>后可搜索全部学习资料与记录。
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
            className="search-hit"
            style={{ alignItems: "flex-start", textAlign: "left", height: "auto", padding: "8px 10px", gap: 8 }}
            onClick={() => openSearchResult(item)}
          >
            <span className="search-icon" style={{ marginTop: 1 }}>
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
            ["Ctrl + K", "全局搜索"],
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
