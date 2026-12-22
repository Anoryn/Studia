import { TextInput } from "@mantine/core";
import { IconSearch } from "@tabler/icons-react";
import { useState } from "react";

export interface DrawerSearchProps {
  onQueryChange?: (query: string) => void;
}

/** 抽屉里的搜索框：只维护输入态，不接检索逻辑。 */
export default function DrawerSearch({ onQueryChange }: DrawerSearchProps) {
  const [query, setQuery] = useState("");

  return (
    <div className="ls-drawer-search">
      <TextInput
        value={query}
        onChange={(event) => {
          const next = event.currentTarget.value;
          setQuery(next);
          onQueryChange?.(next);
        }}
        placeholder="搜索历史…"
        aria-label="搜索历史"
        leftSection={<IconSearch size={14} />}
        leftSectionPointerEvents="none"
        styles={{
          input: {
            backgroundColor: "var(--surface-2)",
            borderColor: "transparent",
            fontSize: 13,
          },
        }}
      />
    </div>
  );
}