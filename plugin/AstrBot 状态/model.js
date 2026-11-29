/**
 * AstrBot 状态的纯逻辑：快照解析、六类视图、文案与设置页版本视图。
 *
 * 页面插件（index.js）与原生渲染树入口（tiles/main.js）共用本模块；这里不允许出现 DOM、
 * 浏览器全局或宿主桥接，QuickJS 里也能直接求值。
 */

export const DISPLAY_STALE_MS = 60_000; // 显示过期：最近一次快照超过该时长。
export const RECEIVE_TOO_LATE_MS = 30_000; // 接收判定：到得太晚的推送不进缓存。
export const SAMPLE_INTERVAL_SEC = 5; // 契约约定的采集间隔，用于「间隔 5 秒」文案。
export const PROBE_LEVELS = new Set(["ok", "warn", "off", "unknown"]); // 快照 v2 的四档结论。
export const PLATFORM_ROWS = 6; // 平台连接单套布局最多显示的平台行数，其余折成「还有 N 个」。
export const LOG_ROWS = 5; // 运行日志单套布局最多显示的时间轴节点数。

export const TILE_TYPES = {
    status: "状态",
    uptime: "就绪时长",
    platforms: "平台连接",
    resources: "资源占用",
    messages: "消息量",
    logs: "运行日志",
};

/** 四档结论的文案与状态点语义。未知不等于离线，探测被拒不等于服务停止。 */
export const LEVEL_VIEW = {
    ok: { label: "在线", className: "ok" },
    off: { label: "离线", className: "off" },
    warn: { label: "探测被拒", className: "warn" },
    unknown: { label: "未知", className: "unknown" },
};

/** 未知类型回落到状态类型，不假设宿主一定给了合法值。 */
export const resolveTileType = (tileType) => (typeof tileType === "string" && tileType in TILE_TYPES ? tileType : "status");

/** 有限数字，否则 null。 */
const finiteOrNull = (value) => (typeof value === "number" && Number.isFinite(value) ? value : null);

/** 非负整数，否则 null。 */
const intOrNull = (value) => (Number.isSafeInteger(value) && value >= 0 ? value : null);

/** 短文本，超长截断到契约上限。 */
const textOrNull = (value, limit = 500) => (typeof value === "string" ? value.slice(0, limit) : null);

/** 本地时钟文案，用于悬停与日志时间列。 */
export function formatClock(seconds) {
    if (!Number.isFinite(seconds) || seconds <= 0) return "—";
    return new Date(seconds * 1000).toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false });
}

/** 本地绝对时间文案，用于悬停完整时间。 */
export function formatAbsolute(seconds) {
    if (!Number.isFinite(seconds) || seconds <= 0) return "—";
    return new Date(seconds * 1000).toLocaleString("zh-CN", { hour12: false });
}

/** 千分位数字；空值给「—」。 */
export function formatNumber(value) {
    return Number.isFinite(value) ? value.toLocaleString("zh-CN") : "—";
}

/**
 * 就绪时长：startTime 是核心加载完成时刻，不是进程启动时刻。
 * 文案只说「已就绪」，clock 回拨时压到 0。
 */
export function formatDuration(startTime, nowMs) {
    if (!Number.isFinite(startTime) || startTime <= 0) return "—";
    const seconds = Math.max(0, Math.floor((nowMs - startTime * 1000) / 1000));
    if (seconds < 60) return "刚刚就绪";
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) return `已就绪 ${minutes} 分`;
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return `已就绪 ${hours} 小时 ${minutes % 60} 分`;
    return `已就绪 ${Math.floor(hours / 24)} 天 ${hours % 24} 小时`;
}

/** 状态与就绪时长格子里的大号时长：不带「已就绪」前缀。 */
export function formatBareDuration(startTime, nowMs) {
    const text = formatDuration(startTime, nowMs);
    return text === "刚刚就绪" ? "刚刚" : text.replace(/^已就绪 /, "");
}

/** 显示过期：最近一次有效快照的 collectedAt 距今超过 60 秒。 */
export function isDisplayStale(collectedAt, nowMs) {
    return Number.isFinite(collectedAt) && collectedAt > 0 ? nowMs - collectedAt * 1000 > DISPLAY_STALE_MS : false;
}

/** 接收判定：推送到达时刻比采集时刻晚超过 30 秒，当作坏数据丢掉。 */
export function isReceiveTooLate(receivedAt, collectedAt) {
    return Number.isFinite(receivedAt) && Number.isFinite(collectedAt) && receivedAt - collectedAt > RECEIVE_TOO_LATE_MS / 1000;
}

