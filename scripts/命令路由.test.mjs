import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { join } from "node:path";

const router = readFileSync(new URL("../src-tauri/src/backend/commands/router.rs", import.meta.url), "utf8"); // 原生命令路由。
const frontend = fileURLToPath(new URL("../src/", import.meta.url)); // 包含页面和 bridge 的前端源码。

// 同一 match 分支可以用 | 登记多个命令。
const commands = [...router.matchAll(/^\s*("[\w-]+"(?:\s*\|\s*"[\w-]+")*)\s*=>/gm)]
    .flatMap((match) => [...match[1].matchAll(/"([\w-]+)"/g)].map((name) => name[1]));

test("原生命令唯一，领域路由与分发调用一一对应", () => {
    assert.ok(commands.length, "未识别到原生命令");
    assert.deepEqual(commands, [...new Set(commands)], "同一命令不能在路由表中出现两次");
    const mod = readFileSync(new URL("../src-tauri/src/backend/commands/mod.rs", import.meta.url), "utf8"); // 分发入口。
    const routes = [...router.matchAll(/\bfn\s+(route_\w+)\s*\(/g)].map((match) => match[1]);
    const calls = [...mod.matchAll(/\brouter::(route_\w+)\s*\(/g)].map((match) => match[1]);
    assert.ok(routes.length, "未识别到领域路由");
    assert.deepEqual(calls.sort(), routes.sort(), "分发入口必须且只能接入每个领域路由一次");
});

test("前端静态调用的命令在原生或 Tauri 入口有登记", () => {
    const lib = readFileSync(new URL("../src-tauri/src/lib.rs", import.meta.url), "utf8"); // Tauri 窗口命令注册。
    const handlers = lib.match(/tauri::generate_handler!\s*\[([^\]]+)\]/)?.[1];
    assert.ok(handlers, "未识别到 Tauri 命令注册表");
    const registered = new Set(commands);
    for (const match of handlers.matchAll(/\b(\w+)\s*(?=,|$)/g)) registered.add(match[1]);

    // 只检查字面量，包含 loopback 注入的 invoke 与天气 read 包装。
    const calls = [];
    for (const file of readdirSync(frontend, { recursive: true })) {
        if (!/\.tsx?$/.test(file) || /\.test\.tsx?$/.test(file)) continue;
        const source = readFileSync(join(frontend, file), "utf8");
        for (const match of source.matchAll(/\b(invokeRuntime|invoke|read)\s*(?:<[^;(]*?>)?\s*\(\s*["']([\w-]+)["']/g)) {
            if (match[1] === "read" && !file.endsWith(join("bridge", "weather.ts"))) continue;
            if (match[1] === "invoke" && !file.endsWith(join("bridge", "loopback.ts"))) continue;
            calls.push({ file, command: match[2] });
        }
    }
    assert.ok(calls.length, "未识别到前端命令调用");
    assert.deepEqual(calls.filter(({ command }) => !registered.has(command)), [], "以下命令没有后端入口");
});
