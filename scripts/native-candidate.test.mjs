// 受管候选启动与制品身份状态测试：只使用 build/tmp 下临时夹具与模拟进程，不启动真实桌面候选。
import assert from "node:assert/strict"; // 严格断言。
import { createHash } from "node:crypto"; // 夹具内容哈希。
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"; // 临时夹具与结果检查。
import { dirname, isAbsolute, join, relative, resolve } from "node:path"; // 路径拼接、归属断言与工作区相对判断。
import { after, test } from "node:test"; // Node 内置测试入口。
import { fileURLToPath } from "node:url"; // 当前模块路径。
import * as 候选 from "./native-candidate.mjs"; // 被测模块：纯函数、适配器注入与格式化。

const 仓库根 = resolve(dirname(fileURLToPath(import.meta.url)), ".."); // scripts/ 的上一级。
const 夹具根列表 = []; // 所有测试结束统一清理本轮 build/tmp 夹具。

// 计算文本 SHA-256，和脚本中的制品哈希口径一致。
function 哈希(文本) {
    return createHash("sha256").update(文本).digest("hex");
}

// 在 build/tmp 下建立独立夹具根，含 build/target/release 两制品，绝不触碰真实 release 目录。
function 建夹具({ 主内容 = "MAIN-A", 守护内容 = "GUARD-A", 建制品 = true } = {}) {
    mkdirSync(join(仓库根, "build", "tmp"), { recursive: true });
    const 根 = mkdtempSync(join(仓库根, "build", "tmp", "native-candidate-test-"));
    夹具根列表.push(根);
    const 源 = join(根, "build", "target", "release");
    mkdirSync(源, { recursive: true });
    const 主路径 = join(源, "desktop-tools.exe");
    const 守护路径 = join(源, "desktop-tools-guardian.exe");
    if (建制品) {
        writeFileSync(主路径, 主内容);
        writeFileSync(守护路径, 守护内容);
    }
    return { 根, 源, 主路径, 守护路径, 主内容, 守护内容 };
}

// 模拟一次进程查询返回；只包含受管的两个进程名。
function 进程快照(列表) {
    return { ok: true, code: null, message: "", processes: 列表.map((项) => ({ mainWindowTitle: null, startTime: "2026-12-29T00:00:00.000Z", ...项 })) };
}

// 夹具环境：把普通用户候选目录注入到夹具根，避免测试写入真实 LOCALAPPDATA。
function 测试环境(根) {
    return { LOCALAPPDATA: join(根, "localappdata") };
}

// 构造被注入的启动依赖：预检查无实例，启动返回固定 PID，等待结果由测试指定。
function 启动依赖(根, 覆盖 = {}) {
    const 记录 = { 启动规格: null, 启动次数: 0, 等待次数: 0, 等待参数: null, 等待时状态文件存在: null }; // 调用观测。
    const 依赖 = {
        环境: 测试环境(根),
        日志目录: join(根, "build", "tmp", "fake-logs"),
        记录日志基线: () => ({}),
        读取进程: () => 进程快照([]),
        启动进程: (规格) => {
            记录.启动次数 += 1;
            记录.启动规格 = 规格;
            return { ok: true, pid: 4242, exitState: () => ({ exited: false, code: null, signal: null, error: null }), error: null };
        },
        等待就绪: async (参数) => {
            记录.等待次数 += 1;
            记录.等待参数 = 参数;
            记录.等待时状态文件存在 = existsSync(候选.状态文件路径(根));
            return {
                ok: true,
                code: "ready",
                message: "模拟就绪",
                mainProcess: { pid: 4242, path: 参数.暂存.files.main.path },
                guardians: [{ pid: 4243, path: 参数.暂存.files.guardian.path, sha256: 参数.构建.files.guardian.sha256, startTime: "2026-12-29T00:00:01.000Z" }],
            };
        },
        ...覆盖,
    };
    return { 依赖, 记录 };
}

after(() => {
    for (const 根 of 夹具根列表) rmSync(根, { recursive: true, force: true });
});