/** 解析快照 v2 的 service.probe；v1 或缺失一律给 null（按未知展示）。 */
const parseProbe = (value) => {
    if (!value || typeof value !== "object") return null;
    if (!PROBE_LEVELS.has(value.level)) return null;
    const checkedAt = intOrNull(value.checkedAt); // 判定时刻。
    return checkedAt === null ? null : { level: value.level, checkedAt };
};

/** 平台状态只认四种；未识别的映射为 unknown，不自造新值。 */
const parsePlatformStatus = (value) =>
    value === "running" || value === "error" || value === "stopped" || value === "unknown" ? value : value == null ? null : "unknown";

/** 归一化版本段：字段缺失给 null，不用空串冒充。 */
const parseVersions = (value) => {
    if (!value || typeof value !== "object") return null;
    return { astrbot: textOrNull(value.astrbot), webui: textOrNull(value.webui), code: textOrNull(value.code) };
};

/** 归一化平台清单；整段 null 与空数组保持不同语义。 */
const parsePlatforms = (value) => {
    if (!value || typeof value !== "object") return null;
    const summary = value.summary && typeof value.summary === "object"
        ? { total: intOrNull(value.summary.total), running: intOrNull(value.summary.running), error: intOrNull(value.summary.error) }
        : null;
    const items = Array.isArray(value.items)
        ? value.items.map((item) => {
              const lastError = item && item.lastError && typeof item.lastError === "object"
                  ? { message: textOrNull(item.lastError.message) ?? "", timestamp: intOrNull(item.lastError.timestamp) }
                  : null;
              return {
                  id: typeof item?.id === "string" ? item.id : null,
                  name: textOrNull(item?.displayName) ?? textOrNull(item?.type) ?? "未命名平台",
                  status: parsePlatformStatus(item?.status),
                  startedAt: intOrNull(item?.startedAt),
                  errorCount: intOrNull(item?.errorCount),
                  lastError,
              };
          })
        : null;
    return { summary, items };
};

/** 归一化资源段。 */
const parseResources = (value) => {
    if (!value || typeof value !== "object") return null;
    const memory = value.memory && typeof value.memory === "object"
        ? { processMb: finiteOrNull(value.memory.processMb), systemMb: finiteOrNull(value.memory.systemMb) }
        : null;
    return { cpuPercent: finiteOrNull(value.cpuPercent), memory, threadCount: intOrNull(value.threadCount) };
};

/** 归一化消息段：series 只保留最近 24 个有效点并按时间正序。 */
const parseMessages = (value) => {
    if (!value || typeof value !== "object") return null;
    const series = Array.isArray(value.series)
        ? value.series
              .map((point) => ({ ts: intOrNull(point?.ts), count: intOrNull(point?.count) }))
              .filter((point) => point.ts !== null && point.count !== null)
              .sort((left, right) => left.ts - right.ts)
              .slice(-24)
        : null;
    return { total: intOrNull(value.total), series };
};

/** 归一化日志段：只保留契约允许的级别，正文截断到 500 字。 */
const parseLogs = (value) => {
    if (!value || typeof value !== "object") return null;
    const tail = Array.isArray(value.tail)
        ? value.tail
              .filter((item) => item && typeof item === "object")
              .map((item) => ({ ts: intOrNull(item.ts), level: typeof item.level === "string" ? item.level.toUpperCase() : null, text: textOrNull(item.text) }))
              .filter((item) => item.ts !== null && item.text !== null && ["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"].includes(item.level))
              .slice(-200)
        : null;
    return { tail };
};

/**
 * 自解析快照。schemaVersion 1 视为没有 probe（未知），2 按 probe.level；
 * 其它版本整份按无效处理，由调用方按未知展示并记一次告警。
 */
