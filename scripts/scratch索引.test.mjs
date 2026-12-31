// .scratch 索引检查的夹具测试：全部在 os.tmpdir() 下构造，不读写真实 .scratch。
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { 检查scratch索引, 索引文件名 } from "./检查scratch索引.mjs";

const 脚本路径 = fileURLToPath(new URL("./检查scratch索引.mjs", import.meta.url));

// 创建临时夹具根目录，并在测试结束后递归清理。
function 建临时根(t, 前缀 = "scratch-index-") {
    const 根 = mkdtempSync(join(tmpdir(), 前缀));
    t.after(() => rmSync(根, { recursive: true, force: true }));
    return 根;
}

// 按相对路径写入 UTF-8 文件，自动补齐父目录。
function 写文件(根, 相对路径, 内容 = "") {
    const 绝对 = join(根, ...相对路径.split("/"));
    mkdirSync(dirname(绝对), { recursive: true });
    writeFileSync(绝对, 内容, "utf8");
}

// 在根索引末尾追加一行链接。
function 追加索引(根, 内容) {
    const 索引路径 = join(根, 索引文件名);
    writeFileSync(索引路径, `${readFileSync(索引路径, "utf8")}${内容}\n`, "utf8");
}

// 以子进程方式运行脚本，验证真实退出码与标准输出。
function 跑命令行(根, 额外参数 = []) {
    const 结果 = spawnSync(process.execPath, [脚本路径, "--root", 根, ...额外参数], { encoding: "utf8" });
    return { 状态: 结果.status, 标准输出: 结果.stdout ?? "", 标准错误: 结果.stderr ?? "" };
}

// 运行 --json 并解析输出，便于断言结构化结果。
function 跑json(根) {
    const 结果 = 跑命令行(根, ["--json"]);
    let 数据 = null;
    try {
        数据 = JSON.parse(结果.标准输出);
    } catch {
        数据 = null;
    }
    return { ...结果, 数据 };
}

// 构造一个通过检查的最小夹具：含目录链接、问题.md、issues 工单、图片和受保护无状态稿。
function 建有效夹具(t) {
    const 根 = 建临时根(t);
    写文件(
        根,
        索引文件名,
        [
            "# 未闭环索引",
            "",
            "- [插件事件](插件事件/issues/01-补回插件事件订阅.md#验收)",
            "- [架构深化剩余项](架构深化剩余项/问题.md)",
            "- [字号方案目录](字号缩放方案/)",
            "- [字号细化稿](字号缩放方案/加性字号模型-确认细化.md)",
            "![示意图](字号缩放方案/示意.png)",
            "",
        ].join("\n"),
    );
    写文件(根, "插件事件/issues/01-补回插件事件订阅.md", "# 补回插件事件订阅\n\nStatus: 已实现待验收（方案 1 + 方案 2）\n");
    写文件(根, "架构深化剩余项/问题.md", "# 架构深化剩余项（未验收／未修复）\n\n仍待真机验收。\n");
    写文件(
        根,
        "字号缩放方案/加性字号模型-确认细化.md",
        "# 加性字号模型确认细化\n\n> 状态：只读方案增量，未改产品代码。\n\n## 历史说明\n\n旧稿记录的已完成工作只作背景。\n",
    );
    写文件(根, "字号缩放方案/示意.png", "not-a-real-png");
    写文件(根, "字号缩放方案/无状态旧稿.md", "# 无状态旧稿\n\n这是一份没有 Status 的受保护材料，正文提到已移除的旧方案。\n");
    return 根;
}

test("仅将问题目录直属的问题.md 和 issue 子树中的文档视为问题记录", (t) => {
    const 根 = 建有效夹具(t);
    写文件(根, "插件事件/ISSUE/子目录/遗漏.MD", "# 未写状态");
    写文件(根, "插件事件/参考/问题.md", "# 普通参考");
    写文件(根, "插件事件/参考/issues/笔记.md", "# 普通笔记");
    const 结果 = 检查scratch索引(根);
    assert.equal(结果.summary.problemRecords, 3);
    assert.deepEqual(结果.findings.map((项) => 项.path), ["插件事件/ISSUE/子目录/遗漏.MD"]);
});

test("有效索引、允许状态与受保护稿通过", (t) => {
    const 根 = 建有效夹具(t);
    const 结果 = 检查scratch索引(根);
    assert.equal(结果.ok, true);
    assert.deepEqual(结果.findings, []);
    assert.equal(结果.summary.directories, 3);
    assert.equal(结果.summary.problemRecords, 2);
    assert.equal(结果.summary.images, 1);

    const 命令 = 跑json(根);
    assert.equal(命令.状态, 0);
    assert.equal(命令.数据.ok, true);
    assert.equal(命令.数据.summary.findings, 0);
});