test("构建身份读取当前两制品并识别源文件哈希变化", () => {
    const { 根, 主路径, 守护路径, 主内容, 守护内容 } = 建夹具();
    const 构建 = 候选.读取构建身份(根);
    assert.equal(构建.ok, true);
    assert.equal(构建.files.main.sha256, 哈希(主内容));
    assert.equal(构建.files.guardian.sha256, 哈希(守护内容));
    assert.equal(构建.files.main.size, Buffer.byteLength(主内容));
    assert.ok(构建.files.main.mtime);
    assert.equal(构建.files.main.path, 主路径);
    assert.equal(构建.files.guardian.path, 守护路径);
    assert.equal(构建.candidateHash, createHash("sha256").update(`${哈希(主内容)}:${哈希(守护内容)}`).digest("hex"));

    writeFileSync(主路径, "MAIN-B"); // 源文件在读取身份之后变化。
    const 变化后 = 候选.读取构建身份(根);
    assert.notEqual(变化后.candidateHash, 构建.candidateHash);
    assert.notEqual(变化后.files.main.sha256, 构建.files.main.sha256);

    const 暂存 = 候选.确保暂存(根, 构建, { 环境: 测试环境(根) });
    assert.equal(暂存.ok, false);
    assert.equal(暂存.code, "source-changed");
    assert.match(暂存.message, /源制品已变化/);
});

test("暂存按哈希目录复制两制品、复核副本并幂等复用", () => {
    const { 根, 主内容, 守护内容 } = 建夹具();
    const 环境 = 测试环境(根);
    const 结果 = 候选.执行暂存({ 根 }, { 环境 });
    assert.equal(结果.ok, true);
    assert.equal(结果.exitCode, 0);
    assert.equal(结果.code, "staged");
    const 目录 = 结果.staged.dir;
    assert.equal(目录, join(根, "localappdata", "TIAmo", "DesktopTools", "candidates", 结果.build.candidateHash, "release"));
    assert.equal(isAbsolute(目录), true);
    assert.equal(existsSync(join(目录, "desktop-tools.exe")), true);
    assert.equal(existsSync(join(目录, "desktop-tools-guardian.exe")), true);
    assert.equal(候选.计算文件哈希(join(目录, "desktop-tools.exe")), 哈希(主内容));
    assert.equal(候选.计算文件哈希(join(目录, "desktop-tools-guardian.exe")), 哈希(守护内容));
    const 清单 = JSON.parse(readFileSync(join(目录, "candidate.json"), "utf8"));
    assert.equal(清单.schema, "desktop-tools/native-candidate@1");
    assert.equal(清单.candidateHash, 结果.build.candidateHash);
    assert.equal(清单.files.main.sha256, 哈希(主内容));
    assert.equal(清单.files.guardian.sha256, 哈希(守护内容));

    const 再查 = 候选.检查暂存(根, 结果.build, { 环境 });
    assert.equal(再查.filesMatch, true);
    assert.equal(再查.manifestMatches, true);

    const 再次 = 候选.执行暂存({ 根 }, { 环境 });
    assert.equal(再次.ok, true);
    assert.equal(再次.code, "reused");
    assert.equal(再次.staged.reused, true);
    assert.equal(再次.staged.dir, 目录);
});

test("默认暂存路径位于工作区外普通用户目录，副本两 exe 哈希与源一致", () => {
    const 本地 = process.env.LOCALAPPDATA; // 当前 Windows 用户本地应用数据目录。
    assert.ok(本地 && isAbsolute(本地), "测试环境需要绝对路径的 LOCALAPPDATA");
    const { 根, 主内容, 守护内容 } = 建夹具({ 主内容: "DEFAULT-PATH-MAIN", 守护内容: "DEFAULT-PATH-GUARD" });
    const 构建 = 候选.读取构建身份(根);
    const 默认候选根 = 候选.候选根目录(process.env);
    assert.equal(默认候选根, join(本地, "TIAmo", "DesktopTools", "candidates"));
    const 默认暂存 = 候选.暂存目录(构建, process.env);
    assert.equal(默认暂存, join(本地, "TIAmo", "DesktopTools", "candidates", 构建.candidateHash, "release"));
    const 相对 = relative(仓库根, 默认暂存);
    assert.ok(相对.startsWith("..") || isAbsolute(相对), "默认暂存目录必须不在工作区内");
    assert.equal(默认暂存.toLowerCase().startsWith(join(仓库根, "build").toLowerCase()), false, "默认暂存目录不得落在 build 下");
    assert.equal(默认暂存.toLowerCase().includes(`${join("build", "tmp").toLowerCase()}${process.platform === "win32" ? "\\" : "/"}`), false);
    assert.equal(候选.候选根目录({ LOCALAPPDATA: "相对路径" }), null);
    assert.equal(候选.暂存目录(构建, {}), null);

    const 环境 = 测试环境(根); // 用夹具环境验证同一暂存逻辑的副本哈希，避免测试写入真实用户目录。
    const 暂存 = 候选.确保暂存(根, 构建, { 环境 });
    assert.equal(暂存.ok, true);
    assert.equal(暂存.dir, join(根, "localappdata", "TIAmo", "DesktopTools", "candidates", 构建.candidateHash, "release"));
    assert.equal(候选.计算文件哈希(暂存.files.main.path), 构建.files.main.sha256);
    assert.equal(候选.计算文件哈希(暂存.files.guardian.path), 构建.files.guardian.sha256);
    assert.equal(候选.计算文件哈希(暂存.files.main.path), 哈希(主内容));
    assert.equal(候选.计算文件哈希(暂存.files.guardian.path), 哈希(守护内容));
});