export function parseSnapshot(raw, onWarn = () => {}) {
    let value = raw;
    if (typeof value === "string") {
        try {
            value = JSON.parse(value);
        } catch {
            onWarn("快照正文不是合法 JSON");
            return null;
        }
    }
    if (!value || typeof value !== "object" || Array.isArray(value)) {
        onWarn("快照不是对象");
        return null;
    }
    const version = value.schemaVersion;
    if (version !== 1 && version !== 2) {
        onWarn(`未识别的快照版本：${String(version)}`);
        return null;
    }
    const collectedAt = intOrNull(value.collectedAt);
    if (collectedAt === null) {
        onWarn("快照缺少采集时刻，无法判定新鲜度");
        return null; // 契约要求 collectedAt 必填；缺了就不许进入缓存。
    }
    const instance = value.instance && typeof value.instance === "object" ? { astrbotVersion: textOrNull(value.instance.astrbotVersion) } : null;
    const service = value.service && typeof value.service === "object"
        ? {
              probe: version >= 2 ? parseProbe(value.service.probe) : null,
              startTime: intOrNull(value.service.startTime),
              versions: parseVersions(value.service.versions),
          }
        : { probe: null, startTime: null, versions: null };
    return {
        schemaVersion: version,
        collectedAt,
        instance,
        service,
        platforms: parsePlatforms(value.platforms),
        resources: parseResources(value.resources),
        messages: parseMessages(value.messages),
        logs: parseLogs(value.logs),
    };
}

/** 固定样例：浏览器预览或宿主桥缺席时驱动六类格子渲染，真实数据一到即可替换。 */
export function sampleSnapshot(nowMs) {
    const now = Math.floor(nowMs / 1000);
    return {
        schemaVersion: 2,
        collectedAt: now - 3,
        service: { probe: { level: "ok", checkedAt: now - 3 }, startTime: now - 3 * 3600 - 25 * 60 },
        platforms: {
            summary: { total: 4, running: 3, error: 1 },
            items: [
                { id: "aiocqhttp", name: "QQ 主号", status: "running", startedAt: now - 86_400, errorCount: 0, lastError: null },
                { id: "telegram", name: "Telegram", status: "error", startedAt: now - 7_200, errorCount: 7, lastError: { message: "连接被对端重置：Connection reset by peer", timestamp: now - 600 } },
                { id: "discord", name: "Discord", status: "running", startedAt: now - 1_800, errorCount: 0, lastError: null },
                { id: "webchat", name: "WebChat", status: "stopped", startedAt: null, errorCount: 0, lastError: null },
            ],
        },
        resources: { cpuPercent: 18.4, memory: { processMb: 412.6, systemMb: 15_320.2 }, threadCount: 62 },
        messages: {
            total: 1284,
            series: Array.from({ length: 24 }, (_, index) => ({ ts: now - (23 - index) * 3600, count: Math.round(20 + 40 * Math.abs(Math.sin(index / 2.4))) })),
        },
        logs: {
            tail: [
                { ts: now - 300, level: "INFO", text: "心跳正常" },
                { ts: now - 240, level: "WARNING", text: "Telegram 平台消息发送超时：retry scheduled" },
                { ts: now - 120, level: "ERROR", text: "Traceback (most recent call last): ConnectionResetError: [WinError 10054] 远程主机强迫关闭了一个现有的连接。" },
            ],
        },
    };
}

/** 状态类型：四档结论与就绪时长；过期只把在线状态压成未知灰。 */
export function statusView(snapshot, nowMs) {
    const probe = snapshot?.service?.probe ?? null; // v1 或缺失时按未知。
    const level = probe && PROBE_LEVELS.has(probe.level) ? probe.level : "unknown";
    const view = LEVEL_VIEW[level];
    const stale = isDisplayStale(snapshot?.collectedAt, nowMs);
    const startTime = snapshot?.service?.startTime ?? null;
    return {
        level,
        label: view.label,
        levelClass: stale ? "unknown" : view.className, // 过期只把在线状态压成未知灰，其余内容保持。
        stale,
        empty: !snapshot,
        readyText: level === "ok" ? formatDuration(startTime, nowMs) : "—",
        dotTitle: probe ? `判定于 ${formatAbsolute(probe.checkedAt)} · probe.level=${level}` : "暂无服务判定：没有收到带 probe 的快照",
        readyTitle: startTime ? `就绪于 ${formatAbsolute(startTime)}` : "暂无就绪时刻",
    };
}

/** 就绪时长类型：一行大号时长；过期沿用最后一次快照。 */
export function uptimeView(snapshot, nowMs) {
    const startTime = snapshot?.service?.startTime ?? null;
    return {
        empty: !snapshot,
        text: startTime ? formatBareDuration(startTime, nowMs) : "—",
        title: startTime ? `就绪于 ${formatAbsolute(startTime)}` : "暂无就绪时刻",
    };
}

