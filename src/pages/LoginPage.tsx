import { Alert, Anchor, Button, SegmentedControl, TextInput } from "@mantine/core";
import { IconAlertCircle, IconArrowLeft, IconLock } from "@tabler/icons-react";
import { useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import BrandMark from "../components/BrandMark";
import { useAuthStore } from "../stores/authStore";

type Mode = "login" | "register";

interface LocationState {
  from?: string;
}

/** 本地账号登录 / 注册页。账号只存在本机 SQLite，不联网、不依赖微信。 */
export default function LoginPage() {
  const navigate = useNavigate();
  const location = useLocation();
  const from = (location.state as LocationState | null)?.from ?? "/";

  const login = useAuthStore((state) => state.login);
  const register = useAuthStore((state) => state.register);
  const busy = useAuthStore((state) => state.busy);
  const error = useAuthStore((state) => state.error);
  const clearError = useAuthStore((state) => state.clearError);

  const [mode, setMode] = useState<Mode>("login");
  const [username, setUsername] = useState("");
  const [nickname, setNickname] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);

  const submit = async () => {
    setLocalError(null);
    clearError();
    const name = username.trim();
    if (!name || !password) {
      setLocalError("请输入用户名和密码");
      return;
    }
    if (mode === "register") {
      if (name.length < 2) {
        setLocalError("用户名至少 2 个字符");
        return;
      }
      if (password.length < 6) {
        setLocalError("密码至少 6 位");
        return;
      }
      if (password !== confirm) {
        setLocalError("两次输入的密码不一致");
        return;
      }
    }
    try {
      if (mode === "login") {
        await login(name, password);
      } else {
        await register(name, password, nickname.trim() || undefined);
      }
      navigate(from, { replace: true });
    } catch {
      // 错误信息已存入 authStore.error
    }
  };

  const message = localError ?? error;

  return (
    <main className="ls-scroll sign-in">
      <aside className="login-art" aria-hidden="true"><div className="wordmark"><BrandMark size={37} />Studia</div></aside>
      <div className="login-pane">
        <button type="button" className="text-link back" onClick={() => navigate("/chat")}>
          <IconArrowLeft size={16} />返回对话
        </button>
      <form className="ls-auth-card" onSubmit={(event) => { event.preventDefault(); if (!busy) void submit(); }}>
        <div className="ls-auth-head">
          <h1 className="ls-title">{mode === "login" ? "欢迎回来" : "创建本地账号"}</h1>
          <p>{mode === "login" ? "登录 Studia，继续使用你的知识库与 AI 助手。" : "用于保存这台电脑上的知识库、对话记录与个人设置。"}</p>
        </div>

        <SegmentedControl
          fullWidth
          value={mode}
          onChange={(value) => {
            setMode(value as Mode);
            setLocalError(null);
            clearError();
          }}
          data={[
            { label: "登录", value: "login" },
            { label: "注册新账号", value: "register" },
          ]}
        />

        {message && (
          <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
            {message}
          </Alert>
        )}

        <TextInput
          label="用户名"
          placeholder="2–32 个字符，不含空格"
          value={username}
          onChange={(event) => setUsername(event.currentTarget.value)}
          autoComplete="username"
        />

        {mode === "register" && (
          <TextInput
            label="昵称（可选）"
            placeholder="默认与用户名相同"
            value={nickname}
            onChange={(event) => setNickname(event.currentTarget.value)}
          />
        )}

        <TextInput
          label="密码"
          type="password"
          placeholder={mode === "register" ? "至少 6 位" : "输入密码"}
          value={password}
          onChange={(event) => setPassword(event.currentTarget.value)}
          autoComplete={mode === "login" ? "current-password" : "new-password"}
        />

        {mode === "register" && (
          <TextInput
            label="确认密码"
            type="password"
            placeholder="再输入一次"
            value={confirm}
            onChange={(event) => setConfirm(event.currentTarget.value)}
            autoComplete="new-password"
          />
        )}

        <Button type="submit" loading={busy} size="md" mt={2}>
          {mode === "login" ? "登录" : "注册并登录"}
        </Button>

        <div className="entry-note"><IconLock size={15} />账号和学习记录仅保存在本机</div>
        <div className="ls-auth-foot">
          <span>不想登录？</span>
          <Anchor
            size="12px"
            component="button"
            type="button"
            style={{ color: "var(--brand)", fontWeight: 500 }}
            onClick={() => navigate("/chat")}
          >
            返回知识库对话
          </Anchor>
        </div>
      </form>
      </div>
    </main>
  );
}
