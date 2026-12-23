import {
  Alert,
  Button,
  Modal,
  NumberInput,
  PasswordInput,
  Switch,
  TextInput,
  useComputedColorScheme,
  useMantineColorScheme,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconCheck,
  IconCloudDown,
  IconDatabase,
  IconDownload,
  IconInfoCircle,
  IconMoon,
  IconRefresh,
  IconRestore,
  IconSparkles,
  IconSun,
  IconTrash,
  IconUpload,
  IconUser,
} from "@tabler/icons-react";
import { useCallback, useEffect, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import BrandMark from "../components/BrandMark";
import PageShell from "../components/PageShell";
import { SkeletonCard } from "../components/Skeleton";
import UpdateDialog from "../components/UpdateDialog";
import { getSettings, updateSettings, type SettingsView } from "../lib/api";
import {
  deleteAccount,
  exportBackup,
  getAutostart,
  restoreBackup,
  setAutostart,
  updateProfile,
} from "../lib/studyApi";
import { ACCENT_OPTIONS, useAccentStore } from "../lib/accent";
import { UPDATE_ANNOUNCEMENTS } from "../lib/changelog";
import { request } from "../lib/http";
import { useAuthStore } from "../stores/authStore";
import { selectTopK, useSettingsStore } from "../stores/settingsStore";
import { TOP_K_MAX, TOP_K_MIN } from "../types/settings";
import "../styles/settings.css";

type TabKey = "general" | "data" | "account" | "about";

const SAVED_NOTIFICATION_ID = "settings-saved";

/** 把内部备份文件名转成用户能看懂的类型，不在界面暴露文件名和目录结构。 */
function backupLabel(name: string): string {
  if (name.startsWith("manual-")) return "手动备份";
  if (name.startsWith("studia-week-")) return "每周自动备份";
  if (/^studia-\d{8}\.db$/.test(name)) return "每日自动备份";
  if (name.startsWith("pre-migrate-")) return "版本升级前备份";
  if (name.startsWith("pre-restore-")) return "恢复前自动备份";
  return "数据库备份";
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** 把用户选择的头像图片居中裁切并压缩成 256×256 的 JPEG data URL。 */
async function prepareAvatar(file: File): Promise<string> {
  if (!file.type.startsWith("image/")) {
    throw new Error("请选择图片文件");
  }
  if (file.size > 8 * 1024 * 1024) {
    throw new Error("图片不能超过 8 MB");
  }
  const objectUrl = URL.createObjectURL(file);
  try {
    const image = new Image();
    await new Promise<void>((resolve, reject) => {
      image.onload = () => resolve();
      image.onerror = () => reject(new Error("图片读取失败，请换一张图片"));
      image.src = objectUrl;
    });
    const size = 256;
    const canvas = document.createElement("canvas");
    canvas.width = size;
    canvas.height = size;
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("无法处理图片");
    const side = Math.min(image.naturalWidth, image.naturalHeight);
    const sx = (image.naturalWidth - side) / 2;
    const sy = (image.naturalHeight - side) / 2;
    ctx.drawImage(image, sx, sy, side, side, 0, 0, size, size);
    return canvas.toDataURL("image/jpeg", 0.86);
  } finally {
    URL.revokeObjectURL(objectUrl);
  }
}

function SectionCard({
  title,
  subtitle,
  extra,
  children,
}: {
  title: string;
  subtitle?: string;
  extra?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="ls-card ls-card-pad">
      <div className="ls-card-head">
        <div>
          <div className="ls-section-title" style={{ fontSize: 15 }}>
            {title}
          </div>
          {subtitle && <div className="ls-section-sub">{subtitle}</div>}
        </div>
        {extra}
      </div>
      {children}
    </section>
  );
}

const TABS: { key: TabKey; label: string; icon: typeof IconSparkles }[] = [
  { key: "general", label: "通用", icon: IconSun },
  { key: "data", label: "数据与备份", icon: IconDatabase },
  { key: "account", label: "个人资料", icon: IconUser },
  { key: "about", label: "关于与更新", icon: IconInfoCircle },
];

/** 设置中心：通用 / 数据 / 账号 / 关于与更新。tab 写入 URL（?tab=general|data|account|about）。 */
export default function SettingsPage() {
  const navigate = useNavigate();
  const token = useAuthStore((state) => state.token);
  const user = useAuthStore((state) => state.user);
  const [params, setParams] = useSearchParams();
  const tabParam = params.get("tab");
  const tab: TabKey =
    tabParam === "data" || tabParam === "account" || tabParam === "about"
      ? tabParam
      : "general";

  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [version, setVersion] = useState<string | null>(null);
  const [updateOpen, setUpdateOpen] = useState(false);

  interface BackupItem {
    name: string;
    size_bytes: number;
    modified: string;
  }
  const [backups, setBackups] = useState<BackupItem[]>([]);
  const [showAllBackups, setShowAllBackups] = useState(false);
  const [backupLoading, setBackupLoading] = useState(false);
  const [backingUp, setBackingUp] = useState(false);
  const [nickname, setNickname] = useState("");
  const [avatarUrl, setAvatarUrl] = useState("");
  const [avatarBroken, setAvatarBroken] = useState(false);
  const [savingProfile, setSavingProfile] = useState(false);
  const avatarInputRef = useRef<HTMLInputElement>(null);

  // 学习偏好：提醒开关 / 每日提醒时间 / 打卡默认专注时长。
  const [studyEnabled, setStudyEnabled] = useState(true);
  const [reminderTime, setReminderTime] = useState("20:00");
  const [focusMinutes, setFocusMinutes] = useState(60);
  const [savingStudy, setSavingStudy] = useState(false);
  // 开机自启（Windows 注册表 Run 项）。
  const [autostart, setAutostartInfo] = useState<{ supported: boolean; enabled: boolean } | null>(null);
  const [savingAutostart, setSavingAutostart] = useState(false);

  // 备份恢复 / 导出。
  const [restoreTarget, setRestoreTarget] = useState<{ name?: string; path?: string; label: string } | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [exportingName, setExportingName] = useState<string | null>(null);

  // 注销账号确认。
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [deletePassword, setDeletePassword] = useState("");
  const [deleting, setDeleting] = useState(false);

  const topK = useSettingsStore(selectTopK);
  const setTopK = useSettingsStore((state) => state.setTopK);
  const resetTopK = useSettingsStore((state) => state.reset);

  const { setColorScheme } = useMantineColorScheme();
  const scheme = useComputedColorScheme("light");
  const isDark = scheme === "dark";
  const accent = useAccentStore((state) => state.accent);
  const setAccent = useAccentStore((state) => state.setAccent);

  useEffect(() => {
    if (!token) return;
    let cancelled = false;
    getAutostart()
      .then((value) => {
        if (!cancelled) setAutostartInfo(value);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [token]);

  const toggleAutostart = async (enabled: boolean) => {
    setSavingAutostart(true);
    try {
      const next = await setAutostart(enabled);
      setAutostartInfo(next);
      notifications.show({ message: next.enabled ? "已开启开机自启" : "已关闭开机自启", color: "green" });
    } catch (err) {
      notifications.show({ message: err instanceof Error ? err.message : String(err), color: "red" });
    } finally {
      setSavingAutostart(false);
    }
  };

  const setTab = (next: TabKey) => {
    const nextParams = new URLSearchParams(params);
    nextParams.set("tab", next);
    setParams(nextParams, { replace: true });
  };

  const loadSettings = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await getSettings();
      setSettings(data);
      setStudyEnabled(data.study.remindersEnabled);
      setReminderTime(data.study.reminderTime);
      setFocusMinutes(data.study.focusMinutes);
    } catch (err) {
      setError(describe(err));
    } finally {
      setLoading(false);
    }
  }, []);

  const loadBackups = useCallback(async () => {
    if (!token) return;
    setBackupLoading(true);
    try {
      const data = await request<{ items: BackupItem[] }>("/api/data/backups");
      setBackups(data.items);
    } catch {
      // 未登录或后端不可达时保留上一次列表
    } finally {
      setBackupLoading(false);
    }
  }, [token]);

  const saveProfile = async () => {
    const value = nickname.trim();
    if (!value) {
      notifications.show({ message: "昵称不能为空", color: "red" });
      return;
    }
    setSavingProfile(true);
    try {
      await updateProfile({ nickname: value, avatarUrl: avatarUrl.trim() });
      await useAuthStore.getState().refresh();
      setAvatarBroken(false);
      notifications.show({ id: SAVED_NOTIFICATION_ID, message: "个人资料已更新", color: "green" });
    } catch (err) {
      notifications.show({ message: `保存失败：${describe(err)}`, color: "red" });
    } finally {
      setSavingProfile(false);
    }
  };

  const handleAvatarFile = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = "";
    if (!file) return;
    try {
      const next = await prepareAvatar(file);
      setAvatarUrl(next);
      setAvatarBroken(false);
    } catch (err) {
      notifications.show({ message: describe(err), color: "red" });
    }
  };

  const profileDirty =
    nickname.trim() !== (user?.nickname ?? "") ||
    avatarUrl.trim() !== (user?.avatarUrl ?? "");

  const studyDirty =
    settings !== null &&
    (studyEnabled !== settings.study.remindersEnabled ||
      reminderTime.trim() !== settings.study.reminderTime ||
      focusMinutes !== settings.study.focusMinutes);

  const saveStudy = async () => {
    if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(reminderTime.trim())) {
      notifications.show({ id: SAVED_NOTIFICATION_ID, message: "提醒时间格式应为 HH:MM，例如 20:00", color: "red" });
      return;
    }
    setSavingStudy(true);
    try {
      const next = await updateSettings({
        study: { remindersEnabled: studyEnabled, reminderTime: reminderTime.trim(), focusMinutes },
      });
      setSettings(next);
      setStudyEnabled(next.study.remindersEnabled);
      setReminderTime(next.study.reminderTime);
      setFocusMinutes(next.study.focusMinutes);
      notifications.show({ id: SAVED_NOTIFICATION_ID, message: "学习偏好已保存", color: "green" });
    } catch (err) {
      notifications.show({ message: `保存失败：${describe(err)}`, color: "red" });
    } finally {
      setSavingStudy(false);
    }
  };

  /** 确认从所选快照恢复：后端在线覆盖数据库，完成后刷新页面重新拉取全部数据。 */
  const confirmRestore = async () => {
    if (!restoreTarget) return;
    setRestoring(true);
    try {
      await restoreBackup({
        ...(restoreTarget.name ? { name: restoreTarget.name } : {}),
        ...(restoreTarget.path ? { path: restoreTarget.path } : {}),
      });
      // 数据库已恢复：清空本机所有账号分区的会话副本并锁定写入，
      // 避免旧本地记录在刷新后的首次同步中覆盖恢复结果。
      try {
        const { resetLocalHistoryForRestore } = await import("../stores/historyStore");
        await resetLocalHistoryForRestore();
      } catch {
        // 本地清理失败不阻塞刷新提示。
      }
      setRestoreTarget(null);
      notifications.show({
        id: SAVED_NOTIFICATION_ID,
        message: "已恢复备份，即将刷新页面",
        color: "green",
        autoClose: 2500,
      });
      setTimeout(() => window.location.reload(), 1200);
    } catch (err) {
      notifications.show({ message: `恢复失败：${describe(err)}`, color: "red" });
    } finally {
      setRestoring(false);
    }
  };

  /** 从任意位置挑一个 .db 快照文件进行恢复。 */
  const pickRestoreFile = async () => {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const picked = await open({
        multiple: false,
        directory: false,
        filters: [{ name: "备份文件", extensions: ["db"] }],
      });
      if (typeof picked !== "string" || !picked) return;
      const label = picked.split(/[\\/]/).pop() ?? picked;
      setRestoreTarget({ path: picked, label });
    } catch {
      notifications.show({ message: "无法打开文件选择框（仅桌面应用可用）", color: "red" });
    }
  };

  /** 把某份快照导出到用户选择的位置（U 盘 / 网盘目录等）。 */
  const handleExport = async (name: string) => {
    setExportingName(name);
    try {
      const { save } = await import("@tauri-apps/plugin-dialog");
      const target = await save({
        defaultPath: name,
        filters: [{ name: "备份文件", extensions: ["db"] }],
      });
      if (!target) return;
      await exportBackup(name, target);
      notifications.show({ message: "已导出备份文件", color: "green" });
    } catch (err) {
      notifications.show({ message: `导出失败：${describe(err)}`, color: "red" });
    } finally {
      setExportingName(null);
    }
  };

  const confirmDeleteAccount = async () => {
    setDeleting(true);
    try {
      const userId = useAuthStore.getState().user?.userId ?? null;
      await deleteAccount(deletePassword);
      setDeleteOpen(false);
      setDeletePassword("");
      await useAuthStore.getState().logout();
      if (userId !== null) {
        try {
          const mod = await import("../stores/historyStore");
          await mod.clearUserHistory(userId);
        } catch {
          // 本地会话存储不可用时忽略
        }
      }
      notifications.show({ message: "账号已注销，所有数据已删除", color: "green" });
      navigate("/login", { replace: true });
    } catch (err) {
      notifications.show({ message: `注销失败：${describe(err)}`, color: "red" });
    } finally {
      setDeleting(false);
    }
  };

  const createBackup = async () => {
    setBackingUp(true);
    try {
      await request<{ item: BackupItem }>("/api/data/backups", { method: "POST" });
      notifications.show({ message: "已生成新的备份快照", color: "green" });
      await loadBackups();
    } catch (err) {
      notifications.show({ message: `备份失败：${describe(err)}`, color: "red" });
    } finally {
      setBackingUp(false);
    }
  };

  useEffect(() => {
    void loadSettings();
  }, [loadSettings]);

  useEffect(() => {
    setNickname(user?.nickname ?? "");
    setAvatarUrl(user?.avatarUrl ?? "");
    setAvatarBroken(false);
  }, [user?.nickname, user?.avatarUrl]);

  useEffect(() => {
    if (tab === "data") void loadBackups();
  }, [tab, loadBackups]);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const { getVersion } = await import("@tauri-apps/api/app");
        const value = await getVersion();
        if (!cancelled) setVersion(value);
      } catch {
        if (!cancelled) setVersion(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <PageShell
      title="设置"
      description="使用偏好、数据备份、账号与更新"
      maxWidth={1080}
    >
      {loading && (
        <div className="ls-stack" aria-busy="true" aria-label="加载设置">
          <SkeletonCard lines={2} padding={18} linesWidth={["24%", "60%"]} />
          <SkeletonCard lines={6} />
        </div>
      )}

      {error && (
        <Alert color="red" variant="light" radius="md" icon={<IconAlertCircle size={16} />} title="加载设置失败">
          <div style={{ display: "flex", flexDirection: "column", gap: 8, alignItems: "flex-start" }}>
            <span>{error}</span>
            <Button size="compact-xs" variant="light" color="red" onClick={() => void loadSettings()}>
              重试
            </Button>
          </div>
        </Alert>
      )}

      {settings && (
        <>
          {/* 左侧分区导航 + 右侧内容（设置中心重构） */}
          <div className="ls-settings-layout">
            <aside className="ls-settings-nav" role="tablist" aria-label="设置分区">
              {TABS.map(({ key, label, icon: Icon }) => (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={tab === key}
                  className={`ls-settings-nav-item${tab === key ? " is-active" : ""}`}
                  onClick={() => setTab(key)}
                >
                  <span className="ls-settings-nav-icon">
                    <Icon size={16} stroke={1.8} />
                  </span>
                  <span className="ls-settings-nav-label">{label}</span>
                </button>
              ))}
            </aside>

            <div className="ls-settings-content">

          {/* ============ 检索与外观 ============ */}
          {tab === "general" && (
            <>
              <SectionCard title="检索设置" subtitle="仅保存在本机，对下一条消息立即生效">
                <div className="ls-setting-row">
                  <div className="ls-setting-row-main">
                    <div className="ls-setting-row-title">引用条数上限（topK）</div>
                    <div className="ls-setting-row-desc">
                      每次问答送入模型的引用片段数，范围 {TOP_K_MIN}–{TOP_K_MAX}
                    </div>
                  </div>
                  <div className="ls-setting-row-control">
                    <NumberInput
                      value={topK}
                      min={TOP_K_MIN}
                      max={TOP_K_MAX}
                      step={1}
                      allowDecimal={false}
                      allowNegative={false}
                      clampBehavior="strict"
                      w={130}
                      onChange={(value) => {
                        if (value === "") return;
                        const next = typeof value === "number" ? value : Number(value);
                        if (!Number.isFinite(next)) return;
                        setTopK(next);
                        notifications.show({ id: SAVED_NOTIFICATION_ID, message: "已保存" });
                      }}
                    />
                    <Button
                      variant="subtle"
                      size="sm"
                      onClick={() => {
                        resetTopK();
                        notifications.show({ id: SAVED_NOTIFICATION_ID, message: "已恢复默认" });
                      }}
                    >
                      恢复默认
                    </Button>
                  </div>
                </div>
              </SectionCard>

              <SectionCard
                title="学习提醒与专注"
                subtitle="控制学习提醒的生成时机与打卡页默认专注时长"
              >
                <div className="ls-setting-row">
                  <div className="ls-setting-row-main">
                    <div className="ls-setting-row-title">学习提醒</div>
                    <div className="ls-setting-row-desc">逾期任务、复习、打卡与计划到期时提醒</div>
                  </div>
                  <div className="ls-setting-row-control">
                    <Switch
                      aria-label="开启学习提醒"
                      checked={studyEnabled}
                      onChange={(event) => setStudyEnabled(event.currentTarget.checked)}
                      disabled={!token}
                    />
                  </div>
                </div>
                <div className="ls-setting-row">
                  <div className="ls-setting-row-main">
                    <div className="ls-setting-row-title">每日提醒时间</div>
                    <div className="ls-setting-row-desc">到点后才生成每日类提醒（HH:MM）</div>
                  </div>
                  <div className="ls-setting-row-control">
                    <TextInput
                      placeholder="20:00"
                      maxLength={5}
                      value={reminderTime}
                      onChange={(event) => setReminderTime(event.currentTarget.value)}
                      disabled={!token}
                      w={110}
                    />
                  </div>
                </div>
                <div className="ls-setting-row">
                  <div className="ls-setting-row-main">
                    <div className="ls-setting-row-title">默认专注时长</div>
                    <div className="ls-setting-row-desc">打卡页的默认专注时长（分钟，5–240）</div>
                  </div>
                  <div className="ls-setting-row-control">
                    <NumberInput
                      min={5}
                      max={240}
                      step={5}
                      allowDecimal={false}
                      value={focusMinutes}
                      onChange={(value) => {
                        const next = typeof value === "number" ? value : Number(value);
                        if (Number.isFinite(next)) setFocusMinutes(next);
                      }}
                      disabled={!token}
                      w={130}
                    />
                  </div>
                </div>
                {studyDirty && (
                  <div className="ls-setting-actions">
                    <Button
                      radius="xl"
                      size="sm"
                      px={16}
                      loading={savingStudy}
                      disabled={!token}
                      onClick={() => void saveStudy()}
                    >
                      保存偏好
                    </Button>
                  </div>
                )}
              </SectionCard>

              <SectionCard
                title="启动与常驻"
                subtitle="关闭主窗口后会缩到系统托盘继续运行；右键托盘图标选「退出 Studia」可彻底退出"
              >
                <div className="ls-setting-row">
                  <div className="ls-setting-row-main">
                    <div className="ls-setting-row-title">开机自动启动</div>
                    <div className="ls-setting-row-desc">
                      {autostart?.supported === false
                        ? "当前系统不支持开机自启（仅 Windows）"
                        : "登录 Windows 后自动启动 Studia 并驻留托盘"}
                    </div>
                  </div>
                  <div className="ls-setting-row-control">
                    <Switch
                      aria-label="开机自动启动"
                      checked={Boolean(autostart?.enabled)}
                      disabled={!token || savingAutostart || autostart?.supported === false}
                      onChange={(event) => void toggleAutostart(event.currentTarget.checked)}
                    />
                  </div>
                </div>
              </SectionCard>

              <SectionCard title="外观" subtitle="选一个看着舒服的主题，切换立即生效">
                <div className="ls-theme-grid">
                  <button
                    type="button"
                    className="ls-theme-tile"
                    data-active={!isDark}
                    aria-pressed={!isDark}
                    onClick={() => setColorScheme("light")}
                  >
                    <div className="ls-theme-preview" data-k="light">
                      <span className="tp-bar" />
                      <div className="tp-row">
                        <span className="tp-side" />
                        <span className="tp-card" />
                        <span className="tp-card" />
                      </div>
                    </div>
                    <div className="ls-theme-tile-foot">
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                        <IconSun size={15} stroke={1.9} />
                        浅色
                      </span>
                      {!isDark && <IconCheck size={16} color="var(--brand)" stroke={2.6} />}
                    </div>
                  </button>

                  <button
                    type="button"
                    className="ls-theme-tile"
                    data-active={isDark}
                    aria-pressed={isDark}
                    onClick={() => setColorScheme("dark")}
                  >
                    <div className="ls-theme-preview" data-k="dark">
                      <span className="tp-bar" />
                      <div className="tp-row">
                        <span className="tp-side" />
                        <span className="tp-card" />
                        <span className="tp-card" />
                      </div>
                    </div>
                    <div className="ls-theme-tile-foot">
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                        <IconMoon size={15} stroke={1.9} />
                        深色
                      </span>
                      {isDark && <IconCheck size={16} color="var(--brand)" stroke={2.6} />}
                    </div>
                  </button>
                </div>
                <div style={{ marginTop: 16 }}>
                  <div className="ls-field-hint">强调色（按钮、选中态与图表，切换立即生效）</div>
                  <div className="ls-accent-row" role="radiogroup" aria-label="强调色">
                    {ACCENT_OPTIONS.map(({ key, label, swatch }) => (
                      <button
                        key={key}
                        type="button"
                        role="radio"
                        aria-checked={accent === key}
                        aria-label={label}
                        title={label}
                        className="ls-accent-dot"
                        data-active={accent === key}
                        style={{ background: swatch }}
                        onClick={() => setAccent(key)}
                      >
                        {accent === key && <IconCheck size={15} stroke={2.8} color="#fff" />}
                      </button>
                    ))}
                  </div>
                </div>
              </SectionCard>
            </>
          )}

          {/* ============ 个人资料 ============ */}
          {tab === "account" && (
            <>
              {!token && (
                <SectionCard title="个人资料" subtitle="登录后可修改头像、显示昵称">
                  <div className="ls-empty-row">
                    <span className="ls-muted">当前未登录，登录后可以查看和修改个人资料。</span>
                    <Button
                      radius="xl"
                      size="sm"
                      px={18}
                      onClick={() => navigate("/login", { state: { from: "/settings?tab=account" } })}
                    >
                      去登录
                    </Button>
                  </div>
                </SectionCard>
              )}

              {token && (
                <>
                  <SectionCard title="个人资料" subtitle="保存后顶栏与账号菜单会立即更新">
                    <div className="ls-account-profile">
                      <div className="ls-profile-avatar-row">
                        <div className="ls-profile-avatar-preview">
                          {avatarUrl && !avatarBroken ? (
                            <img
                              src={avatarUrl}
                              alt="头像预览"
                              onError={() => setAvatarBroken(true)}
                            />
                          ) : (
                            <span>{(nickname.trim() || user?.username || "S").slice(0, 1).toUpperCase()}</span>
                          )}
                        </div>
                        <div className="ls-profile-avatar-info">
                          <div className="ls-setting-row-title">头像</div>
                          <div className="ls-setting-row-desc">
                            支持 JPG、PNG、WebP，选择后会自动裁剪为正方形
                          </div>
                          <div className="ls-profile-avatar-actions">
                            <input
                              ref={avatarInputRef}
                              type="file"
                              accept="image/*"
                              hidden
                              onChange={(event) => void handleAvatarFile(event)}
                            />
                            <Button
                              variant="default"
                              radius="xl"
                              size="xs"
                              px={14}
                              onClick={() => avatarInputRef.current?.click()}
                            >
                              选择图片
                            </Button>
                            {avatarUrl && (
                              <Button
                                variant="subtle"
                                radius="xl"
                                size="xs"
                                px={12}
                                onClick={() => {
                                  setAvatarUrl("");
                                  setAvatarBroken(false);
                                }}
                              >
                                恢复默认
                              </Button>
                            )}
                          </div>
                        </div>
                        <div className="ls-profile-account">
                          <div className="ls-profile-account-name">{user?.username ?? "—"}</div>
                          <div className="ls-setting-row-desc">登录账号</div>
                        </div>
                      </div>

                      <div className="ls-account-profile-form">
                        <div className="ls-setting-row-main">
                          <div className="ls-setting-row-title">显示昵称</div>
                          <div className="ls-setting-row-desc">显示在顶栏和账号菜单中，最多 24 个字符</div>
                        </div>
                        <div className="ls-account-profile-control">
                          <TextInput
                            placeholder="输入新的昵称"
                            maxLength={24}
                            value={nickname}
                            onChange={(event) => setNickname(event.currentTarget.value)}
                            w={220}
                          />
                        </div>
                      </div>

                      <div className="ls-account-profile-actions">
                        <span className="ls-muted">
                          {profileDirty ? "有未保存的修改" : "资料已是最新"}
                        </span>
                        <Button
                          radius="xl"
                          size="sm"
                          px={18}
                          loading={savingProfile}
                          disabled={!profileDirty || !nickname.trim()}
                          onClick={() => void saveProfile()}
                        >
                          保存修改
                        </Button>
                      </div>
                    </div>
                  </SectionCard>

                  <SectionCard title="注销账号" subtitle="注销后将无法恢复，请谨慎操作">
                    <div className="ls-danger-row">
                      <div className="ls-setting-row-main">
                        <div className="ls-setting-row-title">永久删除账号</div>
                        <div className="ls-setting-row-desc">
                          账号下的学习计划、打卡、错题、消息与对话记录会一起删除。
                        </div>
                      </div>
                      <Button
                        variant="light"
                        color="red"
                        radius="xl"
                        size="sm"
                        px={16}
                        leftSection={<IconTrash size={14} stroke={1.9} />}
                        onClick={() => {
                          setDeletePassword("");
                          setDeleteOpen(true);
                        }}
                      >
                        注销账号
                      </Button>
                    </div>
                  </SectionCard>
                </>
              )}
            </>
          )}

          {/* ============ 数据与备份 ============ */}
          {tab === "data" && (
            <>
              {!token && (
                <SectionCard title="数据与备份" subtitle="登录后可以创建、恢复和导出本机数据快照">
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
                    <span className="ls-muted">当前未登录，登录后可管理数据库备份。</span>
                    <Button
                      size="sm"
                      onClick={() => navigate("/login", { state: { from: "/settings?tab=data" } })}
                    >
                      去登录
                    </Button>
                  </div>
                </SectionCard>
              )}

              {token && (
                <SectionCard
                  title="数据与备份"
                  subtitle="知识库、学习记录与账号都保存在本机 · 自动保留最近 7 日与 4 周备份"
                  extra={
                    <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                      <Button
                        variant="default"
                        size="xs"
                        leftSection={<IconUpload size={14} stroke={1.9} />}
                        onClick={() => void pickRestoreFile()}
                      >
                        从文件恢复
                      </Button>
                      <Button
                        variant="light"
                        size="xs"
                        loading={backingUp}
                        leftSection={<IconDatabase size={14} stroke={1.9} />}
                        onClick={() => void createBackup()}
                      >
                        立即备份
                      </Button>
                    </div>
                  }
                >
                  {backupLoading && backups.length === 0 ? (
                    <SkeletonCard lines={2} padding={12} />
                  ) : backups.length === 0 ? (
                    <div className="ls-muted">还没有备份记录，点击「立即备份」生成第一份备份。</div>
                  ) : (
                    <div className="ls-backup-list">
                      {(showAllBackups ? backups : backups.slice(0, 6)).map((item) => (
                        <div key={item.name} className="ls-backup-row">
                          <span className="ls-backup-name">{backupLabel(item.name)}</span>
                          <span className="ls-muted ls-num">
                            {item.size_bytes >= 1048576
                              ? `${(item.size_bytes / 1048576).toFixed(1)} MB`
                              : `${Math.max(1, Math.round(item.size_bytes / 1024))} KB`}
                          </span>
                          <span className="ls-muted ls-num">{item.modified}</span>
                          <span style={{ display: "inline-flex", gap: 6 }}>
                            <Button
                              variant="subtle"
                              size="compact-xs"
                              leftSection={<IconRestore size={12} stroke={1.9} />}
                              onClick={() =>
                                setRestoreTarget({
                                  name: item.name,
                                  label: `${backupLabel(item.name)}（${item.modified}）`,
                                })
                              }
                            >
                              恢复
                            </Button>
                            <Button
                              variant="subtle"
                              size="compact-xs"
                              loading={exportingName === item.name}
                              leftSection={<IconDownload size={12} stroke={1.9} />}
                              onClick={() => void handleExport(item.name)}
                            >
                              导出
                            </Button>
                          </span>
                        </div>
                      ))}
                    </div>
                  )}
                  {backups.length > 6 && (
                    <div style={{ marginTop: 8 }}>
                      <Button
                        variant="subtle"
                        size="xs"
                        onClick={() => setShowAllBackups((value) => !value)}
                      >
                        {showAllBackups ? "收起" : `查看全部 ${backups.length} 份备份`}
                      </Button>
                    </div>
                  )}
                  <div style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10 }}>
                    <Button
                      variant="subtle"
                      size="xs"
                      loading={backupLoading}
                      leftSection={<IconRefresh size={13} stroke={1.9} />}
                      onClick={() => void loadBackups()}
                    >
                      刷新列表
                    </Button>
                    <span className="ls-muted" style={{ fontSize: 12 }}>
                      可从备份恢复（恢复前会自动保留当前数据），也可导出到 U 盘等位置保存
                    </span>
                  </div>
                </SectionCard>
              )}
            </>
          )}

          {/* ============ 关于 ============ */}
          {tab === "about" && (
            <>
              {/* 版本卡片：延续豆包账号行的简洁布局，左侧品牌与版本，右侧胶囊按钮 */}
              <section className="ls-card ls-app-hero">
                <div className="ls-app-hero-top">
                  <div className="ls-app-hero-brand">
                    <span className="ls-app-hero-logo">
                      <BrandMark size={40} />
                    </span>
                    <div style={{ minWidth: 0 }}>
                      <div className="ls-app-hero-title">Studia</div>
                      <div className="ls-app-hero-sub">
                        版本 <strong className="ls-num">v{version ?? "—"}</strong>
                        <span className="ls-app-hero-dot">·</span>
                        本地 AI 学习工作台
                      </div>
                    </div>
                  </div>
                  <Button
                    radius="xl"
                    size="sm"
                    px={18}
                    leftSection={<IconRefresh size={14} stroke={1.9} />}
                    onClick={() => setUpdateOpen(true)}
                  >
                    检查更新
                  </Button>
                </div>
              </section>

              <SectionCard
                title="更新公告"
                subtitle="近期版本更新与修复记录 · 离线也能查看"
                extra={<span className="ls-chip">最新 v{UPDATE_ANNOUNCEMENTS[0]?.version ?? "—"}</span>}
              >
                <div className="ls-changelog-list">
                  {UPDATE_ANNOUNCEMENTS.slice(0, 3).map((item, index) => (
                    <article
                      key={item.version}
                      className={`ls-changelog-item${index === 0 ? " is-latest" : ""}`}
                    >
                      <div className="ls-changelog-rail" aria-hidden="true">
                        <span className="ls-changelog-dot" />
                      </div>
                      <div className="ls-changelog-body">
                        <div className="ls-changelog-head">
                          <div className="ls-changelog-title">
                            v{item.version}
                            <span>{item.title}</span>
                          </div>
                          <div className="ls-changelog-meta">
                            {version === item.version && <span className="ls-chip">当前版本</span>}
                            <span className="ls-muted ls-num">{item.date}</span>
                          </div>
                        </div>
                        <div className="ls-changelog-summary">{item.summary}</div>
                        <ul className="ls-changelog-points">
                          {item.highlights.map((point) => (
                            <li key={point}>{point}</li>
                          ))}
                        </ul>
                      </div>
                    </article>
                  ))}
                </div>
              </SectionCard>

              <SectionCard title="使用引导" subtitle="重新体验首次启动向导与新手操作提示">
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <Button
                    variant="light"
                    size="sm"
                    leftSection={<IconSparkles size={14} stroke={1.9} />}
                    onClick={() => navigate("/welcome")}
                  >
                    重新打开首启向导
                  </Button>
                  <Button
                    variant="default"
                    size="sm"
                    leftSection={<IconCloudDown size={14} stroke={1.9} />}
                    onClick={() => {
                      localStorage.removeItem("studia:tour-completed");
                      window.location.reload();
                    }}
                  >
                    重新播放新手引导
                  </Button>
                </div>
                <div className="ls-muted" style={{ marginTop: 12 }}>
                  为保护隐私，界面不显示本机路径、密钥内容与模型文件位置；所有数据仅保存在这台电脑上。
                </div>
              </SectionCard>
            </>
          )}
            </div>
          </div>
        </>
      )}

      <UpdateDialog opened={updateOpen} onClose={() => setUpdateOpen(false)} />

      <Modal
        opened={restoreTarget !== null}
        onClose={() => {
          if (!restoring) setRestoreTarget(null);
        }}
        title="从备份恢复数据库"
        centered
      >
        {restoreTarget && (
          <>
            <Alert color="orange" variant="light" icon={<IconAlertCircle size={16} />} style={{ marginBottom: 12 }}>
              将用备份「{restoreTarget.label}」覆盖当前数据：当前的学习记录、知识库与账号都会被替换。恢复前会自动保留一份当前数据，可用于回退。
            </Alert>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <Button variant="default" size="sm" disabled={restoring} onClick={() => setRestoreTarget(null)}>
                取消
              </Button>
              <Button color="orange" size="sm" loading={restoring} onClick={() => void confirmRestore()}>
                确认恢复
              </Button>
            </div>
          </>
        )}
      </Modal>

      <Modal
        opened={deleteOpen}
        onClose={() => {
          if (!deleting) setDeleteOpen(false);
        }}
        title="注销账号"
        centered
      >
        <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />} style={{ marginBottom: 12 }}>
          此操作不可恢复：账号以及该账号下的学习计划、任务、打卡、错题、复习、消息、对话记录都会被永久删除。
        </Alert>
        <PasswordInput
          label="输入当前密码以确认"
          autoComplete="current-password"
          value={deletePassword}
          onChange={(event) => setDeletePassword(event.currentTarget.value)}
        />
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 14 }}>
          <Button variant="default" size="sm" disabled={deleting} onClick={() => setDeleteOpen(false)}>
            取消
          </Button>
          <Button color="red" size="sm" loading={deleting} disabled={!deletePassword} onClick={() => void confirmDeleteAccount()}>
            永久注销
          </Button>
        </div>
      </Modal>
    </PageShell>
  );
}