import assert from "node:assert/strict";
import test from "node:test";

import { parseComponentCapabilityResult, parseComponentHostEvent, parseComponentInstanceSnapshot, parseComponentRuntimeSnapshot } from "./component.ts";

// 验证官方清单、授权能力和实例隔离状态通过公开运行时快照。
test("parses the official component runtime snapshot", () => {
    const snapshot = parseComponentRuntimeSnapshot({
        revision: 2,
        manifests: [
            {
                id: "official.local-clock",
                name: "本地时间",
                entry: "official:local-clock",
                script: "",
                requiredCapabilities: ["read-host-time"],
                persistenceVersion: 1,
            },
        ],
        instances: [
            {
                instanceId: "official.local-clock.default",
                componentId: "official.local-clock",
                entry: "official:local-clock",
                authorizedCapabilities: ["read-host-time"],
                status: "ready",
                error: null,
            },
            {
                instanceId: "missing",
                componentId: "official.missing",
                entry: null,
                authorizedCapabilities: [],
                status: "failed",
                error: "组件清单不存在",
            },
        ],
        failures: [],
    });

    assert.equal(snapshot.manifests[0].entry, "official:local-clock");
    assert.equal(snapshot.manifests[0].creatable, false);
    assert.equal(snapshot.manifests[0].removable, false);
    assert.equal(snapshot.manifests[0].maxTiles, 0);
    assert.equal(snapshot.instances[0].authorizedCapabilities[0], "read-host-time");
    assert.equal(snapshot.instances[1].status, "failed");
});

// 清单未声明创建与移除时按不可用处理，非法声明仍拒绝。
test("组件清单的创建与移除声明缺失按不可用处理", () => {
    const manifest = { id: "official.collect-box", name: "收集箱", entry: "official:collect-box", script: "", requiredCapabilities: [], persistenceVersion: 1 }; // 未声明创建与移除的清单。
    const parse = (overrides: Record<string, unknown>) =>
        parseComponentRuntimeSnapshot({ revision: 1, manifests: [{ ...manifest, ...overrides }], instances: [], failures: [] }).manifests[0];
    assert.deepEqual([parse({}).creatable, parse({}).removable], [false, false]);
    assert.deepEqual([parse({ creatable: true, removable: false }).creatable, parse({ creatable: true, removable: false }).removable], [true, false]);
    for (const invalid of [null, "true", 1]) assert.throws(() => parse({ creatable: invalid }));
    assert.equal(parse({}).maxTiles, 0);
    assert.equal(parse({ maxTiles: 0 }).maxTiles, 0);
    assert.equal(parse({ maxTiles: 3 }).maxTiles, 3);
    for (const invalid of [null, -1, 1.5, "2"]) assert.throws(() => parse({ maxTiles: invalid }));
    assert.equal(parse({ script: "演示插件/dist/main.js" }).script, "演示插件/dist/main.js");
    for (const invalid of [undefined, null, 1]) assert.throws(() => parse({ script: invalid }));
});

// 格子类型按清单顺序保留，键重复或字段为空时拒绝整份快照。
test("组件清单的格子类型字段按序保留并拒绝重复键", () => {
    const manifest = { id: "plugin.multi", name: "多类型", entry: "plugin:slot", script: "多类型/index.js", requiredCapabilities: [], persistenceVersion: 1 }; // 插件槽清单。
    const parse = (overrides: Record<string, unknown>) =>
        parseComponentRuntimeSnapshot({ revision: 1, manifests: [{ ...manifest, ...overrides }], instances: [], failures: [] }).manifests[0];
    assert.deepEqual(parse({}).tileTypes, [], "缺省为空，按隐式单类型处理");
    assert.deepEqual(parse({ tileTypes: [{ key: "status", name: "连通状态" }, { key: "messages", name: "消息数" }] }).tileTypes.map((tileType) => tileType.key), ["status", "messages"]);
    for (const invalid of ["status", [{ key: "", name: "甲" }], [{ key: "a", name: "" }], [{ key: "a", name: "甲" }, { key: "a", name: "乙" }]])
        assert.throws(() => parse({ tileTypes: invalid }));
});