test("暂存失败分类：源缺失、复制失败、副本哈希不符、清单写入失败", () => {
    const 空夹具 = 建夹具({ 建制品: false });
    const 缺源 = 候选.执行暂存({ 根: 空夹具.根 }, { 环境: 测试环境(空夹具.根) });
    assert.equal(缺源.ok, false);
    assert.equal(缺源.code, "source-missing");
    assert.equal(缺源.exitCode, 1);

    const 无环境夹具 = 建夹具();
    const 无环境 = 候选.执行暂存({ 根: 无环境夹具.根 }, { 环境: {} });
    assert.equal(无环境.ok, false);
    assert.equal(无环境.code, "candidate-root-unavailable");
    assert.equal(无环境.exitCode, 1);
    assert.match(无环境.message, /不退回工作区 build\/tmp/);

    const 复制失败夹具 = 建夹具();
    const 复制失败构建 = 候选.读取构建身份(复制失败夹具.根);
    const 复制失败 = 候选.确保暂存(复制失败夹具.根, 复制失败构建, {
        环境: 测试环境(复制失败夹具.根),
        复制文件: () => {
            throw new Error("模拟复制失败");
        },
    });
    assert.equal(复制失败.ok, false);
    assert.equal(复制失败.code, "copy-failed");

    const 副本不符夹具 = 建夹具();
    const 副本不符构建 = 候选.读取构建身份(副本不符夹具.根);
    const 副本不符 = 候选.确保暂存(副本不符夹具.根, 副本不符构建, {
        环境: 测试环境(副本不符夹具.根),
        复制文件: (_来源, 目标) => writeFileSync(目标, "损坏副本"),
    });
    assert.equal(副本不符.ok, false);
    assert.equal(副本不符.code, "copy-hash-mismatch");
    assert.match(副本不符.message, /副本哈希与源制品不一致/);

    const 清单失败夹具 = 建夹具();
    const 清单失败构建 = 候选.读取构建身份(清单失败夹具.根);
    const 清单失败 = 候选.确保暂存(清单失败夹具.根, 清单失败构建, {
        环境: 测试环境(清单失败夹具.根),
        写清单: () => {
            throw new Error("模拟清单写入失败");
        },
    });
    assert.equal(清单失败.ok, false);
    assert.equal(清单失败.code, "manifest-write-failed");
});

