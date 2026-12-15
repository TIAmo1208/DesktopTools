import assert from "node:assert/strict";
import test from "node:test";

import { installPluginEventBridge, type PluginHostEvent } from "./runtime.ts";

/** 装一个只记录调用的假原生桥，避免测试依赖 Tauri 运行时。 */
const installFakeBridge = () => {
    const calls: { name: string; handler: (payload: unknown) => void }[] = []; // 已建立的监听。
    let unlistened = 0; // 已执行的退订次数。
    (globalThis as { window?: unknown }).window = {
        __DESKTOP_TOOLS_NATIVE__: {
            invoke: async () => undefined,
            listen: async (name: string, handler: (payload: unknown) => void) => {
                calls.push({ name, handler });
                return () => {
                    unlistened += 1;
                };
            },
        },
    };
    return { calls, unlistened: () => unlistened };
};

// 设置窗补齐的插件事件入口：只挂一次、走 plugin-event 通道、按到达交付、退订后不再交付。
test("plugin event bridge subscribes once, delivers payloads and stops on unsubscribe", async () => {
    const fake = installFakeBridge();
    installPluginEventBridge();
    const bridge = (globalThis as { window: { __DESKTOP_TOOLS_NATIVE__: { onPluginEvent?: (handler: (event: PluginHostEvent) => void) => () => void } } }).window.__DESKTOP_TOOLS_NATIVE__;
    assert.equal(typeof bridge.onPluginEvent, "function", "补齐 onPluginEvent 入口");
    const installed = bridge.onPluginEvent; // 第一次装好的入口。
    installPluginEventBridge();
    assert.equal(bridge.onPluginEvent, installed, "重复调用不替换已有入口");

    const received: string[] = [];
    const stop = bridge.onPluginEvent!((event) => received.push(event.type));
    await new Promise((resolve) => setImmediate(resolve)); // 等监听建立完成。
    assert.equal(fake.calls.length, 1);
    assert.equal(fake.calls[0].name, "plugin-event", "订阅固定通道");

    fake.calls[0].handler({ type: "app-started", at: 1, payload: null });
    fake.calls[0].handler({ type: "toast-shown", at: 2, payload: { kind: "info" } });
    assert.deepEqual(received, ["app-started", "toast-shown"], "按到达顺序交付事件类型");

    stop();
    assert.equal(fake.unlistened(), 1, "退订调用原生退订");
});

// 监听建立完成前就退订：迟到的退订函数必须被立刻回收，不能留下泄漏的监听。
test("plugin event bridge releases a late listener", async () => {
    const fake = installFakeBridge();
    installPluginEventBridge();
    const bridge = (globalThis as { window: { __DESKTOP_TOOLS_NATIVE__: { onPluginEvent: (handler: (event: PluginHostEvent) => void) => () => void } } }).window.__DESKTOP_TOOLS_NATIVE__;
    const stop = bridge.onPluginEvent(() => undefined);
    stop(); // 此刻 listen 的 Promise 还没落定。
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(fake.calls.length, 1);
    assert.equal(fake.unlistened(), 1, "建立完成后立刻退订，不留悬挂监听");
});