test("孤立目录未被根索引引用时报告", (t) => {
    const 根 = 建有效夹具(t);
    写文件(根, "孤立目录/问题.md", "# 孤立目录\n\n状态：待观察\n");
    const 结果 = 检查scratch索引(根);
    assert.equal(结果.ok, false);
    assert.deepEqual(
        结果.findings.map((项) => 项.code),
        ["unindexed-directory"],
    );
    assert.equal(结果.findings[0].path, "孤立目录");
    assert.equal(跑json(根).状态, 1);
});

test("断链的 Markdown 链接与图片都被报告", (t) => {
    const 根 = 建有效夹具(t);
    追加索引(根, "- [缺失记录](字号缩放方案/缺失.md)\n![缺失图](字号缩放方案/缺失.png)");
    const 结果 = 检查scratch索引(根);
    const 断链 = 结果.findings.filter((项) => 项.code === "broken-link");
    assert.equal(断链.length, 2);
    assert.ok(断链.some((项) => 项.message.includes("缺失.md")));
    assert.ok(断链.some((项) => 项.message.includes("缺失.png")));
    assert.equal(结果.ok, false);
    assert.equal(跑json(根).状态, 1);
});

test("目录缺失：索引引用的目录或文件不存在时报告", (t) => {
    const 根 = 建有效夹具(t);
    追加索引(根, "- [被删目录](被删目录/)");
    const 结果 = 检查scratch索引(根);
    const 断链 = 结果.findings.filter((项) => 项.code === "broken-link");
    assert.equal(断链.length, 1);
    assert.ok(断链[0].message.includes("被删目录/"));
    assert.equal(断链[0].path, 索引文件名);
    assert.equal(跑json(根).状态, 1);
});

test("非法、缺失和已闭环状态按文件类型分别报告", (t) => {
    const 根 = 建临时根(t);
    const 目录与链接 = [
        ["状态行已修复", "状态行已修复/问题.md"],
        ["状态行已移除", "状态行已移除/问题.md"],
        ["无状态项", "无状态项/问题.md"],
        ["任意状态项", "任意状态项/问题.md"],
        ["标题已完成项", "标题已完成项/问题.md"],
        ["区块状态项", "区块状态项/问题.md"],
        ["大写工单", "大写工单/Issues/01.md"],
        ["大写问题", "大写问题/问题.MD"],
    ];
    写文件(根, 索引文件名, 目录与链接.map(([名称, 目标]) => `- [${名称}](${目标})`).join("\n"));
    写文件(根, "状态行已修复/问题.md", "# 普通标题甲\n\n状态：已修复（待验收）\n");
    写文件(根, "状态行已移除/问题.md", "# 普通标题乙\n\n状态：已移除\n");
    写文件(根, "无状态项/问题.md", "# 无状态项\n\n正文没有状态标记。\n");
    写文件(根, "任意状态项/问题.md", "# 任意状态项\n\n状态：普通草稿\n");
    写文件(根, "标题已完成项/问题.md", "# 某问题（已完成）\n\n状态：待验收\n");
    写文件(根, "区块状态项/问题.md", "# 区块状态项\n\n## 状态：已移除\n");
    写文件(根, "大写工单/Issues/01.md", "# 大写工单\n\nStatus: 未修复\n");
    写文件(根, "大写工单/Issues/02.md", "# 大写工单二\n\nStatus: resolved\n");
    写文件(根, "大写问题/问题.MD", "# 大写问题\n\n状态：待观察\n");

    const 结果 = 检查scratch索引(根);
    assert.equal(结果.ok, false);
    const 已闭环 = 结果.findings.filter((项) => 项.code === "closed-status");
    const 缺失 = 结果.findings.filter((项) => 项.code === "missing-status");
    const 非法 = 结果.findings.filter((项) => 项.code === "invalid-status");
    assert.equal(已闭环.length, 5);
    assert.deepEqual(
        已闭环.map((项) => 项.path).sort(),
        ["状态行已修复/问题.md", "状态行已移除/问题.md", "区块状态项/问题.md", "大写工单/Issues/02.md", "标题已完成项/问题.md"].sort(),
    );
    assert.equal(缺失.length, 1);
    assert.equal(缺失[0].path, "无状态项/问题.md");
    assert.equal(缺失[0].line, null);
    assert.equal(非法.length, 1);
    assert.equal(非法[0].path, "任意状态项/问题.md");
    // 大写 Issues 下未闭环的工单与大写问题.MD 均不报错。
    assert.ok(!结果.findings.some((项) => 项.path === "大写问题/问题.MD"));
    assert.ok(!结果.findings.some((项) => 项.path === "大写工单/Issues/01.md"));
    assert.equal(跑json(根).状态, 1);
});