test("进程输出解析兼容空输出、单对象、数组、BOM 与中文路径，查询失败可分类", () => {
    assert.deepEqual(候选.解析进程输出(""), []);
    assert.deepEqual(候选.解析进程输出("  \r\n"), []);
    const 数组 = 候选.解析进程输出(
        '\uFEFF[{"Id":11,"Name":"desktop-tools","Path":"C:\\\\用户\\\\应用\\\\desktop-tools.exe","StartTime":"2026-12-29T00:00:00.000Z","MainWindowTitle":""},{"Id":12,"Name":"desktop-tools-guardian","Path":"C:\\\\用户\\\\应用\\\\desktop-tools-guardian.exe","StartTime":null,"MainWindowTitle":null}]',
    );
    assert.equal(数组.length, 2);
    assert.equal(数组[0].pid, 11);
    assert.equal(数组[0].path, "C:\\用户\\应用\\desktop-tools.exe");
    assert.equal(数组[0].startTime, "2026-12-29T00:00:00.000Z");
    assert.equal(数组[1].name, "desktop-tools-guardian");
    assert.equal(数组[1].startTime, null);

    const 单对象 = 候选.解析进程输出('{"Id":21,"Name":"desktop-tools.exe","Path":null,"StartTime":null}');
    assert.equal(单对象.length, 1);
    assert.equal(单对象[0].pid, 21);
    assert.equal(单对象[0].path, null);

    const 成功 = 候选.查询进程默认({ 执行: () => ({ status: 0, stdout: '[{"Id":1,"Name":"desktop-tools","Path":"C:\\\\a.exe","StartTime":"x"}]', stderr: "" }) });
    assert.equal(成功.ok, true);
    assert.equal(成功.processes[0].pid, 1);

    const 非零 = 候选.查询进程默认({ 执行: () => ({ status: 3, stdout: "", stderr: "模拟错误" }) });
    assert.equal(非零.ok, false);
    assert.equal(非零.code, "process-query-failed");
    assert.match(非零.message, /模拟错误/);

    const 启动异常 = 候选.查询进程默认({ 执行: () => ({ status: null, stdout: "", stderr: "", error: new Error("命令不可用") }) });
    assert.equal(启动异常.ok, false);
    assert.equal(启动异常.code, "process-query-failed");

    const 解析失败 = 候选.查询进程默认({ 执行: () => ({ status: 0, stdout: "不是 JSON", stderr: "" }) });
    assert.equal(解析失败.ok, false);
    assert.equal(解析失败.code, "process-parse-failed");
});

test("运行实例分类覆盖无实例、同哈希、旧哈希 hash mismatch 与不完整配对", () => {
    const { 根 } = 建夹具({ 主内容: "NEW-MAIN", 守护内容: "NEW-GUARD" });
    const 构建 = 候选.读取构建身份(根);
    const 暂存 = 候选.确保暂存(根, 构建, { 环境: 测试环境(根) });
    assert.equal(暂存.ok, true);
    const 暂存主 = 暂存.files.main.path;
    const 暂存守 = 暂存.files.guardian.path;

    const 无实例 = 候选.评估实例状态([], 构建, 暂存);
    assert.equal(无实例.state, "none");
    assert.equal(候选.启动策略(无实例).action, "launch");

    const 同哈希 = 候选.补充进程身份(
        [
            { pid: 101, name: "desktop-tools", path: 暂存主, startTime: "2026-12-29T00:00:00.000Z", mainWindowTitle: null },
            { pid: 102, name: "desktop-tools-guardian", path: 暂存守, startTime: "2026-12-29T00:00:01.000Z", mainWindowTitle: null },
        ],
        构建,
    );
    const 同哈希分类 = 候选.评估实例状态(同哈希, 构建, 暂存);
    assert.equal(同哈希分类.state, "same-running");
    assert.equal(同哈希分类.hashMismatch, false);
    assert.equal(候选.启动策略(同哈希分类).action, "reuse");

    const 旧目录 = join(根, "build", "tmp", "old-exe");
    mkdirSync(旧目录, { recursive: true });
    const 旧主 = join(旧目录, "desktop-tools.exe");
    const 旧守 = join(旧目录, "desktop-tools-guardian.exe");
    writeFileSync(旧主, "OLD-MAIN");
    writeFileSync(旧守, "OLD-GUARD");
    const 旧哈希进程 = 候选.补充进程身份(
        [
            { pid: 201, name: "desktop-tools", path: 旧主, startTime: "2026-12-28T00:00:00.000Z", mainWindowTitle: null },
            { pid: 202, name: "desktop-tools-guardian", path: 旧守, startTime: "2026-12-28T00:00:01.000Z", mainWindowTitle: null },
        ],
        构建,
    );
    assert.equal(旧哈希进程[0].matchesBuild, false);
    assert.equal(旧哈希进程[0].issue, "hash-mismatch");
    const 旧哈希分类 = 候选.评估实例状态(旧哈希进程, 构建, 暂存);
    assert.equal(旧哈希分类.state, "hash-mismatch");
    assert.equal(旧哈希分类.hashMismatch, true);
    assert.match(旧哈希分类.message, /hash mismatch/);
    const 旧哈希策略 = 候选.启动策略(旧哈希分类);
    assert.equal(旧哈希策略.action, "block");
    assert.equal(旧哈希策略.code, "hash-mismatch");
    assert.equal(旧哈希策略.exitCode, 1);

    const 缺守护分类 = 候选.评估实例状态(同哈希.filter((进程) => 进程.role === "main"), 构建, 暂存);
    assert.equal(缺守护分类.state, "main-without-guardian");
    assert.equal(候选.启动策略(缺守护分类).code, "inconsistent-instances");

    const 仅守护分类 = 候选.评估实例状态(同哈希.filter((进程) => 进程.role === "guardian"), 构建, 暂存);
    assert.equal(仅守护分类.state, "guardian-only");
    assert.equal(候选.启动策略(仅守护分类).action, "block");

    const 未知哈希进程 = 候选.补充进程身份([{ pid: 301, name: "desktop-tools", path: join(根, "不存在.exe"), startTime: null, mainWindowTitle: null }], 构建);
    assert.equal(未知哈希进程[0].matchesBuild, null);
    assert.equal(候选.评估实例状态(未知哈希进程, 构建, 暂存).state, "hash-unknown");
    assert.equal(候选.启动策略(候选.评估实例状态(未知哈希进程, 构建, 暂存)).code, "hash-unknown");
});

