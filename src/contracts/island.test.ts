import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { ISLAND_PLUGIN_MESSAGE_LIMITS, parseIslandPluginMessage, parseIslandMessages, parseIslandSnapshot, parseIslandStateRequest, parseIslandDragResult, parseIslandDropFact } from "./island.ts";

const instance = {
    instanceId: "island.plugin.clock",
    componentId: "plugin.clock",
    monitorId: "",
    projectionMonitorId: null,
    projectionBounds: null,
    bounds: { left: 0, top: 0, width: 0, height: 0 },
    stateVersion: 1,
    state: {},
}; // 后端合成实例形状。
const registration = {
    instanceId: instance.instanceId,
    componentId: instance.componentId,
    entry: "plugin:slot",
    authorizedCapabilities: ["read-host-time"],
    status: "ready",
    error: null,
}; // 不进入桌面注册集合。
const snapshot = {
    instances: [instance],
    runtime: {
        revision: 1,
        manifests: [
            {
                id: "plugin.clock",
                name: "时钟",
                description: "岛卡",
                entry: "plugin:slot",
                script: "clock/main.js",
                stylesheet: "",
                requiredCapabilities: ["read-host-time"],
                removable: true,
                island: true,
                persistenceVersion: 1,
            },
        ],
        instances: [registration],
        failures: [],
    },
};

test("拖动命令只接受严格命中事实与新偏移，缺失偏移不回退到旧值", () => {
    assert.deepEqual(parseIslandDragResult({ pointerInside: true, offset: 12.5 }), { pointerInside: true, offset: 12.5 });
    assert.deepEqual(parseIslandDragResult({ pointerInside: false, offset: null }), { pointerInside: false, offset: null });
    for (const value of [
        undefined,
        null,
        false,
        true,
        [],
        {},
        { pointerInside: true },
        { pointer_inside: true },
        { pointerInside: 1, offset: null },
        { pointerInside: "false", offset: null },
        { pointerInside: null, offset: null },
        { pointerInside: true, offset: "1" },
        { pointerInside: true, offset: Number.NaN },
        { pointerInside: true, offset: Number.POSITIVE_INFINITY },
        { pointerInside: true, offset: 1, other: false },
    ])
        assert.throws(() => parseIslandDragResult(value));
});