// 投射边界不能误用持久尺寸底线，非有限值始终拒绝。
test("组件持久尺寸和小视口投射分别校验", () => {
    const instance = {
        instanceId: "clock",
        componentId: "official.local-clock",
        monitorId: "A",
        projectionMonitorId: "B",
        projectionBounds: { left: 0, top: 0, width: 40, height: 24 },
        bounds: { left: 0, top: 0, width: 80, height: 48 },
        stateVersion: 1,
        state: {},
    }; // 最小持久矩形与临时投射。
    assert.equal(parseComponentInstanceSnapshot(instance).projectionBounds?.width, 40);
    for (const size of [0, -1, NaN, Infinity, 79])
        assert.throws(() => parseComponentInstanceSnapshot({ ...instance, bounds: { ...instance.bounds, width: size } }));
    for (const size of [0, -1, NaN, Infinity, 47])
        assert.throws(() => parseComponentInstanceSnapshot({ ...instance, bounds: { ...instance.bounds, height: size } }));
    assert.throws(() => parseComponentInstanceSnapshot({ ...instance, projectionBounds: { ...instance.projectionBounds, height: NaN } }));
});

// 验证组件位置、显示器投射和版本化状态通过持久实例契约。
test("parses a persisted component instance and host event", () => {
    const instance = parseComponentInstanceSnapshot({
        instanceId: "official.local-clock.default",
        componentId: "official.local-clock",
        monitorId: "DISPLAY2",
        projectionMonitorId: "DISPLAY1",
        projectionBounds: { left: 120, top: 80, width: 220, height: 116 },
        bounds: { left: 1480, top: 820, width: 220, height: 116 },
        stateVersion: 1,
        state: { format: "24-hour" },
    });
    const event = parseComponentHostEvent({ sequence: 4, kind: "time-tick", unixMillis: 1_788_198_400_000 });

    assert.equal(instance.projectionMonitorId, "DISPLAY1");
    assert.equal(event.sequence, 4);
});

// 验证探活结果按四档通过契约边界，非 ok 档不带启动时间。
test("parses a probe service status payload", () => {
    assert.deepEqual(
        parseComponentCapabilityResult({
            instanceId: "tile",
            capability: "probe-service-status",
            payload: { level: "ok", startTime: 1_793_365_017, checkedAt: 1_793_372_400 },
        }),
        {
            instanceId: "tile",
            capability: "probe-service-status",
            payload: { level: "ok", startTime: 1_793_365_017, checkedAt: 1_793_372_400 },
        },
    );
    for (const level of ["warn", "off", "unknown"]) {
        const result = parseComponentCapabilityResult({
            instanceId: "tile",
            capability: "probe-service-status",
            payload: { level, startTime: null, checkedAt: 1_793_372_400 },
        }); // 非 ok 档的探活结果。
        assert.deepEqual(result.payload, { level, startTime: null, checkedAt: 1_793_372_400 });
    }
});

// 验证未知档、ok 缺启动时间和非 ok 带启动时间都被拒绝。
test("rejects an invalid probe service status payload", () => {
    const invalid = [
        { level: "online", startTime: null, checkedAt: 1_793_372_400 },
        { level: "ok", startTime: null, checkedAt: 1_793_372_400 },
        { level: "off", startTime: 1_793_365_017, checkedAt: 1_793_372_400 },
        { level: "ok", startTime: 1_793_365_017, checkedAt: 0 },
    ];
    for (const payload of invalid)
        assert.throws(() => parseComponentCapabilityResult({ instanceId: "tile", capability: "probe-service-status", payload }), {
            name: "ComponentContractError",
        });
});