test("启动无实例：从暂存目录启动、传轨迹绝对路径、就绪后才写状态文件", async () => {
    const { 根 } = 建夹具();
    const { 依赖, 记录 } = 启动依赖(根);
    const 结果 = await 候选.执行启动({ 根, trace: "trace-sub/native.jsonl", env: { KEEP: "1" } }, 依赖);
    assert.equal(结果.ok, true);
    assert.equal(结果.code, "launched");
    assert.equal(结果.exitCode, 0);
    assert.equal(记录.启动次数, 1);
    assert.equal(记录.等待次数, 1);
    assert.equal(记录.等待时状态文件存在, false); // 等待就绪期间还没有写状态文件。
    assert.equal(记录.启动规格.exe, 结果.staged.files.main.path);
    assert.equal(记录.启动规格.cwd, 结果.staged.dir);
    assert.deepEqual(记录.启动规格.args, []);
    assert.equal(记录.启动规格.env.KEEP, "1");
    const 轨迹 = 记录.启动规格.env[候选.轨迹环境变量];
    assert.equal(isAbsolute(轨迹), true);
    assert.equal(轨迹, join(根, "build", "tmp", "trace-sub", "native.jsonl"));
    assert.equal(记录.等待参数.主PID, 4242);
    assert.equal(记录.等待参数.日志目录, 依赖.日志目录);

    assert.equal(existsSync(候选.状态文件路径(根)), true);
    const 状态 = 候选.读状态文件(根);
    assert.equal(状态.exists, true);
    assert.equal(状态.content.schema, "desktop-tools/native-candidate-state@1");
    assert.equal(状态.content.candidateHash, 结果.build.candidateHash);
    assert.equal(状态.content.main.pid, 4242);
    assert.equal(状态.content.main.path, 记录.启动规格.exe);
    assert.equal(状态.content.guardian[0].pid, 4243);
    assert.equal(状态.content.trace, 轨迹);
});

test("启动同哈希已运行：幂等报告，不启动第二份也不改写状态文件", async () => {
    const { 根 } = 建夹具();
    const 构建 = 候选.读取构建身份(根);
    const 暂存 = 候选.确保暂存(根, 构建, { 环境: 测试环境(根) });
    const { 依赖, 记录 } = 启动依赖(根, {
        读取进程: () =>
            进程快照([
                { pid: 101, name: "desktop-tools", path: 暂存.files.main.path },
                { pid: 102, name: "desktop-tools-guardian", path: 暂存.files.guardian.path },
            ]),
    });
    const 结果 = await 候选.执行启动({ 根, trace: true }, 依赖);
    assert.equal(结果.ok, true);
    assert.equal(结果.code, "already-running");
    assert.equal(结果.exitCode, 0);
    assert.match(结果.message, /同哈希/);
    assert.match(结果.message, /PID=101/);
    assert.equal(记录.启动次数, 0);
    assert.equal(记录.等待次数, 0);
    assert.equal(existsSync(候选.状态文件路径(根)), false);
});

