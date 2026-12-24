import { Drawer, Text, UnstyledButton } from "@mantine/core";
import { notifications } from "@mantine/notifications";
import { IconDownload, IconPlus, IconX } from "@tabler/icons-react";
import { useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { writeTextFile } from "../../lib/studyApi";
import { useHistoryStore } from "../../stores/historyStore";
import { useUiStore } from "../../stores/uiStore";
import { groupSessions } from "../../types/session";
import IconButton from "../topbar/IconButton";
import DrawerFooter from "./DrawerFooter";
import DrawerSearch from "./DrawerSearch";
import HistoryList from "./HistoryList";

/** 左侧滑出抽屉：只装「会话」——搜索 + 新对话 + 列表 + 底部账号。 */
export default function HistoryDrawer() {
  const drawerOpen = useUiStore((state) => state.drawerOpen);
  const closeDrawer = useUiStore((state) => state.closeDrawer);

  const sessions = useHistoryStore((state) => state.sessions);
  const currentSessionId = useHistoryStore((state) => state.currentSessionId);
  const createSession = useHistoryStore((state) => state.createSession);
  const selectSession = useHistoryStore((state) => state.selectSession);
  const renameSession = useHistoryStore((state) => state.renameSession);
  const togglePin = useHistoryStore((state) => state.togglePin);
  const deleteSession = useHistoryStore((state) => state.deleteSession);

  const [query, setQuery] = useState("");
  const navigate = useNavigate();

  const groups = useMemo(() => groupSessions(sessions, query), [sessions, query]);

  const searching = query.trim() !== "";
  const emptyLabel = searching ? "没有匹配的会话" : "暂无对话";

  const goTo = (path: string) => {
    closeDrawer();
    navigate(path);
  };

  /** 把当前会话导出为 Markdown 文件（走系统保存对话框 + 后端写文件）。 */
  const exportCurrent = async () => {
    const session = sessions.find((item) => item.id === currentSessionId);
    if (!session || session.messages.length === 0) {
      notifications.show({ message: "当前对话还没有内容", color: "yellow" });
      return;
    }
    try {
      const { save } = await import("@tauri-apps/plugin-dialog");
      const safeTitle = (session.title || "对话").replace(/[\\/:*?"<>|]/g, "_");
      const target = await save({
        defaultPath: `${safeTitle}.md`,
        filters: [{ name: "Markdown", extensions: ["md"] }],
      });
      if (!target) return;
      const lines: string[] = [`# ${session.title || "对话记录"}`, ""];
      for (const message of session.messages) {
        lines.push(message.role === "user" ? "## 我" : "## Studia", "", message.text, "");
      }
      await writeTextFile(target, lines.join("\n"));
      notifications.show({ message: "当前对话已导出为 Markdown", color: "green" });
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : "导出失败（仅桌面应用支持）",
        color: "red",
      });
    }
  };

  return (
    <Drawer
      opened={drawerOpen}
      onClose={closeDrawer}
      position="left"
      size={320}
      padding={0}
      withCloseButton={false}
      overlayProps={{ backgroundOpacity: 1, blur: 2, style: { backgroundColor: "var(--scrim)" } }}
      styles={{
        content: {
          backgroundColor: "var(--surface)",
          borderRight: "1px solid var(--line)",
        },
        body: {
          display: "flex",
          flexDirection: "column",
          height: "100%",
          padding: 0,
          overflow: "hidden",
        },
      }}
    >
      <div className="ls-drawer-header">
        <Text className="ls-drawer-title">对话历史</Text>
        <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
          <IconButton label="导出当前对话" icon={IconDownload} onClick={() => void exportCurrent()} size={28} iconSize={16} />
          <IconButton label="关闭" icon={IconX} onClick={closeDrawer} size={28} iconSize={16} />
        </div>
      </div>

      <UnstyledButton
        className="ls-new-chat"
        onClick={() => {
          createSession();
          goTo("/chat");
        }}
      >
        <IconPlus size={15} stroke={2} />
        新对话
      </UnstyledButton>

      <DrawerSearch onQueryChange={setQuery} />

      {groups.length === 0 && (
        <Text className="ls-history-label" px={20} pt={6} pb={6}>
          {emptyLabel}
        </Text>
      )}

      <HistoryList
        groups={groups}
        activeId={currentSessionId ?? undefined}
        onSelect={(id) => { selectSession(id); goTo("/chat"); }}
        onRename={renameSession}
        onTogglePin={togglePin}
        onDelete={deleteSession}
      />

      <DrawerFooter onNavigate={goTo} />
    </Drawer>
  );
}