test("投放事实带类型并严格解析：未知字段、未知 kind 与非布尔 active 都拒绝", () => {
    assert.deepEqual(parseIslandDropFact({ active: true, kind: "collect" }), { active: true, kind: "collect" });
    assert.deepEqual(parseIslandDropFact({ active: false, kind: "reject" }), { active: false, kind: "reject" }); // 离开/放下的回落事实。
    for (const value of [
        undefined,
        null,
        true,
        false,
        [],
        {},
        { active: true },
        { kind: "collect" },
        { active: true, kind: "music" }, // 音乐投放未实现，未知 kind 一律拒绝。
        { active: "true", kind: "collect" },
        { active: 1, kind: "reject" },
        { active: null, kind: "reject" },
        { active: true, kind: "COLLECT" },
        { active: true, kind: "collect", extra: 1 },
    ])
        assert.throws(() => parseIslandDropFact(value));
    const contract = readFileSync(new URL("./island.ts", import.meta.url), "utf8");
    assert.match(contract, /kind: "collect" \| "reject"/); // 事实类型只有收集箱与不可接收。
    assert.doesNotMatch(contract, /from "\.\.\/features\//); // 契约不得反向依赖功能目录。
});

test("岛快照复用清单与注册契约，保留零布局实例及顺序", () => {
    const parsed = parseIslandSnapshot(snapshot);
    assert.deepEqual(parsed.instances, [instance]);
    assert.equal(parsed.runtime.manifests[0].island, true);
    assert.equal(parsed.runtime.manifests[0].description, "岛卡");
    assert.equal(parsed.runtime.manifests[0].script, "clock/main.js");
    for (const patch of [
        { instanceId: "desktop.clock" },
        { monitorId: "main" },
        { bounds: { left: 0, top: 0, width: 80, height: 48 } },
        { componentId: "plugin.other" },
        { stateVersion: 2 },
    ])
        assert.throws(() => parseIslandSnapshot({ ...snapshot, instances: [{ ...instance, ...patch }] }));
    assert.throws(() => parseIslandSnapshot({ ...snapshot, instances: [instance, instance] }));
    assert.throws(() => parseIslandSnapshot({ ...snapshot, runtime: { ...snapshot.runtime, instances: [] } }));
    assert.throws(() =>
        parseIslandSnapshot({ ...snapshot, runtime: { ...snapshot.runtime, manifests: [{ ...snapshot.runtime.manifests[0], island: false }] } }),
    );
    assert.deepEqual(parseIslandSnapshot({ instances: [], runtime: { revision: 0, manifests: [], instances: [], failures: [] } }).instances, []);
});

const request = {
    state: "collapsed",
    windowBox: { left: -100, top: 40, width: 200, height: 44 },
    viewport: { left: -112, top: 28, width: 224, height: 68 },
    cards: [{ rect: { left: 0, top: 0, width: 200, height: 44 }, radius: 22 }],
}; // 合法常态屏幕 DIP 与固定视口。
test("三态请求与原生几何边界一致，拒绝非有限值、越界和非法数量", () => {
    for (const state of ["collapsed", "hover", "expanded"]) assert.deepEqual(parseIslandStateRequest({ ...request, state }), { ...request, state });
    for (const patch of [
        { state: "other" },
        { cards: [] },
        { windowBox: { ...request.windowBox, left: Infinity } },
        { windowBox: { ...request.windowBox, width: 0 } },
        { windowBox: { ...request.windowBox, top: 1_000_001 } },
        { windowBox: { ...request.windowBox, left: -120 } },
        { viewport: { ...request.viewport, width: 0 } },
        { viewport: { ...request.viewport, width: 20_000 } },
        { viewport: { ...request.viewport, top: 100 } },
        { cards: [{ ...request.cards[0], radius: 23 }] },
        { cards: [{ ...request.cards[0], radius: NaN }] },
        { cards: [{ rect: { ...request.cards[0].rect, left: 1 }, radius: 22 }] },
        { unknown: true },
    ])
        assert.throws(() => parseIslandStateRequest({ ...request, ...patch }));
    assert.equal(parseIslandStateRequest({ ...request, state: "expanded", cards: [request.cards[0], request.cards[0]] }).cards.length, 2);
    assert.throws(() => parseIslandStateRequest({ ...request, state: "expanded", cards: Array(129).fill(request.cards[0]) }));
});

/** 28 × 28 圆形锚点区域，位置即窗口局部坐标。 */
const anchorRegion = (left: number, top: number) => ({ rect: { left, top, width: 28, height: 28 }, radius: 14 });
const anchorRow = [0, 1, 2].map((index) => anchorRegion(8 + index * 40, 8)); // 三枚并排，间距 12。
test("常态必须恰好一个胶囊区域，锚点行只由常态提交并按圆形与窗口盒校验", () => {
    // 常态只提交一张胶囊卡片：多张会把原生拖动中心与窗口夹紧算到错误的区域上。
    assert.equal(parseIslandStateRequest(request).cards.length, 1);
    assert.equal(parseIslandStateRequest(request).anchors, undefined); // 未提交锚点时不补默认值，过渡帧形状不变。
    for (const count of [2, 3, 4]) {
        const cards = Array.from({ length: count }, (_, index) => ({ rect: { left: index * 40, top: 0, width: 40, height: 44 }, radius: 20 }));
        assert.throws(() => parseIslandStateRequest({ ...request, state: "collapsed", cards }), /常态必须恰好一个胶囊区域/);
    }
    // hover 与展开仍是多区域：内容卡与展开卡片语义不变。
    const hover = {
        state: "hover",
        windowBox: { left: -100, top: 28, width: 200, height: 68 },
        viewport: { left: -112, top: 28, width: 224, height: 68 },
        cards: [{ rect: { left: 0, top: 36, width: 200, height: 32 }, radius: 16 }],
    }; // hover 的内容卡；悬停锚点列表由渲染层绘制，不提交几何。
    assert.equal(parseIslandStateRequest(hover).cards.length, 1);
    assert.equal(parseIslandStateRequest({ ...request, state: "expanded", cards: [request.cards[0], request.cards[0]] }).cards.length, 2);
    // 常态锚点行：3 枚并排 + 1 枚「＋N」折叠圆是上限，第 5 枚拒绝。
    const collapsedAnchors = { ...request, anchors: anchorRow };
    assert.deepEqual(parseIslandStateRequest(collapsedAnchors).anchors, anchorRow);
    assert.equal(parseIslandStateRequest({ ...collapsedAnchors, anchors: [...anchorRow, anchorRegion(128, 8)] }).anchors?.length, 4);
    for (const patch of [
        { anchors: [...anchorRow, anchorRegion(128, 8), anchorRegion(168, 8)] },
        { anchors: [{ rect: { left: 180, top: 8, width: 28, height: 28 }, radius: 14 }] },
        { anchors: [{ rect: { left: 8, top: 32, width: 28, height: 28 }, radius: 14 }] },
        { anchors: [{ rect: { left: 8, top: 8, width: 28, height: 20 }, radius: 14 }] },
        { anchors: [{ rect: { left: 8, top: 8, width: 28, height: 28 }, radius: 12 }] },
        { anchors: [{ rect: { left: 8, top: 8, width: 28, height: 28 }, radius: 14, extra: 1 }] },
        { anchors: [{ rect: { left: 8, top: 8, width: 28, height: 28 } }] },
    ])
        assert.throws(() => parseIslandStateRequest({ ...collapsedAnchors, ...patch }));
    // 锚点行只由常态提交：悬停与展开携带锚点一律拒绝，避免契约与渲染层实测不一致。
    for (const state of ["hover", "expanded"]) {
        assert.throws(() => parseIslandStateRequest({ ...request, state, anchors: anchorRow }), /锚点行只由常态提交/);
        assert.equal(parseIslandStateRequest({ ...request, state }).anchors, undefined);
    }
});

test("消息契约拒绝未知字段、重复身份与空正文", () => {
    const valid = { id: 1, type: "warning", content: "正文", source: "来源", loading: false, receivedAtMs: 1 };
    assert.deepEqual(parseIslandMessages([valid]), [valid]);
    assert.throws(() => parseIslandMessages([{ ...valid, extra: 1 }]), /岛消息字段无效/);
    assert.throws(() => parseIslandMessages([valid, valid]), /岛消息身份无效/);
    assert.throws(() => parseIslandMessages([{ ...valid, content: "  " }]), /岛消息正文或来源无效/);
    assert.throws(() => parseIslandMessages([{ ...valid, type: "unknown" }]), /岛消息类型无效/);
    assert.throws(() => parseIslandMessages("not-an-array"), /岛消息集合无效/);
});

test("插件消息载荷严格校验：来源、控制字符与长度", () => {
    assert.deepEqual(parseIslandPluginMessage({ source: "plugin.demo", key: "pending:p1", kind: "waiting", text: "待批准\n重构", unixMillis: 1000 }), {
        source: "plugin.demo",
        key: "pending:p1",
        kind: "waiting",
        text: "待批准 重构", // 控制字符与换行折成单个空格。
        unixMillis: 1000,
    });
    for (const invalid of [
        { key: "k", kind: "info", text: "x", unixMillis: 1 }, // 缺来源。
        { source: "", key: "k", kind: "info", text: "x", unixMillis: 1 },
        { source: "plugin.demo", key: "", kind: "info", text: "x", unixMillis: 1 },
        { source: "plugin.demo", key: "\u0000", kind: "info", text: "x", unixMillis: 1 },
        { source: "plugin.demo", key: "k", kind: "unknown", text: "x", unixMillis: 1 },
        { source: "plugin.demo", key: "k", kind: "info", text: " \n\u0007 ", unixMillis: 1 }, // 剥完控制字符为空。
        { source: "plugin.demo", key: "k", kind: "info", text: "x", unixMillis: -1 },
        { source: "plugin.demo", key: "k", kind: "info", text: "x" },
        { source: "plugin.demo", key: "k", kind: "info", text: "x", unixMillis: 1, extra: true },
        null,
    ])
        assert.throws(() => parseIslandPluginMessage(invalid));
    // 上限以 Unicode 字符计，emoji 不被代理对长度误判；超限拒收而不是截断。
    const emoji = "😀".repeat(ISLAND_PLUGIN_MESSAGE_LIMITS.text);
    assert.equal(parseIslandPluginMessage({ source: "plugin.demo", key: "k", kind: "info", text: emoji, unixMillis: 1 }).text, emoji);
    assert.throws(() =>
        parseIslandPluginMessage({ source: "plugin.demo", key: "k", kind: "info", text: `${emoji}😀`, unixMillis: 1 }),
    );
    assert.throws(() => parseIslandPluginMessage({ source: "plugin.demo", key: "k".repeat(ISLAND_PLUGIN_MESSAGE_LIMITS.key + 1), kind: "info", text: "x", unixMillis: 1 }));
});

test("插件消息可选 uri：带 uri 的条目可导航，缺省保持只读", () => {
    const withUri = parseIslandPluginMessage({ source: "plugin.dsh-status", key: "p1", kind: "waiting", text: "待批准", unixMillis: 1, uri: "dsh://open" });
    assert.equal(withUri.uri, "dsh://open");
    const without = parseIslandPluginMessage({ source: "plugin.dsh-status", key: "p2", kind: "info", text: "普通提醒", unixMillis: 1 });
    assert.equal(without.uri, undefined);
    for (const bad of ["", "   ", 1, "x".repeat(513), "file:///C:/secret", "http://example.com", "dsh:/\u0085bad"])
        assert.throws(() => parseIslandPluginMessage({ source: "plugin.dsh-status", key: "p3", kind: "info", text: "x", unixMillis: 1, uri: bad }));
});