test("主题岛圆角缺省不覆盖，合法整数通过且非法值拒绝", () => {
    const parse = (themeAppearance: unknown) =>
        parseComponentRuntimeSnapshot({
            revision: 1,
            manifests: [
                {
                    id: "plugin.theme",
                    name: "主题",
                    role: "theme",
                    stylesheet: "theme/theme.css",
                    entry: "plugin:slot",
                    script: "",
                    requiredCapabilities: [],
                    persistenceVersion: 1,
                    themeAppearance,
                },
            ],
            instances: [],
            failures: [],
        }).manifests[0].themeAppearance;
    assert.equal(parse({})?.islandRadius, null);
    for (const islandRadius of [0, 12, 16]) assert.equal(parse({ islandRadius })?.islandRadius, islandRadius);
    for (const islandRadius of [-1, 17, 12.5, "12", NaN, Infinity]) assert.throws(() => parse({ islandRadius }));
});

test("主题界面令牌按已知键解析，类型非法拒绝，未知键忽略", () => {
    const parse = (themeUiTokens: unknown) =>
        parseComponentRuntimeSnapshot({
            revision: 1,
            manifests: [
                {
                    id: "plugin.theme",
                    name: "主题",
                    role: "theme",
                    stylesheet: "theme/theme.css",
                    entry: "plugin:slot",
                    script: "",
                    requiredCapabilities: [],
                    persistenceVersion: 1,
                    themeUiTokens,
                },
            ],
            instances: [],
            failures: [],
        }).manifests[0].themeUiTokens;
    const tokens = parse({ light: { background: "#f7f5ef", actionHover: "#2f5f70", unknown: "#ffffff" }, dark: { errorSurface: "#2b1d1c" } });
    assert.deepEqual(tokens, { light: { background: "#f7f5ef", actionHover: "#2f5f70" }, dark: { errorSurface: "#2b1d1c" } });
    assert.equal(parse(undefined), null);
    assert.throws(() => parse({ light: { background: 12 } }), { name: "ComponentContractError" });
    assert.throws(() => parse({ light: [] }), { name: "ComponentContractError" });
    assert.throws(() => parse("tokens"), { name: "ComponentContractError" });
});

test("主题 ui 段接受标量与浅/深对象，非法模式对象拒绝", () => {
    const parse = (themeUi: unknown) =>
        parseComponentRuntimeSnapshot({
            revision: 1,
            manifests: [
                {
                    id: "plugin.theme",
                    name: "主题",
                    role: "theme",
                    stylesheet: "theme/theme.css",
                    entry: "plugin:slot",
                    script: "",
                    requiredCapabilities: [],
                    persistenceVersion: 1,
                    themeUi,
                },
            ],
            instances: [],
            failures: [],
        }).manifests[0].themeUi;
    const ui = parse({ "settings.color.surface": { light: "#fff", dark: "#000" }, "settings.font.size": 14, "decoration.bevel.size": 8 });
    assert.deepEqual(ui?.["settings.color.surface"], { light: "#fff", dark: "#000" });
    assert.equal(ui?.["settings.font.size"], 14);
    assert.throws(() => parse({ bad: { light: [] } }), { name: "ComponentContractError" });
    assert.throws(() => parse({ bad: { other: "#fff" } }), { name: "ComponentContractError" });
    assert.throws(() => parse("ui"), { name: "ComponentContractError" });
});

test("rejects an unknown component capability", () => {
    assert.throws(
        () =>
            parseComponentRuntimeSnapshot({
                revision: 1,
                manifests: [],
                instances: [
                    {
                        instanceId: "clock",
                        componentId: "official.local-clock",
                        entry: "official:local-clock",
                        authorizedCapabilities: ["read-files"],
                        status: "ready",
                        error: null,
                    },
                ],
                failures: [],
            }),
        { name: "ComponentContractError", message: "组件运行时数据无效" },
    );
});
