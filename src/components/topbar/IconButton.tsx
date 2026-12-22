import { ActionIcon, Tooltip } from "@mantine/core";
import type { TablerIcon } from "@tabler/icons-react";
import type { CSSProperties } from "react";

export interface IconButtonProps {
  label: string;
  icon: TablerIcon;
  onClick?: () => void;
  size?: number;
  radius?: number;
  iconSize?: number;
  className?: string;
  loading?: boolean;
}

/** 统一图标按钮：32px / 圆角 8 / 次级墨色，hover 浅底。 */
export default function IconButton({
  label,
  icon: Icon,
  onClick,
  size = 32,
  radius = 8,
  iconSize = 17,
  className,
  loading,
}: IconButtonProps) {
  return (
    <Tooltip label={label} openDelay={400} withArrow>
      <ActionIcon
        variant="subtle"
        color="gray"
        size={size}
        radius={radius}
        onClick={onClick}
        aria-label={label}
        loading={loading}
        className={className}
        style={
          {
            "--ai-color": "var(--ink-2)",
            "--ai-hover": "var(--surface-2)",
            "--ai-hover-color": "var(--ink)",
          } as CSSProperties
        }
      >
        <Icon size={iconSize} stroke={1.75} />
      </ActionIcon>
    </Tooltip>
  );
}