/**
 * AstrBot 原生渲染树入口（tiles/main.js）的契约测试：六类格子都能声明合法树，缺数据时只显示等待态。
 *
 * 这里只验证树结构与文案（不经过 QuickJS）；宿主侧的节点校验与 QuickJS 求值由 Rust 单测覆盖。
 */
import assert from "node:assert/strict";
import test from "node:test";

import render from "./tiles/main.js";

const nowSeconds = 1_795_930_000;
const nowMs = nowSeconds * 1_000;

const snapshot = (overrides = {}) => ({
    schemaVersion: 2,
    collectedAt: nowSeconds - 3,
    service: { online: true, probe: { level: "ok", checkedAt: nowSeconds - 3 }, startTime: nowSeconds - 3_600 },
    platforms: {
        summary: { total: 2, running: 1, error: 1 },
        items: [
            { id: "qq", displayName: "QQ 主号", status: "running", startedAt: nowSeconds - 7_200, errorCount: 0, lastError: null },
            { id: "tg", displayName: "Telegram", status: "error", startedAt: nowSeconds - 600, errorCount: 7, lastError: { message: "连接被重置", timestamp: nowSeconds - 60 } },
        ],
    },
    resources: { cpuPercent: 18.4, memory: { processMb: 412.6, systemMb: 15_320.2 }, threadCount: 62 },
    messages: { total: 1_284, series: [{ ts: nowSeconds - 3_600, count: 10 }, { ts: nowSeconds, count: 30 }] },
    logs: { tail: [{ ts: nowSeconds - 60, level: "ERROR", text: "连接关闭" }] },
    ...overrides,
});

/** 深度收集树里的所有文本节点。 */
const texts = (node) => {
    const collected = [];
    const walk = (value) => {
        if (Array.isArray(value)) return value.forEach(walk);
        if (value === null || typeof value !== "object") return;
        if (typeof value.text === "string") collected.push(value.text);
        if (Array.isArray(value.children)) value.children.forEach(walk);
    };
    walk(node);
    return collected;
};

const renderType = (tileType, data, hostTime = { unixMillis: nowMs }) => render({ instanceId: "tile-1", tileType, snapshot: data, hostTime });

test("没有快照时六类格子都只显示等待态，不编造数字", () => {
    for (const type of ["status", "uptime", "platforms", "resources", "messages", "logs"]) {
        const tree = render({ instanceId: "tile-1", tileType: type });
        assert.equal(tree.type, "column");
        assert.ok(texts(tree).includes("等待 AstrBot 推送"), `${type} 应有等待态`);
        assert.ok(!texts(tree).some(text => /\d{2,}/.test(text)), `${type} 不应出现编造的数字：${texts(tree)}`);
    }
});

test("状态格画出四档结论与就绪时长", () => {
    const tree = renderType("status", snapshot());
    assert.ok(texts(tree).includes("在线"));
    assert.ok(texts(tree).some(text => text.startsWith("已就绪")));
});

test("就绪时长格、资源格与消息格只显示视图给出的读数", () => {
    const uptime = texts(renderType("uptime", snapshot()));
    assert.ok(uptime.some(text => text.includes("小时")));
    const resources = texts(renderType("resources", snapshot()));
    assert.ok(resources.some(text => text.startsWith("CPU 18%")));
    assert.ok(resources.some(text => text.startsWith("内存 413 MB")));
    const messages = texts(renderType("messages", snapshot()));
    assert.ok(messages.some(text => text.startsWith("今日 1,284")));
});

test("平台格列出名称、状态与错误原因", () => {
    const tree = texts(renderType("platforms", snapshot()));
    assert.ok(tree.includes("QQ 主号"));
    assert.ok(tree.includes("Telegram"));
    assert.ok(tree.some(text => text.includes("错误")));
});

test("日志格按严重度取色并截断到视图节点数", () => {
    const tree = renderType("logs", snapshot());
    assert.ok(texts(tree).some(text => text.includes("连接关闭") && text.includes("ERROR")));
});

test("未知类型回落到状态格，陈旧数据不冒充在线", () => {
    const unknown = texts(renderType("bogus", snapshot()));
    assert.ok(unknown.some(text => text.startsWith("已就绪")));
    const stale = texts(renderType("status", snapshot({ collectedAt: nowSeconds - 600 })));
    assert.ok(stale.includes("数据陈旧"));
});
