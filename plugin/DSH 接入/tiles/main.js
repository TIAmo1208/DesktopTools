// DSH 接入的原生渲染树入口：只声明树，不碰 DOM、网络或浏览器 API。
//
// 数据由宿主按清单 [state] 拉取后作为 `input.snapshot` 注入（ADR-0054：只读能力走输入快照，
// 插件不持有通道与订阅）。没有快照时显示明确的等待态；字段缺失一律写「—」，不写 0 冒充未知。

/**
 * 读连接状态：只按快照是否到达与 `stale` 判定，不猜服务健康。
 * @param {any} snapshot 宿主注入的状态快照。
 * @returns {string} 一行状态文案。
 */
function readStatus(snapshot) {
    if (snapshot === null || typeof snapshot !== "object") return "原生渲染路径：等待状态注入";
    if (snapshot.stale === true) return "数据陈旧";
    return "已连接";
}

/**
 * 读待决与运行中的数量；只接受权威非负整数。
 * @param {any} snapshot 宿主注入的状态快照。
 * @returns {{ pending?: number, running?: number }} 可展示的计数；不可用时不出现该字段。
 */
function readCounts(snapshot) {
    const counts = {};
    if (snapshot === null || typeof snapshot !== "object") return counts;
    if (Array.isArray(snapshot.pending)) counts.pending = snapshot.pending.length;
    if (Array.isArray(snapshot.sessions)) counts.running = snapshot.sessions.filter(row => row?.status === "running").length;
    return counts;
}

/**
 * 读余额行：只取快照顺序的第一个钱包，不换算、不求和。
 * @param {any} snapshot 宿主注入的状态快照。
 * @returns {string | undefined} 余额文案；不可用且没有明确原因时返回 undefined（整行不出现）。
 */
function readBalance(snapshot) {
    const balance = snapshot?.balance;
    if (balance === null || typeof balance !== "object") return undefined;
    if (balance.status === "logged-out") return "账号未登录";
    if (balance.status === "unauthorized") return "余额未授权";
    if (balance.status === "error") return "余额读取失败";
    const wallet = Array.isArray(balance.wallets) ? balance.wallets[0] : undefined;
    if (wallet === undefined || typeof wallet.amount !== "string" || wallet.amount === "") return undefined;
    return `${typeof wallet.currency === "string" ? wallet.currency : "?"} ${wallet.amount}`;
}

/**
 * 声明本插件的渲染树。
 * @param {any} input 宿主入参：`{ instanceId, tileType, events, snapshot? }`。
 * @returns {any} 渲染树。
 */
export default function render(input) {
    const snapshot = input?.snapshot ?? null;
    const counts = readCounts(snapshot);
    const balance = readBalance(snapshot);
    const lines = [];
    if (counts.pending !== undefined) lines.push({ type: "text", text: `待决 ${counts.pending}`, size: "caption", tone: "--fence-text" });
    if (counts.running !== undefined) lines.push({ type: "text", text: `运行 ${counts.running}`, size: "caption", tone: "--fence-muted" });
    if (balance !== undefined) lines.push({ type: "text", text: balance, size: "caption", tone: "--fence-muted" });
    return {
        type: "column",
        gap: 6,
        padding: 10,
        background: "--fence-surface",
        radius: 10,
        children: [
            {
                type: "row",
                gap: 6,
                children: [
                    { type: "status_dot", tone: snapshot === null ? "--fence-muted" : "--fence-active" },
                    { type: "text", text: "DSH 接入", tone: "--fence-text" },
                    { type: "spacer" },
                    { type: "text", text: String(input?.instanceId ?? ""), size: "caption", tone: "--fence-muted" }
                ]
            },
            { type: "text", text: readStatus(snapshot), size: "caption", tone: "--fence-muted", truncateLines: 2 },
            ...lines
        ]
    };
}
