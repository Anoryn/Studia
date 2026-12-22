import { Button } from "@mantine/core";
import { IconLogout } from "@tabler/icons-react";
import { useAuthStore } from "../../stores/authStore";
import IconButton from "../topbar/IconButton";

export interface DrawerFooterProps {
  onNavigate: (path: string) => void;
}

/** 抽屉底部：只保留账号状态（导航入口统一在顶栏，不在这里重复）。 */
export default function DrawerFooter({ onNavigate }: DrawerFooterProps) {
  const token = useAuthStore((state) => state.token);
  const user = useAuthStore((state) => state.user);
  const logout = useAuthStore((state) => state.logout);

  if (!token) {
    return (
      <div className="ls-drawer-foot">
        <Button variant="default" size="xs" fullWidth onClick={() => onNavigate("/login")}>
          登录 / 注册
        </Button>
      </div>
    );
  }

  const name = user?.nickname || user?.username || "已登录";

  return (
    <div className="ls-drawer-foot">
      <button
        type="button"
        className="ls-drawer-foot-user"
        style={{ border: 0, background: "transparent", cursor: "pointer", padding: 0, fontFamily: "inherit" }}
        onClick={() => onNavigate("/settings")}
      >
        <span className="ls-avatar" style={{ width: 26, height: 26, fontSize: 11.5, cursor: "pointer" }}>
          {name.slice(0, 1).toUpperCase()}
        </span>
        <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{name}</span>
      </button>
      <IconButton
        label="退出登录"
        icon={IconLogout}
        size={28}
        iconSize={15}
        onClick={() => {
          void logout().then(() => onNavigate("/"));
        }}
      />
    </div>
  );
}