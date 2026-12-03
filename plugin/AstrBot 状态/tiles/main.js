// AstrBot 状态的原生渲染树入口：只声明树，不碰 DOM、网络或浏览器 API。
//
// 数据由宿主按清单 [state] 的 listen 模式接收 8765 推送后注入 `input.snapshot`（ADR-0054）；
// 六类格子共用同一份视图模型（model.js 的 *View 函数），页面与原生两侧渲染同一组结论。
import { resolveTileType, parseSnapshot, statusView, uptimeView, platformsView, resourcesView, messagesView, logsView, TILE_TYPES } from "../model.js";

/** 四档结论对应的状态点令牌：ok 用活动色，warn 用警告色，离线与未知用次要色（未知不等于错误）。 */
const LEVEL_TONE = { ok: "--fence-active", warn: "--fence-warning", off: "--fence-muted", unknown: "--fence-muted" };

/** 取本轮时间：优先宿主时间快照，缺省用语言内建的 Date（不请求任何能力）。 */
function nowOf(input) {
    const millis = input?.hostTime?.unixMillis;
    return typeof millis === "number" && Number.isFinite(millis) ? millis : Date.now();
}

/** 一行说明文字；无内容时返回 null，调用方按需过滤。 */
function caption(text, tone = "--fence-muted") {
    return typeof text === "string" && text.length > 0 ? { type: "text", text, size: "caption", tone, truncateLines: 2 } : null;
}

/** 六类格子共用的外壳：标题行（状态点 + 类型名）+ 内容。 */
function shell(tileType, snapshot, body) {
    return {
        type: "column",
        gap: 6,
        padding: 10,
        background: "--fence-surface",
        radius: 8,
        children: [
            {
                type: "row",
                gap: 6,
                children: [
                    { type: "status_dot", tone: snapshot ? "--fence-active" : "--fence-muted" },
                    { type: "text", text: TILE_TYPES[tileType] ?? "状态", tone: "--fence-text" },
                    { type: "spacer" },
                    { type: "text", text: snapshot ? "实时" : "等待推送", size: "caption", tone: "--fence-muted" }
                ]
            },
            ...body
        ]
    };
}

/** 没有快照时的统一等待态：不编造数字，也不显示 0。 */
function waiting(tileType) {
    return shell(tileType, null, [{ type: "text", text: "等待 AstrBot 推送", size: "caption", tone: "--fence-muted", truncateLines: 2 }]);
}

/** 状态格：结论点 + 结论 + 就绪时长。 */
function statusTile(snapshot, now) {
    const view = statusView(snapshot, now);
    return shell("status", snapshot, [
        {
            type: "row",
            gap: 6,
            children: [
                { type: "status_dot", tone: LEVEL_TONE[view.level] ?? "--fence-muted" },
                { type: "text", text: view.stale ? "数据陈旧" : view.label, tone: "--fence-text" },
                { type: "spacer" }
            ]
        },
        ...(view.empty ? [caption("暂无数据")] : [caption(view.readyText)])
    ]);
}

/** 就绪时长格：只显示时长，空的写「—」。 */
function uptimeTile(snapshot, now) {
    const view = uptimeView(snapshot, now);
    return shell("uptime", snapshot, [{ type: "text", text: view.empty ? "—" : view.text, size: "title", tone: "--fence-text" }, ...(view.empty ? [caption("暂无数据")] : [])]);
}

/** 平台连接格：一行结论 + 每个平台一行（名称、状态、错误原因）。 */
function platformsTile(snapshot, now) {
    const view = platformsView(snapshot, now);
    if (view.empty) {
        return shell("platforms", snapshot, [caption("暂无数据")]);
    }
    const rows = [];
    for (const row of view.rows ?? []) {
        rows.push({
            type: "row",
            gap: 6,
            children: [
                { type: "text", text: row.name, size: "caption", tone: "--fence-text" },
                { type: "spacer" },
                { type: "text", text: row.statusLabel, size: "caption", tone: row.hasError ? "--fence-warning" : "--fence-muted" }
            ]
        });
        if (row.hasError && typeof row.error === "string" && row.error.length > 0) {
            rows.push({ type: "text", text: row.error, size: "caption", tone: "--fence-error", truncateLines: 1 });
        }
    }
    return shell("platforms", snapshot, [...(view.summary ? [caption(view.summary, "--fence-text")] : []), ...rows]);
}

/** 资源占用格：CPU、内存、线程三行。 */
function resourcesTile(snapshot, now) {
    const view = resourcesView(snapshot, now);
    if (view.empty) {
        return shell("resources", snapshot, [caption("暂无数据")]);
    }
    return shell("resources", snapshot, [
        caption(`CPU ${view.cpuText}`, "--fence-text"),
        caption(`内存 ${view.memoryText}`, "--fence-text"),
        caption(view.threadsText)
    ]);
}

/** 消息量格：总量 + 分时柱（柱高来自视图，不重新推算）。 */
function messagesTile(snapshot, now) {
    const view = messagesView(snapshot, now);
    if (view.empty) {
        return shell("messages", snapshot, [caption("暂无数据")]);
    }
    // 柱节点要 0–1 的占比；视图给的是 0–100 的百分比高度。
    const values = (view.bars ?? []).map(bar => (typeof bar.height === "number" ? bar.height / 100 : 0));
    return shell("messages", snapshot, [
        { type: "text", text: view.totalText, size: "title", tone: "--fence-text" },
        ...(values.length > 0 ? [{ type: "bars", values, tone: "--fence-text" }] : [])
    ]);
}

/** 运行日志格：时间 + 等级 + 内容，最多视图给出的节点数。 */
function logsTile(snapshot, now) {
    const view = logsView(snapshot, now);
    if (view.empty) {
        return shell("logs", snapshot, [caption("暂无数据")]);
    }
    const nodes = (view.nodes ?? []).slice(0, 5).map(node => ({
        type: "text",
        text: `${node.time} ${node.level} ${node.text}`,
        size: "caption",
        tone: node.levelClass === "error" ? "--fence-error" : node.levelClass === "warning" ? "--fence-warning" : "--fence-muted",
        truncateLines: 2
    }));
    return shell("logs", snapshot, [...nodes, ...(view.updatedText ? [caption(view.updatedText)] : [])]);
}

/**
 * 声明本格子的渲染树。
 * @param {any} input 宿主入参：`{ instanceId, tileType, events, snapshot?, hostTime? }`。
 * @returns {any} 渲染树。
 */
export default function render(input) {
    const snapshot = input?.snapshot ?? null;
    const tileType = resolveTileType(input?.tileType);
    if (!snapshot) return waiting(tileType);
    const now = nowOf(input);
    // 视图函数消费的是归一化快照：原始推送先经 model.js 的 parseSnapshot 清洗（与页面路径同一份解析）。
    const parsed = parseSnapshot(snapshot);
    switch (tileType) {
        case "uptime":
            return uptimeTile(parsed, now);
        case "platforms":
            return platformsTile(parsed, now);
        case "resources":
            return resourcesTile(parsed, now);
        case "messages":
            return messagesTile(parsed, now);
        case "logs":
            return logsTile(parsed, now);
        case "status":
        default:
            return statusTile(parsed, now);
    }
}