test("受保护无状态稿与只读方案稿不误报", (t) => {
    const 根 = 建临时根(t);
    写文件(
        根,
        索引文件名,
        ["- [字号方案](字号缩放方案/)", "- [材料索引](原生渲染与GPUI/索引.md)", "- [材料](原生渲染与GPUI/01-材料.md)"].join("\n"),
    );
    写文件(
        根,
        "字号缩放方案/加性字号模型-确认细化.md",
        "# 加性字号模型确认细化\n\n> 状态：只读方案增量。\n\n## 历史阶段\n\n旧稿不再逐项维护，正文提到已落地阶段。\n",
    );
    写文件(根, "字号缩放方案/无状态稿.md", "# 无状态稿\n\n没有 Status 行，也没有状态标题，正文提到旧方案已完成。\n");
    写文件(根, "原生渲染与GPUI/索引.md", "# 材料索引\n\n- [材料](01-材料.md)\n\n[仓库 README](../../README.md)\n");
    写文件(根, "原生渲染与GPUI/01-材料.md", "# 材料\n\n未实施的思路。\n");

    const 结果 = 检查scratch索引(根);
    assert.equal(结果.ok, true);
    assert.deepEqual(结果.findings, []);
    assert.equal(结果.summary.problemRecords, 0);
});

test("已移除外链不跟随，范围外本地链接被报告", (t) => {
    const 基 = 建临时根(t, "scratch-index-外链-");
    const 根 = join(基, "scratch");
    mkdirSync(根, { recursive: true });
    写文件(基, "外部.md", "# 外部\n");
    写文件(
        根,
        索引文件名,
        [
            "- [外部网络](https://example.invalid/已移除.md)",
            "![网络图](http://example.invalid/图.png)",
            "- [范围外文件](../外部.md)",
            "- [范围外目录](../)",
        ].join("\n"),
    );

    const 结果 = 检查scratch索引(根);
    assert.equal(结果.ok, false);
    assert.equal(结果.summary.externalLinks, 2);
    const 越界 = 结果.findings.filter((项) => 项.code === "out-of-scope-link");
    assert.equal(越界.length, 2);
    assert.ok(!结果.findings.some((项) => 项.message.includes("example.invalid")));
    assert.equal(跑json(根).状态, 1);
});

test("根目录散落的文件（含问题记录）被报告", (t) => {
    const 根 = 建有效夹具(t);
    写文件(根, "问题.md", "# 散落的问题\n\n状态：待验收\n");
    写文件(根, "备注.txt", "x");
    const 结果 = 检查scratch索引(根);
    assert.equal(结果.ok, false);
    assert.deepEqual(
        结果.findings.filter((项) => 项.code === "stray-root-entry").map((项) => 项.path),
        ["备注.txt", "问题.md"],
    );
    assert.equal(跑json(根).状态, 1);
});

test("缺少根索引时报告缺失并标出孤立目录", (t) => {
    const 根 = 建临时根(t);
    写文件(根, "某目录/问题.md", "# 某目录\n\n状态：待验收\n");
    const 结果 = 检查scratch索引(根);
    assert.equal(结果.ok, false);
    assert.ok(结果.findings.some((项) => 项.code === "missing-index"));
    assert.ok(结果.findings.some((项) => 项.code === "unindexed-directory" && 项.path === "某目录"));
    assert.equal(跑json(根).状态, 1);
});

test("命令行退出码 0/1/2 与 JSON 输出", (t) => {
    const 根 = 建有效夹具(t);
    const 通过 = 跑命令行(根);
    assert.equal(通过.状态, 0);
    assert.match(通过.标准输出, /通过/);

    const json = 跑json(根);
    assert.equal(json.状态, 0);
    assert.equal(json.数据.ok, true);

    const 未知参数 = spawnSync(process.execPath, [脚本路径, "--未知参数"], { encoding: "utf8" });
    assert.equal(未知参数.status, 2);

    const 缺少取值 = spawnSync(process.execPath, [脚本路径, "--root"], { encoding: "utf8" });
    assert.equal(缺少取值.status, 2);

    const 目录不存在 = join(根, "不存在");
    const 运行错误 = 跑命令行(目录不存在);
    assert.equal(运行错误.状态, 2);
    assert.match(运行错误.标准错误, /找不到目录/);

    const json错误 = 跑json(目录不存在);
    assert.equal(json错误.状态, 2);
    assert.equal(json错误.数据.ok, false);
    assert.match(json错误.数据.error, /找不到目录/);
});
