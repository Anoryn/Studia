import {
  ActionIcon,
  Alert,
  Button,
  Modal,
  NumberInput,
  PasswordInput,
  Switch,
  TextInput,
  Tooltip,
  useComputedColorScheme,
  useMantineColorScheme,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconBrain,
  IconCheck,
  IconChecklist,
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
  IconX,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import BrandMark from "../components/BrandMark";
import PageShell from "../components/PageShell";
import { SkeletonCard } from "../components/Skeleton";
import {
  getServicesStatus,
  getSettings,
  reindexKnowledgeBase,
  updateSettings,
  type ServicesStatus,
  type SettingsView,
  type ServiceStatus,
} from "../lib/api";
import {
  changePassword,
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
import {
  checkForUpdate,
  installPendingUpdate,
  isUpdaterSupported,
  type AvailableUpdate,
  type UpdateProgress,
} from "../lib/updater";
import { useAuthStore } from "../stores/authStore";
import { selectTopK, useSettingsStore } from "../stores/settingsStore";
import { TOP_K_MAX, TOP_K_MIN } from "../types/settings";

type RoleKey = "chat" | "embed" | "rerank";
type TabKey = "model" | "general" | "data" | "account" | "about";

type UpdateState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "uptodate" }
  | { status: "available"; info: AvailableUpdate }
  | { status: "installing"; info: AvailableUpdate; progress: UpdateProgress }
  | { status: "error"; message: string };

interface RoleForm {
  baseUrl: string;
  model: string;
  apiKey: string;
}

type FormState = Record<RoleKey, RoleForm>;

const ROLE_META: {
  key: RoleKey;
  label: string;
  hint: string;
  icon: typeof IconSparkles;
  tone: "brand" | "sky" | "amber";
}[] = [
  { key: "chat", label: "对话模型", hint: "知识库问答、AI 答疑、学习诊断", icon: IconSparkles, tone: "brand" },
  { key: "embed", label: "嵌入模型", hint: "文档切块向量化（1024 维）", icon: IconBrain, tone: "sky" },
  { key: "rerank", label: "重排模型", hint: "召回结果精细排序", icon: IconChecklist, tone: "amber" },
];

const EMPTY_FORM: FormState = {
  chat: { baseUrl: "", model: "", apiKey: "" },
  embed: { baseUrl: "", model: "", apiKey: "" },
  rerank: { baseUrl: "", model: "", apiKey: "" },
};

const SAVED_NOTIFICATION_ID = "settings-saved";

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function formFromSettings(settings: SettingsView): FormState {
  return {
    chat: { baseUrl: settings.model.chat.baseUrl, model: settings.model.chat.model, apiKey: "" },
    embed: { baseUrl: settings.model.embed.baseUrl, model: settings.model.embed.model, apiKey: "" },
    rerank: { baseUrl: settings.model.rerank.baseUrl, model: settings.model.rerank.model, apiKey: "" },
  };
}

function StatusDot({ ok }: { ok: boolean }) {
  return (
    <span
      className="ls-status-dot"
      style={{ background: ok ? "var(--ok)" : "var(--danger)" }}
    />
  );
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

const TABS: { key: TabKey; label: string; desc: string; icon: typeof IconSparkles }[] = [
  { key: "model", label: "模型与 API", desc: "服务地址与密钥", icon: IconSparkles },
  { key: "general", label: "通用", desc: "检索、提醒与外观", icon: IconSun },
  { key: "data", label: "数据与备份", desc: "快照与恢复", icon: IconDatabase },
  { key: "account", label: "账号与安全", desc: "资料、密码与注销", icon: IconUser },
  { key: "about", label: "关于与更新", desc: "版本、公告与更新", icon: IconInfoCircle },
];

/** 设置中心：模型服务 / 通用 / 数据 / 账号 / 关于与更新。tab 写入 URL（?tab=model|general|data|account|about）。 */
export default function SettingsPage() {
  const navigate = useNavigate();
  const token = useAuthStore((state) => state.token);
  const user = useAuthStore((state) => state.user);
  const [params, setParams] = useSearchParams();
  const tabParam = params.get("tab");
  const tab: TabKey =
    tabParam === "general" ||
    tabParam === "data" ||
    tabParam === "account" ||
    tabParam === "about"
      ? tabParam
      : "model";

  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [form, setForm] = useState<FormState>(EMPTY_FORM);
  /** 已保存的 Key 需要清空时先打标记，保存时显式发送 apiKey: ""（后端语义：清空 Key）。 */
  const [clearKeys, setClearKeys] = useState<Record<RoleKey, boolean>>({
    chat: false,
    embed: false,
    rerank: false,
  });
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  const [services, setServices] = useState<ServicesStatus | null>(null);
  const [servicesLoading, setServicesLoading] = useState(false);
  const [version, setVersion] = useState<string | null>(null);
  const [updateState, setUpdateState] = useState<UpdateState>({ status: "idle" });
  const updaterSupported = isUpdaterSupported();

  interface BackupItem {
    name: string;
    size_bytes: number;
    modified: string;
  }
  const [backups, setBackups] = useState<BackupItem[]>([]);
  const [showAllBackups, setShowAllBackups] = useState(false);
  const [backupDir, setBackupDir] = useState<string | null>(null);
  const [backupLoading, setBackupLoading] = useState(false);
  const [backingUp, setBackingUp] = useState(false);
  const [reindexing, setReindexing] = useState(false);
  const [nickname, setNickname] = useState("");
  const [savingProfile, setSavingProfile] = useState(false);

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

  // 账号安全：修改密码 / 注销账号。
  const [oldPassword, setOldPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [changingPassword, setChangingPassword] = useState(false);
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
      setForm(formFromSettings(data));
      setClearKeys({ chat: false, embed: false, rerank: false });
      setStudyEnabled(data.study.remindersEnabled);
      setReminderTime(data.study.reminderTime);
      setFocusMinutes(data.study.focusMinutes);
    } catch (err) {
      setError(describe(err));
    } finally {
      setLoading(false);
    }
  }, []);

  const loadServices = useCallback(async () => {
    setServicesLoading(true);
    try {
      setServices(await getServicesStatus());
    } catch {
      // 探活失败保留上一次结果
    } finally {
      setServicesLoading(false);
    }
  }, []);

  const refreshAll = useCallback(() => {
    void loadSettings();
    void loadServices();
    notifications.show({ id: SAVED_NOTIFICATION_ID, message: "已重新检测模型服务" });
  }, [loadSettings, loadServices]);

  const loadBackups = useCallback(async () => {
    if (!token) return;
    setBackupLoading(true);
    try {
      const data = await request<{ dir: string | null; items: BackupItem[] }>("/api/data/backups");
      setBackups(data.items);
      setBackupDir(data.dir);
    } catch {
      // 未登录或后端不可达时保留上一次列表
    } finally {
      setBackupLoading(false);
    }
  }, [token]);

  /** 换过嵌入模型后用新模型重算全部切片向量。 */
  const reindexKb = async () => {
    setReindexing(true);
    try {
      const result = await reindexKnowledgeBase();
      notifications.show({
        id: SAVED_NOTIFICATION_ID,
        message: `${result.message}（共 ${result.chunks} 个切片）`,
        color: "green",
      });
      await loadSettings();
    } catch (err) {
      notifications.show({ message: `重建向量索引失败：${describe(err)}`, color: "red" });
    } finally {
      setReindexing(false);
    }
  };

  const saveProfile = async () => {
    const value = nickname.trim();
    if (!value) return;
    setSavingProfile(true);
    try {
      await updateProfile({ nickname: value });
      await useAuthStore.getState().refresh();
      notifications.show({ id: SAVED_NOTIFICATION_ID, message: "昵称已更新", color: "green" });
    } catch (err) {
      notifications.show({ message: `昵称保存失败：${describe(err)}`, color: "red" });
    } finally {
      setSavingProfile(false);
    }
  };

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
      const result = await restoreBackup({
        ...(restoreTarget.name ? { name: restoreTarget.name } : {}),
        ...(restoreTarget.path ? { path: restoreTarget.path } : {}),
      });
      setRestoreTarget(null);
      notifications.show({
        id: SAVED_NOTIFICATION_ID,
        message: `${result.message}（${result.restored}），即将刷新页面`,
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
        filters: [{ name: "SQLite 备份", extensions: ["db"] }],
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
        filters: [{ name: "SQLite 备份", extensions: ["db"] }],
      });
      if (!target) return;
      const result = await exportBackup(name, target);
      notifications.show({ message: `已导出到 ${result.path}`, color: "green" });
    } catch (err) {
      notifications.show({ message: `导出失败：${describe(err)}`, color: "red" });
    } finally {
      setExportingName(null);
    }
  };

  const submitPassword = async () => {
    if (newPassword.length < 6) {
      notifications.show({ message: "新密码至少 6 位", color: "red" });
      return;
    }
    if (newPassword !== confirmPassword) {
      notifications.show({ message: "两次输入的新密码不一致", color: "red" });
      return;
    }
    setChangingPassword(true);
    try {
      const result = await changePassword(oldPassword, newPassword);
      setOldPassword("");
      setNewPassword("");
      setConfirmPassword("");
      notifications.show({ id: SAVED_NOTIFICATION_ID, message: result.message, color: "green" });
    } catch (err) {
      notifications.show({ message: `修改密码失败：${describe(err)}`, color: "red" });
    } finally {
      setChangingPassword(false);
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
    void loadServices();
  }, [loadSettings, loadServices]);

  useEffect(() => {
    setNickname(user?.nickname ?? "");
  }, [user?.nickname]);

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

  const handleCheckUpdate = async () => {
    if (!updaterSupported) {
      setUpdateState({ status: "error", message: "仅 Tauri 桌面应用支持应用内更新" });
      return;
    }
    setUpdateState({ status: "checking" });
    try {
      const info = await checkForUpdate();
      setUpdateState(info ? { status: "available", info } : { status: "uptodate" });
    } catch (error) {
      setUpdateState({ status: "error", message: describe(error) });
    }
  };

  const handleInstallUpdate = async (info: AvailableUpdate) => {
    setUpdateState({
      status: "installing",
      info,
      progress: { phase: "downloading", downloaded: 0 },
    });
    try {
      await installPendingUpdate((progress) => {
        setUpdateState({ status: "installing", info, progress });
      });
    } catch (error) {
      setUpdateState({ status: "error", message: describe(error) });
    }
  };

  const dirty = useMemo(() => {
    if (!settings) return false;
    return ROLE_META.some(({ key }) => {
      const current = settings.model[key];
      const next = form[key];
      return (
        next.baseUrl.trim() !== current.baseUrl ||
        next.model.trim() !== current.model ||
        next.apiKey.trim() !== "" ||
        clearKeys[key]
      );
    });
  }, [settings, form, clearKeys]);

  const updateRole = (key: RoleKey, patch: Partial<RoleForm>) => {
    setForm((prev) => ({ ...prev, [key]: { ...prev[key], ...patch } }));
  };

  const updateApiKey = (key: RoleKey, value: string) => {
    setClearKeys((prev) => ({ ...prev, [key]: false }));
    updateRole(key, { apiKey: value });
  };

  const toggleClearKey = (key: RoleKey) => {
    setClearKeys((prev) => ({ ...prev, [key]: !prev[key] }));
    updateRole(key, { apiKey: "" });
  };

  const save = async () => {
    setSaving(true);
    setFormError(null);
    try {
      const keyPayload = (key: RoleKey) => {
        const entered = form[key].apiKey.trim();
        if (entered !== "") return { apiKey: entered };
        if (clearKeys[key]) return { apiKey: "" };
        return {};
      };
      const payload = {
        chat: {
          baseUrl: form.chat.baseUrl.trim(),
          model: form.chat.model.trim(),
          ...keyPayload("chat"),
        },
        embed: {
          baseUrl: form.embed.baseUrl.trim(),
          model: form.embed.model.trim(),
          ...keyPayload("embed"),
        },
        rerank: {
          baseUrl: form.rerank.baseUrl.trim(),
          model: form.rerank.model.trim(),
          ...keyPayload("rerank"),
        },
      };
      const next = await updateSettings(payload);
      setSettings(next);
      setForm(formFromSettings(next));
      setClearKeys({ chat: false, embed: false, rerank: false });
      notifications.show({
        id: SAVED_NOTIFICATION_ID,
        message: "模型配置已保存并立即生效",
        color: "green",
      });
      await loadServices();
    } catch (err) {
      setFormError(describe(err));
    } finally {
      setSaving(false);
    }
  };

  const fillDefaults = () => {
    if (!settings) return;
    setForm({
      chat: { ...settings.defaults.chat, apiKey: "" },
      embed: { ...settings.defaults.embed, apiKey: "" },
      rerank: { ...settings.defaults.rerank, apiKey: "" },
    });
    notifications.show({
      id: SAVED_NOTIFICATION_ID,
      message: "已填入默认地址与模型名，记得点击「保存并生效」",
    });
  };

  const serviceFor = (key: RoleKey): ServiceStatus | undefined => services?.[key];
  const allReachable =
    !!services && services.chat.reachable && services.embed.reachable && services.rerank.reachable;
  const envLocked = settings?.server.envLocked ?? [];

  return (
    <PageShell
      title="设置"
      description="模型与外部 API、检索、外观和关于；保存后立即生效"
      actions={
        <Tooltip label="重新检测模型服务">
          <ActionIcon
            variant="default"
            size={34}
            radius={8}
            aria-label="重新检测模型服务"
            loading={servicesLoading}
            onClick={refreshAll}
          >
            <IconRefresh size={16} stroke={1.8} />
          </ActionIcon>
        </Tooltip>
      }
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
          {/* 服务状态横幅 */}
          <div className="ls-settings-banner" data-ok={allReachable}>
            <span
              className="ls-soft"
              data-tone={allReachable ? "green" : "orange"}
              style={{ width: 38, height: 38 }}
            >
              {allReachable ? <IconCheck size={19} stroke={2.4} /> : <IconAlertCircle size={19} />}
            </span>
            <div className="ls-settings-banner-main">
              <div className="ls-settings-banner-title">
                {allReachable
                  ? "模型服务一切正常"
                  : services
                    ? "有模型服务未连接"
                    : "正在检测模型服务…"}
              </div>
              <div className="ls-settings-banner-sub">
                {allReachable
                  ? "对话、嵌入、重排三类服务均已就绪，知识库与 AI 功能可以直接使用"
                  : "可在「模型与 API」里修改服务地址，或改用任意外部 OpenAI 兼容 API"}
              </div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 14, flexWrap: "wrap" }}>
              {ROLE_META.map(({ key, label }) => {
                const reachable = serviceFor(key)?.reachable ?? false;
                return (
                  <span key={key} className="ls-status" data-tone={reachable ? "green" : "orange"}>
                    <StatusDot ok={reachable} />
                    {label}
                  </span>
                );
              })}
            </div>
          </div>

          {/* 左侧分区导航 + 右侧内容（设置中心重构） */}
          <div className="ls-settings-layout">
            <aside className="ls-settings-nav" role="tablist" aria-label="设置分区">
              {TABS.map(({ key, label, desc, icon: Icon }) => (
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
                  <span className="ls-settings-nav-text">
                    <span className="ls-settings-nav-label">{label}</span>
                    <span className="ls-settings-nav-desc">{desc}</span>
                  </span>
                </button>
              ))}
            </aside>

            <div className="ls-settings-content">

          {/* ============ 模型与 API ============ */}
          {tab === "model" && (
            <>
              {!token && (
                <Alert color="orange" variant="light" icon={<IconAlertCircle size={16} />}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                    <span>修改模型配置需要先登录本地账号（防止本机网页篡改）；当前仅可查看。</span>
                    <Button
                      size="compact-xs"
                      variant="light"
                      color="orange"
                      onClick={() => navigate("/login", { state: { from: "/settings" } })}
                    >
                      去登录
                    </Button>
                  </div>
                </Alert>
              )}

              {envLocked.length > 0 && (
                <Alert color="blue" variant="light" icon={<IconAlertCircle size={16} />}>
                  启动时检测到环境变量 {envLocked.join("、")}：它们会优先于这里保存的值。
                </Alert>
              )}

              {formError && (
                <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
                  {formError}
                </Alert>
              )}

              {settings.knowledge.embedStale && (
                <Alert
                  color="orange"
                  variant="light"
                  icon={<IconAlertCircle size={16} />}
                  title="嵌入模型已更换，向量索引需要重建"
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                    <span>
                      知识库现有的 {settings.knowledge.chunks} 个切片向量是用之前的嵌入模型生成的，与新配置不一致；不重建的话检索结果会明显变差。重建会用新模型重新计算全部向量，期间请不要关闭应用。
                    </span>
                    <Button
                      size="compact-sm"
                      variant="light"
                      color="orange"
                      loading={reindexing}
                      disabled={!token || reindexing}
                      onClick={() => void reindexKb()}
                    >
                      重建向量索引
                    </Button>
                  </div>
                </Alert>
              )}

              <section className="ls-card" style={{ overflow: "hidden" }}>
                {ROLE_META.map(({ key, label, hint, icon: Icon, tone }) => {
                  const view = settings.model[key];
                  const status = serviceFor(key);
                  const reachable = status?.reachable ?? false;
                  return (
                    <div key={key} className="ls-service-row">
                      <div className="ls-service-head">
                        <span className="ls-soft" data-tone={tone}>
                          <Icon size={18} stroke={1.9} />
                        </span>
                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div className="ls-service-name">{label}</div>
                          <div className="ls-service-hint">{hint}</div>
                        </div>
                        <span className="ls-status" data-tone={reachable ? "green" : "red"}>
                          <StatusDot ok={reachable} />
                          {reachable ? "已连接" : "未连接"}
                        </span>
                      </div>

                      <div className="ls-service-fields">
                        <TextInput
                          label="服务地址（Base URL）"
                          placeholder="http://127.0.0.1:9931/v1"
                          value={form[key].baseUrl}
                          onChange={(event) => updateRole(key, { baseUrl: event.currentTarget.value })}
                          disabled={!token}
                        />
                        <TextInput
                          label="模型名"
                          placeholder={settings.defaults[key].model}
                          value={form[key].model}
                          onChange={(event) => updateRole(key, { model: event.currentTarget.value })}
                          disabled={!token}
                        />
                        <TextInput
                          label="API Key"
                          type="password"
                          autoComplete="off"
                          placeholder={
                            clearKeys[key]
                              ? "保存后将清空已保存的 Key（点击右侧 × 可取消）"
                              : view.hasApiKey
                                ? "已保存，留空保持不变"
                                : "未设置，可留空"
                          }
                          value={form[key].apiKey}
                          onChange={(event) => updateApiKey(key, event.currentTarget.value)}
                          disabled={!token}
                          rightSection={
                            view.hasApiKey && token ? (
                              <Tooltip label={clearKeys[key] ? "取消清空" : "清空已保存的 Key"}>
                                <ActionIcon
                                  variant="subtle"
                                  size="sm"
                                  radius="sm"
                                  color={clearKeys[key] ? "orange" : "gray"}
                                  aria-label={clearKeys[key] ? "取消清空 API Key" : "清空已保存的 API Key"}
                                  onClick={() => toggleClearKey(key)}
                                >
                                  <IconX size={13} stroke={1.9} />
                                </ActionIcon>
                              </Tooltip>
                            ) : undefined
                          }
                        />
                      </div>

                      {status && !reachable && (
                        <div style={{ fontSize: 12, color: "var(--danger)", marginTop: 8 }}>
                          当前地址暂时连不上，请确认服务已启动，或换成可用的外部 OpenAI 兼容 API。
                        </div>
                      )}
                    </div>
                  );
                })}
              </section>

              <div className="ls-savebar">
                <div className="ls-savebar-state">
                  <StatusDot ok={!dirty} />
                  {dirty ? "有未保存的修改" : "所有更改已保存"}
                </div>
                <div className="ls-savebar-actions">
                  <Button variant="subtle" size="sm" onClick={fillDefaults} disabled={!token}>
                    填入默认值
                  </Button>
                  <Button
                    variant="default"
                    size="sm"
                    disabled={!dirty || saving}
                    onClick={() => {
                      if (!settings) return;
                      setForm(formFromSettings(settings));
                      setClearKeys({ chat: false, embed: false, rerank: false });
                    }}
                  >
                    撤销
                  </Button>
                  <Button
                    size="sm"
                    loading={saving}
                    disabled={!token || !dirty}
                    onClick={() => void save()}
                  >
                    保存并生效
                  </Button>
                </div>
              </div>

              <div className="ls-muted" style={{ textAlign: "center" }}>
                配置保存在本机并立即生效，下次启动沿用 · API Key 只保存在本机，不会在界面回显
              </div>
            </>
          )}

          {/* ============ 检索与外观 ============ */}
          {tab === "general" && (
            <>
              <SectionCard title="检索设置" subtitle="仅保存在本机，对下一条消息立即生效">
                <div style={{ display: "flex", alignItems: "flex-end", gap: 12 }}>
                  <NumberInput
                    label="引用条数上限（topK）"
                    description={`每次问答送入模型的引用片段数，${TOP_K_MIN}–${TOP_K_MAX}`}
                    value={topK}
                    min={TOP_K_MIN}
                    max={TOP_K_MAX}
                    step={1}
                    allowDecimal={false}
                    allowNegative={false}
                    clampBehavior="strict"
                    w={220}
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
              </SectionCard>

              <SectionCard
                title="学习提醒与专注"
                subtitle="控制学习提醒的生成时机与打卡页默认专注时长（保存在本机后端的设置里）"
              >
                <div style={{ display: "flex", gap: 16, flexWrap: "wrap", alignItems: "flex-end" }}>
                  <Switch
                    label="开启学习提醒"
                    description="逾期任务、复习、打卡与计划到期提醒"
                    checked={studyEnabled}
                    onChange={(event) => setStudyEnabled(event.currentTarget.checked)}
                    disabled={!token}
                  />
                  <TextInput
                    label="每日提醒时间"
                    placeholder="20:00"
                    description="到点后才生成每日类提醒（HH:MM）"
                    maxLength={5}
                    value={reminderTime}
                    onChange={(event) => setReminderTime(event.currentTarget.value)}
                    disabled={!token}
                    w={170}
                  />
                  <NumberInput
                    label="默认专注时长（分钟）"
                    description="5–240，打卡页默认值"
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
                    w={200}
                  />
                  <Button
                    variant="light"
                    size="sm"
                    loading={savingStudy}
                    disabled={!token || !studyDirty}
                    onClick={() => void saveStudy()}
                  >
                    保存偏好
                  </Button>
                </div>
              </SectionCard>

              <SectionCard
                title="启动与常驻"
                subtitle="关闭主窗口后会缩到系统托盘继续运行（提醒以系统通知弹出）；右键托盘图标选「退出 Studia」可彻底退出"
              >
                <Switch
                  label="开机自动启动"
                  description={
                    autostart?.supported === false
                      ? "当前系统不支持开机自启（仅 Windows）"
                      : "登录 Windows 后自动启动 Studia 并驻留托盘"
                  }
                  checked={Boolean(autostart?.enabled)}
                  disabled={!token || savingAutostart || autostart?.supported === false}
                  onChange={(event) => void toggleAutostart(event.currentTarget.checked)}
                />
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

          {/* ============ 账号与安全 ============ */}
          {tab === "account" && (
            <>
              {!token && (
                <SectionCard title="账号与安全" subtitle="登录后可修改个人资料、密码，或管理账号">
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
                    <span className="ls-muted">当前未登录，登录后可以使用个人资料与账号安全功能。</span>
                    <Button
                      size="sm"
                      onClick={() => navigate("/login", { state: { from: "/settings?tab=account" } })}
                    >
                      去登录
                    </Button>
                  </div>
                </SectionCard>
              )}

              {token && (
                <SectionCard
                  title="个人资料"
                  subtitle="修改本地账号的显示昵称，侧栏与账号菜单立即更新"
                >
                  <div style={{ display: "flex", alignItems: "flex-end", gap: 12, flexWrap: "wrap" }}>
                    <TextInput
                      label="昵称"
                      placeholder="输入新的昵称"
                      maxLength={24}
                      value={nickname}
                      onChange={(event) => setNickname(event.currentTarget.value)}
                      w={260}
                    />
                    <Button
                      variant="light"
                      size="sm"
                      loading={savingProfile}
                      disabled={!nickname.trim() || nickname.trim() === (user?.nickname ?? "")}
                      onClick={() => void saveProfile()}
                    >
                      保存昵称
                    </Button>
                    <span className="ls-muted">登录账号：{user?.username ?? "—"}</span>
                  </div>
                </SectionCard>
              )}

              {token && (
                <SectionCard
                  title="账号安全"
                  subtitle="修改登录密码，或注销账号并清空该账号的全部数据"
                >
                  <div style={{ display: "flex", gap: 12, flexWrap: "wrap", alignItems: "flex-end" }}>
                    <PasswordInput
                      label="当前密码"
                      autoComplete="current-password"
                      value={oldPassword}
                      onChange={(event) => setOldPassword(event.currentTarget.value)}
                      w={190}
                    />
                    <PasswordInput
                      label="新密码"
                      placeholder="至少 6 位"
                      autoComplete="new-password"
                      value={newPassword}
                      onChange={(event) => setNewPassword(event.currentTarget.value)}
                      w={190}
                    />
                    <PasswordInput
                      label="确认新密码"
                      autoComplete="new-password"
                      value={confirmPassword}
                      onChange={(event) => setConfirmPassword(event.currentTarget.value)}
                      w={190}
                    />
                    <Button
                      variant="light"
                      size="sm"
                      loading={changingPassword}
                      disabled={!oldPassword || !newPassword || !confirmPassword}
                      onClick={() => void submitPassword()}
                    >
                      修改密码
                    </Button>
                  </div>
                  <div
                    style={{
                      marginTop: 16,
                      paddingTop: 14,
                      borderTop: "1px solid rgba(127,127,127,0.18)",
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      flexWrap: "wrap",
                    }}
                  >
                    <div>
                      <div style={{ fontWeight: 600, fontSize: 13 }}>注销账号</div>
                      <div className="ls-muted" style={{ fontSize: 12 }}>
                        删除账号及该账号下的学习计划、打卡、错题、消息与对话记录，不可恢复。
                      </div>
                    </div>
                    <Button
                      variant="light"
                      color="red"
                      size="sm"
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
                  subtitle="知识库、学习记录与账号都在同一个 SQLite 文件里 · 自动保留最近 7 日 + 4 周快照"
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
                  {backupDir && (
                    <div className="ls-muted" style={{ marginBottom: 10, wordBreak: "break-all" }}>
                      备份目录：{backupDir}
                    </div>
                  )}
                  {backupLoading && backups.length === 0 ? (
                    <SkeletonCard lines={2} padding={12} />
                  ) : backups.length === 0 ? (
                    <div className="ls-muted">还没有备份记录，点击「立即备份」生成第一份快照。</div>
                  ) : (
                    <div className="ls-backup-list">
                      {(showAllBackups ? backups : backups.slice(0, 6)).map((item) => (
                        <div key={item.name} className="ls-backup-row">
                          <span className="ls-backup-name">{item.name}</span>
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
                              onClick={() => setRestoreTarget({ name: item.name, label: item.name })}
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
                      可直接从快照在线恢复（恢复前自动留一份 pre-restore 快照），也可导出到 U 盘等位置保存
                    </span>
                  </div>
                </SectionCard>
              )}
            </>
          )}

          {/* ============ 关于 ============ */}
          {tab === "about" && (
            <>
              {/* 版本与更新 Hero（参考豆包账号卡片的紧凑布局：左侧品牌信息，右侧胶囊按钮） */}
              <section className="ls-card ls-app-hero">
                <div className="ls-app-hero-top">
                  <div className="ls-app-hero-brand">
                    <span className="ls-app-hero-logo">
                      <BrandMark size={38} />
                    </span>
                    <div style={{ minWidth: 0 }}>
                      <div className="ls-app-hero-title">Studia</div>
                      <div className="ls-app-hero-sub">
                        本地 AI 学习工作台 · 当前版本{" "}
                        <strong className="ls-num">v{version ?? "—"}</strong>
                      </div>
                    </div>
                  </div>
                  <Button
                    radius="xl"
                    size="sm"
                    leftSection={
                      updateState.status === "available" ? (
                        <IconDownload size={14} stroke={1.9} />
                      ) : (
                        <IconRefresh size={14} stroke={1.9} />
                      )
                    }
                    loading={updateState.status === "checking"}
                    disabled={!updaterSupported || updateState.status === "installing"}
                    onClick={() => {
                      if (updateState.status === "available") {
                        void handleInstallUpdate(updateState.info);
                      } else {
                        void handleCheckUpdate();
                      }
                    }}
                  >
                    {updateState.status === "available"
                      ? `更新到 v${updateState.info.version}`
                      : updateState.status === "uptodate"
                        ? "已是最新版本"
                        : updateState.status === "installing"
                          ? "正在更新…"
                          : "检查更新"}
                  </Button>
                </div>

                <div className="ls-app-hero-status">
                  {updateState.status === "idle" && (
                    <span className="ls-muted">
                      更新由 GitHub Releases 托管，无需自购服务器；点击右上角即可检查新版本。
                    </span>
                  )}
                  {updateState.status === "checking" && (
                    <span className="ls-muted">正在连接 GitHub 检查最新版本…</span>
                  )}
                  {updateState.status === "uptodate" && (
                    <span style={{ color: "var(--ok)" }}>
                      当前已是最新版本{version ? ` v${version}` : ""}。
                    </span>
                  )}
                  {updateState.status === "error" && (
                    <span style={{ color: "var(--danger)" }}>
                      检查或更新失败：{updateState.message}
                    </span>
                  )}
                  {updateState.status === "available" && (
                    <div>
                      <div style={{ color: "var(--ink)", fontWeight: 600 }}>
                        发现新版本 v{updateState.info.version}
                        <span className="ls-muted" style={{ fontWeight: 400, marginLeft: 8 }}>
                          当前 v{updateState.info.currentVersion}
                        </span>
                      </div>
                      {updateState.info.body && (
                        <div
                          className="ls-muted"
                          style={{ marginTop: 6, whiteSpace: "pre-wrap", maxHeight: 120, overflow: "auto" }}
                        >
                          {updateState.info.body}
                        </div>
                      )}
                    </div>
                  )}
                  {updateState.status === "installing" && (
                    <div>
                      <div style={{ color: "var(--ink)" }}>
                        {updateState.progress.phase === "downloading" &&
                          (updateState.progress.percent !== undefined
                            ? `正在下载 v${updateState.info.version}：${updateState.progress.percent}%`
                            : `正在下载 v${updateState.info.version}…`)}
                        {updateState.progress.phase === "installing" &&
                          `v${updateState.info.version} 下载完成，正在安装，应用即将自动重启…`}
                        {updateState.progress.phase === "done" &&
                          `v${updateState.info.version} 已安装，正在重启应用…`}
                      </div>
                      <div className="ls-muted" style={{ marginTop: 4 }}>
                        下载期间请保持网络畅通，安装时不要手动关闭应用。
                      </div>
                    </div>
                  )}
                  {!updaterSupported && (
                    <div className="ls-muted" style={{ marginTop: 6 }}>
                      当前在浏览器中运行，应用内自动更新仅在安装后的桌面版可用。
                    </div>
                  )}
                </div>
              </section>

              <SectionCard
                title="更新公告"
                subtitle="近期版本更新与修复记录 · 离线也能查看"
                extra={<span className="ls-chip">最新 v{UPDATE_ANNOUNCEMENTS[0]?.version ?? "—"}</span>}
              >
                <div className="ls-changelog-list">
                  {UPDATE_ANNOUNCEMENTS.map((item, index) => (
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

              <SectionCard title="当前配置" subtitle="保存的模型配置概览（不显示地址细节与密钥）">
                <div className="ls-about-grid">
                  {ROLE_META.map(({ key, label, icon: Icon, tone }) => (
                    <div key={key} className="ls-about-item">
                      <span className="ls-soft" data-tone={tone} style={{ width: 32, height: 32 }}>
                        <Icon size={16} stroke={1.9} />
                      </span>
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 11.5, color: "var(--ink-3)", lineHeight: 1.3 }}>{label}</div>
                        <div
                          style={{ fontSize: 13, fontWeight: 600, color: "var(--ink)", marginTop: 2 }}
                          title={settings.model[key].model}
                        >
                          <span
                            style={{
                              display: "block",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {settings.model[key].model}
                          </span>
                        </div>
                      </div>
                    </div>
                  ))}
                </div>
                <div className="ls-muted" style={{ marginTop: 12 }}>
                  配置状态：
                  {settings.server.persisted ? "已保存到本机配置，重启后仍生效" : "使用默认配置（尚未在本页保存过）"}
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
              将用备份「{restoreTarget.label}」覆盖当前数据库：当前的学习记录、知识库与账号都会被替换。恢复前服务端会自动保存一份当前数据的 pre-restore 快照，可用于回退。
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