/** 平台连接：汇总行、逐平台状态与错误次数；整段缺失与空清单分开。 */
export function platformsView(snapshot, nowMs) {
    const platforms = snapshot?.platforms ?? null;
    if (!snapshot) return { empty: true, summary: "平台清单暂不可用", rows: [], note: "暂无数据" };
    if (!platforms) return { empty: false, summary: "平台清单暂不可用", rows: [], note: "平台数据未上报" };
    const summary = platforms.summary;
    const summaryText =
        summary && summary.running !== null && summary.total !== null ? `平台 ${formatNumber(summary.running)} / ${formatNumber(summary.total)} 在线` : "平台清单暂不可用";
    const items = platforms.items;
    const rows = (items ?? []).map((item) => {
        const status = item.status ?? "unknown";
        const statusLabel = { running: "运行中", error: "错误", stopped: "已停止", unknown: "未知" }[status] ?? "未知";
        const uptime = status === "running" && item.startedAt ? formatBareDuration(item.startedAt, nowMs) : "—";
        const error = item.errorCount ? `错误 ×${formatNumber(item.errorCount)}` : "";
        const title = item.lastError
            ? `${item.lastError.message}（${formatAbsolute(item.lastError.timestamp)}）`
            : `${item.name} · ${statusLabel}${uptime !== "—" ? ` · 已运行 ${uptime}` : ""}`;
        return { id: item.id, name: item.name, status, statusLabel, uptime, error, title, hasError: status === "error" };
    });
    return {
        empty: false,
        summary: summaryText,
        rows,
        note: items === null ? "平台数据未上报" : items.length === 0 ? "暂无平台" : "",
    };
}

/** 资源占用：CPU、进程内存、线程数；空字段显示「—」而不是 0。 */
export function resourcesView(snapshot, nowMs) {
    const resources = snapshot?.resources ?? null;
    if (!snapshot) return { empty: true, cpuText: "—", cpuWidth: 0, memoryText: "—", memoryWidth: 0, threadsText: null };
    if (!resources) return { empty: false, cpuText: "—", cpuWidth: 0, memoryText: "—", memoryWidth: 0, threadsText: null };
    const cpu = resources.cpuPercent;
    const processMb = resources.memory?.processMb ?? null;
    const systemMb = resources.memory?.systemMb ?? null;
    const memoryWidth = processMb === null ? 0 : systemMb && systemMb > 0 ? Math.min(100, (processMb / systemMb) * 100) : Math.min(100, (processMb / 2048) * 100);
    return {
        empty: false,
        cpuText: cpu === null ? "—" : `${Math.round(cpu)}%`,
        cpuWidth: cpu === null ? 0 : Math.min(100, Math.max(0, cpu)),
        memoryText: processMb === null ? "—" : `${formatNumber(Math.round(processMb))} MB`,
        memoryWidth,
        threadsText: resources.threadCount === null ? null : `线程 ${formatNumber(resources.threadCount)}`,
    };
}

/** 消息量：今日合计与 24 点柱状；缺失小时留空槽，最近数据靠「现在」一侧。 */
export function messagesView(snapshot, nowMs) {
    const messages = snapshot?.messages ?? null;
    if (!snapshot) return { empty: true, totalText: "暂无数据", bars: [], peakText: "", emptyChart: true };
    if (!messages) return { empty: false, totalText: "消息数据未上报", bars: [], peakText: "", emptyChart: true };
    const series = messages.series ?? [];
    const currentHour = Math.floor(nowMs / 1000 / 3600); // 槽位对齐当前小时，最后一个槽是「现在」。
    const slots = new Array(24).fill(null); // 固定 24 个小时槽位，缺失小时留空。
    for (const point of series) {
        const offset = currentHour - Math.floor(point.ts / 3600);
        if (offset < 0 || offset > 23) continue;
        slots[23 - offset] = point;
    }
    const max = slots.reduce((value, point) => (point ? Math.max(value, point.count) : value), 0);
    const bars = slots.map((point) =>
        point === null
            ? { empty: true, ts: null, count: null, height: 0, title: "" }
            : { empty: false, ts: point.ts, count: point.count, height: max > 0 ? Math.max(4, Math.round((point.count / max) * 100)) : 4, title: `${formatClock(point.ts)} · ${formatNumber(point.count)} 条` },
    );
    const peak = slots.reduce((best, point) => (point && point.count > (best?.count ?? -1) ? point : best), null);
    return {
        empty: false,
        totalText: messages.total === null ? "消息数据未上报" : `今日 ${formatNumber(messages.total)}`,
        bars,
        peakText: peak ? `峰值 ${formatNumber(peak.count)}（${formatClock(peak.ts)}）` : "",
        emptyChart: series.length === 0,
        chartHint: series.length === 0 ? "逐小时趋势未上报" : "", // 趋势缺失时给说明，格子不留一整块空白。
    };
}