test("启动旧哈希运行：报告 hash mismatch 并阻止，不启动也不结束现有进程", async () => {
    const { 根 } = 建夹具({ 主内容: "NEW-MAIN", 守护内容: "NEW-GUARD" });
    const 构建 = 候选.读取构建身份(根);
    const 旧目录 = join(根, "build", "tmp", "old-exe");
    mkdirSync(旧目录, { recursive: true });
    const 旧主 = join(旧目录, "desktop-tools.exe");
    const 旧守 = join(旧目录, "desktop-tools-guardian.exe");
    writeFileSync(旧主, "OLD-MAIN");
    writeFileSync(旧守, "OLD-GUARD");
    const { 依赖, 记录 } = 启动依赖(根, {
        读取进程: () =>
            进程快照([
                { pid: 201, name: "desktop-tools", path: 旧主 },
                { pid: 202, name: "desktop-tools-guardian", path: 旧守 },
            ]),
    });
    const 结果 = await 候选.执行启动({ 根 }, 依赖);
    assert.equal(结果.ok, false);
    assert.equal(结果.code, "hash-mismatch");
    assert.equal(结果.exitCode, 1);
    assert.equal(结果.hashMismatch, true);
    assert.match(结果.message, /hash mismatch/);
    assert.equal(结果.staged, null); // 阻止发生在暂存复制之前。
    assert.equal(existsSync(候选.暂存目录(构建, 测试环境(根))), false);
    assert.equal(记录.启动次数, 0);
    assert.equal(记录.等待次数, 0);
    assert.equal(existsSync(候选.状态文件路径(根)), false);
    assert.equal(existsSync(旧主), true); // 不删除、不结束用户旧实例。
});

test("启动拒绝越界轨迹参数且不启动候选", async () => {
    const { 根 } = 建夹具();
    const { 依赖, 记录 } = 启动依赖(根);
    const 结果 = await 候选.执行启动({ 根, trace: "../outside.jsonl" }, 依赖);
    assert.equal(结果.ok, false);
    assert.equal(结果.code, "invalid-trace-path");
    assert.equal(结果.exitCode, 2);
    assert.equal(记录.启动次数, 0);
    assert.equal(记录.等待次数, 0);
    assert.equal(existsSync(候选.状态文件路径(根)), false);
    assert.equal(existsSync(join(根, "localappdata", "TIAmo", "DesktopTools", "candidates")), false); // 参数错误发生在暂存之前。
});

test("启动未就绪分类：主进程立即退出、缺 guardian、缺接管证据、启动失败均不写状态文件", async () => {
    const 失败情况 = [
        { 代码: "main-exited", 结果: { ok: false, code: "main-exited", message: "主进程立即退出（退出码 7）" } },
        { 代码: "missing-guardian", 结果: { ok: false, code: "missing-guardian", message: "缺少 guardian 进程，未就绪" } },
        { 代码: "missing-takeover", 结果: { ok: false, code: "missing-takeover", message: "未见接管完成证据" } },
    ];
    for (const 情况 of 失败情况) {
        const { 根 } = 建夹具();
        const { 依赖, 记录 } = 启动依赖(根, { 等待就绪: async () => 情况.结果 });
        const 结果 = await 候选.执行启动({ 根 }, 依赖);
        assert.equal(结果.ok, false, 情况.代码);
        assert.equal(结果.code, 情况.代码);
        assert.equal(结果.exitCode, 1);
        assert.equal(记录.启动次数, 1);
        assert.equal(结果.stateFile, null);
        assert.equal(existsSync(候选.状态文件路径(根)), false, `${情况.代码} 不应写状态文件`);
    }

    const { 根: 启动失败根 } = 建夹具();
    const { 依赖: 启动失败依赖, 记录: 启动失败记录 } = 启动依赖(启动失败根, {
        启动进程: () => ({ ok: false, pid: null, exitState: () => ({ exited: true, code: null, signal: null, error: "模拟启动失败" }), error: "模拟启动失败" }),
    });
    const 启动失败 = await 候选.执行启动({ 根: 启动失败根 }, 启动失败依赖);
    assert.equal(启动失败.ok, false);
    assert.equal(启动失败.code, "spawn-failed");
    assert.equal(启动失败.exitCode, 1);
    assert.equal(启动失败记录.等待次数, 0);
    assert.equal(existsSync(候选.状态文件路径(启动失败根)), false);
});

