import type { ComponentManifest } from "../../../contracts/component.ts";
import { ISLAND_MESSAGE_CARD_ID, pluginDisabledByHost } from "../../../contracts/settings.ts";

const ISLAND_CARD_LIMIT = 32;
const ISLAND_CARD_PREFIXES = ["official.", "plugin."];

/** 岛卡顺序只保留合法身份，按首次出现去重并限制数量。 */
export const normalizeIslandCardOrder = (order: readonly string[]) =>
    [...new Set(order.filter((id) => ISLAND_CARD_PREFIXES.some((prefix) => id.startsWith(prefix) && id.length > prefix.length)))].slice(0, ISLAND_CARD_LIMIT);

/** 开关直接增删同一份岛卡顺序。 */
export const updateIslandCardOrder = (order: readonly string[], cardId: string, enabled: boolean) => {
    const normalized = normalizeIslandCardOrder(order);
    return enabled ? normalizeIslandCardOrder([...normalized, cardId]) : normalized.filter((id) => id !== cardId);
};

/** 在可用卡列表内移动一格，边界动作保持原顺序。 */
export const moveIslandCard = (order: readonly string[], cardId: string, direction: -1 | 1) => {
    const normalized = normalizeIslandCardOrder(order);
    const index = normalized.indexOf(cardId);
    const target = index + direction;
    if (index < 0 || target < 0 || target >= normalized.length) return normalized;
    [normalized[index], normalized[target]] = [normalized[target], normalized[index]];
    return normalized;
};

/** 行动作可用性由当前启用顺序唯一决定。 */
export const islandCardAvailability = (order: readonly string[], cardId: string) => {
    const normalized = normalizeIslandCardOrder(order);
    const index = normalized.indexOf(cardId);
    return { enabled: index >= 0, canMoveUp: index > 0, canMoveDown: index >= 0 && index < normalized.length - 1 };
};

/** 清单里的岛卡按已启用顺序优先，其余按名称稳定排列。 */
export const sortIslandCardRows = <T extends { id: string; name: string }>(rows: readonly T[], order: readonly string[]): T[] => {
    const positions = new Map(normalizeIslandCardOrder(order).map((id, index) => [id, index]));
    return [...rows].sort((left, right) => {
        const leftIndex = positions.get(left.id);
        const rightIndex = positions.get(right.id);
        if (leftIndex !== undefined || rightIndex !== undefined) return (leftIndex ?? Number.MAX_SAFE_INTEGER) - (rightIndex ?? Number.MAX_SAFE_INTEGER);
        return left.name.localeCompare(right.name, "zh");
    });
};

/** 岛卡列表：清单卡与设置内的合成卡（消息通知）共用同一份排序；停用插件的卡不列。 */
export const sortIslandCardManifests = (manifests: readonly ComponentManifest[], order: readonly string[], disabledPlugins: readonly string[] = []) =>
    sortIslandCardRows(manifests.filter((manifest) => manifest.island === true && !pluginDisabledByHost(manifest.id, disabledPlugins)), order);

/** 锚点显示二级页的插件卡：清单声明 island 且已启用（在卡片顺序里）。 */
export const islandAnchorPluginCards = <T extends { id: string }>(cards: readonly T[], order: readonly string[]): T[] =>
    cards.filter((card) => card.id.startsWith("plugin.") && order.includes(card.id));

/** 卡内收起默认：收集箱用偏好默认，消息卡按规格默认收起到最近一条，其余默认展开。 */
export const islandCardCollapseDefault = (
    componentId: string,
    collectDefault: boolean,
    defaultCollapsed: Readonly<Record<string, boolean>> = {},
): boolean => {
    // 统一优先级（t102/t103）：有逐卡「默认收起」键就以它为准；缺省时收集箱回退旧 collectDefault、消息卡回退收起、普通卡展开。
    if (Object.prototype.hasOwnProperty.call(defaultCollapsed, componentId)) return defaultCollapsed[componentId] === true;
    return componentId === "official.collect-box" ? collectDefault : componentId === ISLAND_MESSAGE_CARD_ID;
};