/** 运行日志：只取异常级别，按时间倒序排成时间轴节点。 */
export function logsView(snapshot, nowMs) {
    const tail = snapshot?.logs?.tail ?? null;
    if (!snapshot) return { empty: true, nodes: [], updatedText: "暂无数据" };
    if (!tail) return { empty: false, nodes: [], updatedText: "日志数据未上报" };
    const nodes = tail
        .filter((item) => item.level === "ERROR" || item.level === "CRITICAL" || item.level === "WARNING")
        .sort((left, right) => right.ts - left.ts)
        .map((item) => ({
            ts: item.ts,
            level: item.level === "WARNING" ? "WARNING" : "ERROR",
            time: formatClock(item.ts),
            text: item.text,
            levelClass: item.level === "WARNING" ? "warning" : "error",
        }));
    const collectedAt = snapshot?.collectedAt;
    return {
        empty: false,
        nodes,
        updatedText: collectedAt ? `${formatClock(collectedAt)} 更新 · 间隔 ${SAMPLE_INTERVAL_SEC} 秒` : "暂无更新时间",
    };
}

/** 一行状态摘要，供菜单复制与测试使用。 */
export function summaryText(snapshot, nowMs) {
    const status = statusView(snapshot, nowMs);
    const uptime = uptimeView(snapshot, nowMs);
    const collected = snapshot?.collectedAt ? ` · 更新于 ${formatAbsolute(snapshot.collectedAt)}` : "";
    return `AstrBot ${status.label}${uptime.text !== "—" ? ` · ${uptime.text}` : ""}${collected}`;
}

/**
 * 右键菜单分组：导航、只读动作、写操作。
 * 写操作只在平台连接格出现；没有错误平台时整组隐藏。
 */
export function buildMenuItems({ tileType, snapshot, busy = false, nowMs = Date.now(), onOpenConsole = () => {}, onRefresh = () => {}, onCopy = () => {}, onTogglePlatform = () => {} }) {
    const items = [
        { id: "open-console", label: "打开 AstrBot 控制台", separatorBefore: true, onSelect: onOpenConsole }, // 与外壳「折叠」等通用项分组。
        { id: "refresh", label: "刷新一次", disabled: busy, onSelect: onRefresh },
        { id: "copy-summary", label: "复制状态摘要", onSelect: onCopy },
    ];
    if (tileType !== "platforms") return items;
    const view = platformsView(snapshot, nowMs);
    const errors = view.rows.filter((row) => row.hasError && row.id); // 只在可启停的出错平台上提供入口。
    errors.forEach((row, index) => {
        const enabled = row.status !== "running"; // 出错或已停止的平台按「启动」处理。
        items.push({
            id: `toggle-platform:${row.id ?? index}`,
            label: `${enabled ? "启动" : "停止"} ${row.name}`,
            disabled: busy,
            separatorBefore: index === 0,
            onSelect: () => onTogglePlatform(row),
        });
    });
    return items;
}

/** 预览或测试里没有宿主桥时使用的固定样例。 */


/**
 * 设置页版本视图：从主动拉取到的快照里读版本。
 * 过期或字段缺失一律「—」并给原因；不消费桌面格子的缓冲数据。
 */
export function versionInfo(snapshot, nowMs) {
    const stale = Boolean(snapshot) && isDisplayStale(snapshot.collectedAt, nowMs);
    const versions = snapshot?.service?.versions && typeof snapshot.service.versions === "object" ? snapshot.service.versions : null;
    const pick = (value) => {
        if (stale) return { value: "—", reason: "数据过期" };
        const text = typeof value === "string" && value.trim() ? value.trim() : "";
        return text ? { value: text, reason: "" } : { value: "—", reason: "字段未上报" };
    };
    return {
        stale,
        collectedAt: snapshot?.collectedAt ?? null,
        astrbot: pick(snapshot?.instance?.astrbotVersion ?? versions?.astrbot),
        webui: pick(versions?.webui),
        code: pick(versions?.code),
    };
}