test("就绪快照判定区分立即退出、缺进程、缺 guardian、缺接管与就绪", () => {
    const 主 = { pid: 1, path: "C:/a/desktop-tools.exe" };
    const 守护 = [{ pid: 2, path: "C:/a/desktop-tools-guardian.exe" }];
    assert.equal(候选.评估就绪快照({ 主进程: 主, 守护进程: 守护, 接管证据: true, 退出状态: { exited: true, code: 7 } }).code, "main-exited");
    assert.equal(候选.评估就绪快照({ 主进程: null, 守护进程: [], 接管证据: false, 退出状态: { exited: false } }).code, "main-not-running");
    assert.equal(候选.评估就绪快照({ 主进程: 主, 守护进程: [], 接管证据: true, 退出状态: { exited: false } }).code, "missing-guardian");
    assert.equal(候选.评估就绪快照({ 主进程: 主, 守护进程: 守护, 接管证据: false, 退出状态: { exited: false } }).code, "missing-takeover");
    const 就绪 = 候选.评估就绪快照({ 主进程: 主, 守护进程: 守护, 接管证据: true, 退出状态: { exited: false } });
    assert.equal(就绪.ok, true);
    assert.equal(就绪.code, "ready");
    assert.match(就绪.message, /PID=1/);
});

test("状态输出构建/暂存/进程/实例/状态文件事实，旧哈希明确 hash mismatch", () => {
    const { 根 } = 建夹具({ 主内容: "NEW-MAIN", 守护内容: "NEW-GUARD" });
    const 环境 = 测试环境(根);
    const 构建 = 候选.读取构建身份(根);
    const 暂存 = 候选.确保暂存(根, 构建, { 环境 });
    const 旧目录 = join(根, "build", "tmp", "old-exe");
    mkdirSync(旧目录, { recursive: true });
    const 旧主 = join(旧目录, "desktop-tools.exe");
    writeFileSync(旧主, "OLD-MAIN");

    const 旧实例状态 = 候选.执行状态({ 根 }, {
        环境,
        读取进程: () => 进程快照([{ pid: 201, name: "desktop-tools", path: 旧主 }]),
    });
    assert.equal(旧实例状态.ok, true);
    assert.equal(旧实例状态.exitCode, 0);
    assert.equal(旧实例状态.build.files.main.sha256, 构建.files.main.sha256);
    assert.equal(旧实例状态.build.files.main.size, Buffer.byteLength("NEW-MAIN"));
    assert.ok(旧实例状态.build.files.main.mtime);
    assert.equal(旧实例状态.staged.filesMatch, true);
    assert.equal(旧实例状态.instance.state, "hash-mismatch");
    assert.equal(旧实例状态.instance.hashMismatch, true);
    assert.match(旧实例状态.instance.message, /hash mismatch/);
    assert.equal(旧实例状态.processes[0].matchesBuild, false);
    assert.equal(旧实例状态.stateFile.exists, false);
    const 文本 = 候选.格式化状态(旧实例状态);
    assert.match(文本, /hash mismatch/);
    assert.match(文本, /\[实例\]/);
    assert.match(文本, /sha256=/);

    const 同实例状态 = 候选.执行状态({ 根 }, {
        环境,
        读取进程: () =>
            进程快照([
                { pid: 101, name: "desktop-tools", path: 暂存.files.main.path },
                { pid: 102, name: "desktop-tools-guardian", path: 暂存.files.guardian.path },
            ]),
    });
    assert.equal(同实例状态.instance.state, "same-running");
    assert.equal(同实例状态.instance.hashMismatch, false);

    const 查询失败 = 候选.执行状态({ 根 }, {
        环境,
        读取进程: () => ({ ok: false, code: "process-query-failed", message: "模拟查询失败", processes: [] }),
    });
    assert.equal(查询失败.ok, false);
    assert.equal(查询失败.exitCode, 1);
    assert.equal(查询失败.code, "process-query-failed");

    const 空根 = 建夹具({ 建制品: false });
    const 无构建 = 候选.执行状态({ 根: 空根.根 }, { 环境: 测试环境(空根.根), 读取进程: () => 进程快照([]) });
    assert.equal(无构建.ok, false);
    assert.equal(无构建.code, "source-missing");
    assert.equal(无构建.build.ok, false);
    assert.equal(无构建.instance.state, "build-unavailable");
});

