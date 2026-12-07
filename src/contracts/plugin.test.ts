import assert from "node:assert/strict";
import test from "node:test";

import { adoptPluginHover, adoptPluginShellOnce, mountPluginHover, parsePluginInstallBatch, parsePluginInstallPlan } from "./plugin.ts";

const plan = { planId: "a", name: "甲", version: "1", targetFolder: "甲", sourceName: "甲" };

test("安装结果分开计划与错误，空结果是取消", () => {
    const batch = parsePluginInstallBatch({
        plans: [plan],
        errors: ["插件要求的程序版本过高，需要 99.0.0，当前 0.3.2", "插件清单缺少 name"],
    });
    assert.equal(batch.plans[0].planId, "a");
    assert.deepEqual(batch.errors, ["插件要求的程序版本过高，需要 99.0.0，当前 0.3.2", "插件清单缺少 name"]);
    assert.deepEqual(parsePluginInstallBatch({ plans: [], errors: [] }), { plans: [], errors: [] });
    assert.deepEqual(parsePluginInstallBatch(null), { plans: [], errors: [] });
});

test("带 errors 的对象不是非法计划，结构不对才拒绝", () => {
    assert.throws(() => parsePluginInstallPlan({ plans: [], errors: [] }));
    assert.throws(() => parsePluginInstallBatch({ plans: [], errors: "坏" }));
    assert.throws(() => parsePluginInstallBatch({ name: "甲" }));
    assert.throws(() => parsePluginInstallBatch([plan]));
});

test("插件 hover 入口：采纳函数、拒绝非函数、清理安全、重复绑定保留首份", () => {
    assert.deepEqual(adoptPluginHover(undefined), {}); // 未提供入口不算错误。
    assert.deepEqual(adoptPluginHover("nope"), { reason: "插件 hover 入口不是函数" });
    const render = () => () => undefined;
    assert.equal(adoptPluginHover(render).render, render); // 只有函数被采纳。
    const container = {} as HTMLElement;
    // 返回清理函数：调用时执行。
    let cleaned = 0;
    const cleanup = mountPluginHover(() => () => { cleaned += 1; }, container, { pluginId: "p" });
    cleanup();
    cleanup();
    assert.equal(cleaned, 2);
    // 入口抛错：只回报，调用方拿到的仍是可安全调用的清理函数。
    const failures: unknown[] = [];
    const safe = mountPluginHover(() => { throw new Error("boom"); }, container, { pluginId: "p" }, (error) => failures.push(error));
    assert.equal(typeof safe, "function");
    assert.doesNotThrow(() => safe());
    assert.equal(failures.length, 1);
    // 返回值不是函数：忽略脏值，不把数字当清理函数。
    const dirty = mountPluginHover((() => 42) as unknown as () => void, container, { pluginId: "p" });
    assert.equal(typeof dirty, "function");
    assert.doesNotThrow(() => dirty());
    // 同一标识只保留首份外壳。
    const registry = new Map<string, { name: string }>();
    assert.equal(adoptPluginShellOnce(registry, "p", { name: "首份" }), true);
    assert.equal(adoptPluginShellOnce(registry, "p", { name: "第二次" }), false);
    assert.equal(registry.get("p")?.name, "首份");
});
