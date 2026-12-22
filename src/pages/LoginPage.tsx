import { Alert, Anchor, Button, SegmentedControl, TextInput } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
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
  const from = (location.state as LocationState | null)?.from ?? "/study";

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
    <div className="ls-scroll ls-auth-wrap">
      <div className="ls-auth-card">
        <div className="ls-auth-head">
          <BrandMark size={40} radius={12} />
          <h1 className="ls-auth-title">登录 Studia</h1>
          <p className="ls-auth-sub">学习计划、打卡、答疑与诊断数据都只保存在这台电脑上</p>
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
          onKeyDown={(event) => {
            if (event.key === "Enter") void submit();
          }}
          autoComplete={mode === "login" ? "current-password" : "new-password"}
        />

        {mode === "register" && (
          <TextInput
            label="确认密码"
            type="password"
            placeholder="再输入一次"
            value={confirm}
            onChange={(event) => setConfirm(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void submit();
            }}
            autoComplete="new-password"
          />
        )}

        <Button loading={busy} size="md" onClick={() => void submit()} mt={2}>
          {mode === "login" ? "登录" : "注册并登录"}
        </Button>

        <div className="ls-auth-foot">
          <span>不想登录？</span>
          <Anchor
            size="12px"
            component="button"
            type="button"
            style={{ color: "var(--brand)", fontWeight: 500 }}
            onClick={() => navigate("/")}
          >
            返回知识库对话
          </Anchor>
        </div>
      </div>
    </div>
  );
}