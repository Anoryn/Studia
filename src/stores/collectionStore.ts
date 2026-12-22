import { create } from "zustand";
import { deleteCollection, listCollections } from "../lib/api";
import type { CollectionInfo } from "../types/collection";

/** 当前集合选择。放全局 store 避免逐层透传；不持久化，刷新回全库。 */

/** 选择器里代表「不传 collection_id」的哨兵值，不会与真实集合 id 冲突。 */
export const ALL_COLLECTIONS = "__all__";

interface CollectionState {
  collections: CollectionInfo[];
  /** `ALL_COLLECTIONS` 或具体集合 id。 */
  selectedId: string;
  loading: boolean;
  error: string | null;
  /** 拉取集合列表；选中的集合已消失时自动回退到「全部集合」。 */
  load: () => Promise<void>;
  select: (id: string) => void;
  /** 删除集合（级联删 chunk）；若删的是当前集合，先回退再刷新。 */
  remove: (id: string) => Promise<void>;
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export const useCollectionStore = create<CollectionState>((set, get) => ({
  collections: [],
  selectedId: ALL_COLLECTIONS,
  loading: false,
  error: null,

  load: async () => {
    set({ loading: true, error: null });
    try {
      const collections = await listCollections();
      const { selectedId } = get();
      const stillExists =
        selectedId === ALL_COLLECTIONS ||
        collections.some((item) => item.id === selectedId);
      set({
        collections,
        loading: false,
        selectedId: stillExists ? selectedId : ALL_COLLECTIONS,
      });
    } catch (error) {
      // 后端未启动时不要清空列表：保留上一次结果，只报错。
      set({ loading: false, error: describe(error) });
    }
  },

  select: (id) => set({ selectedId: id }),

  remove: async (id) => {
    if (id === ALL_COLLECTIONS) return;
    // 先回退再删：删除请求飞行期间 UI 不会停留在已不存在的集合上。
    if (get().selectedId === id) set({ selectedId: ALL_COLLECTIONS });
    await deleteCollection(id);
    await get().load();
  },
}));

/** 具体集合 id；「全部集合」时返回 `undefined`（调用方据此不传 `collection_id`）。 */
export function selectedCollectionParam(state: CollectionState): string | undefined {
  return state.selectedId === ALL_COLLECTIONS ? undefined : state.selectedId;
}

/** 当前选择对应的集合对象；「全部集合」或尚未加载到 → `undefined`。 */
export function findSelectedCollection(
  collections: CollectionInfo[],
  selectedId: string,
): CollectionInfo | undefined {
  return collections.find((item) => item.id === selectedId);
}