test("轨迹路径必须落在 build/tmp 且为 .jsonl，默认自动命名", () => {
    const 根 = 仓库根;
    const 时间 = new Date("2026-12-29T03:04:05.000Z");
    const 默认 = 候选.解析轨迹(true, 根, 时间);
    assert.equal(默认.ok, true);
    assert.equal(isAbsolute(默认.path), true);
    assert.equal(默认.path, join(根, "build", "tmp", "native-layer-trace-2026-12-29T03-04-05-000Z.jsonl"));

    const 相对 = 候选.解析轨迹("native/trace.jsonl", 根, 时间);
    assert.equal(相对.ok, true);
    assert.equal(相对.path, join(根, "build", "tmp", "native", "trace.jsonl"));

    const 绝对 = 候选.解析轨迹(join(根, "build", "tmp", "x.jsonl"), 根, 时间);
    assert.equal(绝对.ok, true);
    assert.equal(绝对.path, join(根, "build", "tmp", "x.jsonl"));

    const 越界 = 候选.解析轨迹(join(根, "build", "x.jsonl"), 根, 时间);
    assert.equal(越界.ok, false);
    assert.equal(越界.code, "invalid-trace-path");

    const 上跳 = 候选.解析轨迹("../x.jsonl", 根, 时间);
    assert.equal(上跳.ok, false);

    const 后缀错误 = 候选.解析轨迹("trace.log", 根, 时间);
    assert.equal(后缀错误.ok, false);
    assert.equal(后缀错误.code, "invalid-trace-path");
});

test("接管日志证据只认启动基线之后的新增标记", () => {
    const { 根 } = 建夹具();
    const 目录 = join(根, "build", "tmp", "logs");
    mkdirSync(目录, { recursive: true });
    const 旧日志 = join(目录, "2026-12-28.log");
    writeFileSync(旧日志, `${候选.接管日志标记}\n`);
    const 基线 = 候选.记录日志基线(目录);
    assert.equal(候选.查找接管证据(目录, 基线), false); // 旧标记不算本次接管。

    writeFileSync(旧日志, `${候选.接管日志标记}\n`, { flag: "a" });
    assert.equal(候选.查找接管证据(目录, 基线), true); // 旧日志的追加段出现标记即算本次接管。

    const 新日志 = join(目录, "2026-12-29.log");
    writeFileSync(新日志, `普通日志\n${候选.接管日志标记}\n`);
    const 新基线 = 候选.记录日志基线(目录);
    writeFileSync(新日志, "普通日志\n", { flag: "a" });
    assert.equal(候选.查找接管证据(目录, 新基线), false);
});

test("命令行解析与人类格式化不启动真实候选", () => {
    assert.equal(候选.解析命令行([]).ok, false);
    assert.equal(候选.解析命令行(["status"]).options.command, "status");
    assert.equal(候选.解析命令行(["stage", "--json"]).options.json, true);
    assert.equal(候选.解析命令行(["launch", "--trace"]).options.trace, true);
    assert.equal(候选.解析命令行(["launch", "--trace", "x.jsonl"]).options.trace, "x.jsonl");
    assert.equal(候选.解析命令行(["launch", "--trace=x.jsonl", "--timeout", "5000"]).options.timeoutMs, 5000);
    assert.equal(候选.解析命令行(["status", "--trace"]).ok, false);
    assert.equal(候选.解析命令行(["launch", "--timeout", "-1"]).ok, false);
    assert.equal(候选.解析命令行(["unknown"]).ok, false);
    assert.equal(候选.解析命令行(["--help"]).help, true);
    assert.match(候选.用法文本, /%LOCALAPPDATA%\\TIAmo\\DesktopTools\\candidates\\<组合哈希>\\release/);
    assert.match(候选.用法文本, /状态文件仍写 build\/tmp\/native-candidate-state\.json/);
    assert.doesNotMatch(候选.用法文本, /build\/tmp\/native-candidate</);

    const 启动文本 = 候选.格式化启动({
        instance: { message: "无运行实例" },
        launch: { pid: 4242, exe: "C:/x/desktop-tools.exe", cwd: "C:/x", trace: "C:/tmp/trace.jsonl" },
        readiness: { message: "已就绪：主程序 PID=4242，守护 PID=4243" },
        stateFile: "C:/tmp/state.json",
        message: "启动成功并就绪",
    });
    assert.match(启动文本, /DESKTOP_NATIVE_LAYER_TRACE=C:\/tmp\/trace\.jsonl/);
    assert.match(启动文本, /状态文件/);
});
