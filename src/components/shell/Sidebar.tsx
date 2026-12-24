import { Menu, Modal, TextInput, Tooltip, useComputedColorScheme, useMantineColorScheme } from "@mantine/core";
import {
  IconBooks,
  IconChevronDown,
  IconFeather,
  IconHistory,
  IconHome,
  IconLogout,
  IconMessageCircle,
  IconMessageDots,
  IconMoon,
  IconSearch,
  IconSettings,
  IconSun,
  IconUser,
} from "@tabler/icons-react";
import { useEffect, useState } from "react";
import { Link, NavLink, useNavigate } from "react-router-dom";
import { globalSearch, type SearchResultItem } from "../../lib/studyApi";
import { useAuthStore } from "../../stores/authStore";
import { useUiStore } from "../../stores/uiStore";
import BrandMark from "../BrandMark";

export default function TopNavigation() {
  const { setColorScheme } = useMantineColorScheme();
  const scheme = useComputedColorScheme("light");
  const openDrawer = useUiStore((state) => state.openDrawer);
  const navigate = useNavigate();
  const token = useAuthStore((state) => state.token);
  const user = useAuthStore((state) => state.user);
  const logout = useAuthStore((state) => state.logout);
  // 跨模块全局搜索（知识库 / 对话）。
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
    navigate(item.kind === "chat" ? "/chat" : item.route);
    if (item.kind === "chat") openDrawer();
  };

  const SEARCH_KIND_LABEL: Record<SearchResultItem["kind"], string> = {
    document: "知识库",
    chat: "对话",
  };
  const isDark = scheme === "dark";
  const displayName = user?.nickname || user?.username || "已登录";
  const initial = displayName.slice(0, 1).toUpperCase();
  // Ctrl + K 打开全局搜索。
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setSearchOpen(true);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  return (
    <>
      <header className="masthead">
        <Link to="/" className="wordmark" aria-label="Studia 首页">
          <BrandMark size={35} />
          Studia
        </Link>
        <nav className="primary-nav" aria-label="主导航">
          <NavLink to="/" end><IconHome />首页</NavLink>
          <NavLink to="/chat"><IconMessageCircle />对话</NavLink>
          <NavLink to="/documents"><IconBooks />知识库</NavLink>
          <NavLink to="/papers"><IconFeather />创作论文</NavLink>
          <NavLink to="/assistant"><IconMessageDots />AI 助手</NavLink>
        </nav>

        <div className="utility-nav">
          <Tooltip label="全局搜索">
            <button type="button" aria-label="全局搜索" onClick={() => setSearchOpen(true)}><IconSearch /></button>
          </Tooltip>
          <Tooltip label="历史对话">
            <button type="button" aria-label="历史对话" data-tour="history-btn" onClick={openDrawer}><IconHistory /></button>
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
        placeholder="搜索知识库文档、对话…"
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

    </>
  );
}
