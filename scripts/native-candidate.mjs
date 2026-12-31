// 受管候选启动与制品身份状态：把 release 两可执行文件按哈希暂存到普通用户目录，检查运行实例身份，仅在无实例时从暂存目录启动并确认接管就绪。
import { spawn, spawnSync } from "node:child_process"; // 进程查询与候选启动。
import { createHash, randomBytes } from "node:crypto"; // 制品哈希与唯一临时文件名。
import { closeSync, copyFileSync, existsSync, mkdirSync, openSync, readFileSync, readSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs"; // 只读制品与写入本轮暂存/状态文件。
import { dirname, isAbsolute, join, relative, resolve } from "node:path"; // 仓库根与路径归属判断。
import { fileURLToPath } from "node:url"; // 当前模块路径。

export const 仓库根 = resolve(dirname(fileURLToPath(import.meta.url)), ".."); // scripts/ 的上一级即工作树根。

// release 制品与轨迹环境变量约定。
export const 制品名 = { main: "desktop-tools.exe", guardian: "desktop-tools-guardian.exe" }; // 两个受管制品的文件名。
export const 轨迹环境变量 = "DESKTOP_NATIVE_LAYER_TRACE"; // 原生层级轨迹路径开关，由其他模块消费。
export const 接管日志标记 = "原生接管：Explorer 桌面项目已隐藏，guardian 已就绪"; // 主进程接管完成时写入日志的稳定标记。
export const 暂存清单名 = "candidate.json"; // 暂存目录内的身份清单文件名。
export const 默认启动超时毫秒 = 30000; // 覆盖日志 10 秒刷新间隔的默认等待上限。

// 构建产物与暂存位置。
export function 构建源目录(根 = 仓库根) {
    return join(根, "build", "target", "release");
}
// 普通用户候选根目录：位于工作区外，避免 build/tmp 的低完整性标签导致候选启动被拒绝。
export function 候选根目录(环境 = process.env) {
    const 本地 = 环境?.LOCALAPPDATA; // Windows 当前用户本地应用数据根目录。
    if (!本地 || !isAbsolute(本地)) return null;
    return join(本地, "TIAmo", "DesktopTools", "candidates");
}
export function 状态文件路径(根 = 仓库根) {
    return join(根, "build", "tmp", "native-candidate-state.json");
}

// 计算文件 SHA-256；读取失败时向上抛出，由调用方分类。
export function 计算文件哈希(路径) {
    return createHash("sha256").update(readFileSync(路径)).digest("hex");
}

// 读取单个制品身份：存在性、哈希、大小与修改时间都来自当前磁盘事实。
export function 读取制品身份(路径, 读取哈希 = 计算文件哈希) {
    try {
        const 信息 = statSync(路径); // 文件大小与修改时间。
        const 哈希 = 读取哈希(路径); // 内容哈希，供身份比较。
        return { path: 路径, exists: true, sha256: 哈希, size: 信息.size, mtime: 信息.mtime.toISOString() };
    } catch (错误) {
        return { path: 路径, exists: existsSync(路径), sha256: null, size: null, mtime: null, error: 错误.message };
    }
}

// 读取当前 release 两制品身份并计算组合哈希；任一缺失或不可读时标记失败分类。
export function 读取构建身份(根 = 仓库根, 依赖 = {}) {
    const 读取哈希 = 依赖.读取哈希 ?? 计算文件哈希; // 测试可替换哈希读取。
    const 源目录 = 构建源目录(根); // 只读源构建目录。
    const 主 = 读取制品身份(join(源目录, 制品名.main), 读取哈希); // 主程序制品。
    const 守护 = 读取制品身份(join(源目录, 制品名.guardian), 读取哈希); // 守护进程制品。
    const 文件 = { main: 主, guardian: 守护 }; // 统一键名供后续比较。
    const 缺失 = [主, 守护].filter((项) => !项.exists); // 不存在的制品。
    const 不可读 = [主, 守护].filter((项) => 项.exists && !项.sha256); // 存在但无法读取的制品。
    const ok = 缺失.length === 0 && 不可读.length === 0; // 两制品都可用才算构建身份有效。
    const candidateHash = ok ? createHash("sha256").update(`${主.sha256}:${守护.sha256}`).digest("hex") : null; // 两制品哈希的组合身份。
    const code = ok ? null : 缺失.length > 0 ? "source-missing" : "source-unreadable"; // 失败分类。
    const message = ok
        ? `构建制品：主程序 ${主.sha256}（${主.size} 字节），守护 ${守护.sha256}（${守护.size} 字节）`
        : 缺失.length > 0
          ? `缺少 release 制品：${缺失.map((项) => 项.path).join("、")}`
          : `release 制品不可读：${不可读.map((项) => `${项.path}（${项.error ?? "未知原因"}）`).join("、")}`;
    return { ok, code, message, sourceDir: 源目录, files: 文件, candidateHash };
}

// 由两制品组合哈希推导暂存 release 目录；哈希变化自然落到新目录，不覆盖旧哈希副本。
export function 暂存目录(构建, 环境 = process.env) {
    const 根 = 候选根目录(环境); // 普通用户目录，不落在工作区 build 下。
    if (!根 || !构建?.candidateHash) return null;
    return join(根, 构建.candidateHash, "release");
}

// 只读检查暂存目录当前状态，不创建、不覆盖任何文件。
export function 检查暂存(根, 构建, 依赖 = {}) {
    const 读取哈希 = 依赖.读取哈希 ?? 计算文件哈希; // 副本哈希读取。
    const 环境 = 依赖.环境 ?? process.env; // 候选根目录解析环境，测试可注入。
    if (!构建.ok) return { exists: false, dir: null, manifestPath: null, files: null, filesMatch: false, manifest: null, manifestMatches: false };
    const 目录 = 暂存目录(构建, 环境); // 当前构建对应的普通用户候选目录。
    if (!目录) return { exists: false, dir: null, manifestPath: null, files: null, filesMatch: false, manifest: null, manifestMatches: false, error: "无法确定普通用户候选目录：LOCALAPPDATA 缺失或不是绝对路径" };
    const 清单路径 = join(目录, 暂存清单名); // 目录内身份清单。
    const 主 = 读取制品身份(join(目录, 制品名.main), 读取哈希); // 暂存主程序。
    const 守护 = 读取制品身份(join(目录, 制品名.guardian), 读取哈希); // 暂存守护进程。
    const 文件 = { main: 主, guardian: 守护 }; // 统一键名。
    const filesMatch = 主.sha256 === 构建.files.main.sha256 && 守护.sha256 === 构建.files.guardian.sha256; // 两个副本都与当前构建一致。
    let 清单 = null; // 清单内容，解析失败保持 null。
    if (existsSync(清单路径)) {
        try {
            清单 = JSON.parse(readFileSync(清单路径, "utf8"));
        } catch {
            清单 = null;
        }
    }
    const manifestMatches = Boolean(
        清单 && 清单.schema === "desktop-tools/native-candidate@1" && 清单.candidateHash === 构建.candidateHash && 清单.files?.main?.sha256 === 构建.files.main.sha256 && 清单.files?.guardian?.sha256 === 构建.files.guardian.sha256,
    ); // 清单也必须指向同一组合身份。
    return { exists: existsSync(目录), dir: 目录, manifestPath: 清单路径, files: 文件, filesMatch, manifest: 清单, manifestMatches };
}

// 原子写文本文件：先写同目录唯一临时名，再重命名替换，避免留下半截清单或状态文件。
function 原子写文件(路径, 文本) {
    const 临时 = `${路径}.${process.pid}.${randomBytes(4).toString("hex")}.tmp`; // 与目标同目录保证重命名同卷。
    writeFileSync(临时, 文本, "utf8");
    try {
        renameSync(临时, 路径);
    } catch (错误) {
        try {
            rmSync(临时, { force: true });
        } catch {}
        throw 错误;
    }
}

// 暂存两制品到普通用户目录的哈希子目录：复用已一致副本，否则复制到临时名、逐个复核哈希后落位并写清单。
export function 确保暂存(根, 构建, 依赖 = {}) {
    const 读取哈希 = 依赖.读取哈希 ?? 计算文件哈希; // 读取副本与复验源文件。
    const 复制文件 = 依赖.复制文件 ?? ((来源, 目标) => copyFileSync(来源, 目标)); // 测试可模拟复制失败。
    const 写清单 = 依赖.写清单 ?? 原子写文件; // 测试可模拟清单写入失败。
    const 环境 = 依赖.环境 ?? process.env; // 候选根目录解析环境，测试可注入。
    if (!构建.ok) return { ok: false, code: 构建.code ?? "source-missing", message: `暂存失败：${构建.message}`, dir: null, manifestPath: null, files: null, candidateHash: null, reused: false };

    const 目录 = 暂存目录(构建, 环境); // 当前构建对应的普通用户候选目录。
    if (!目录) {
        return { ok: false, code: "candidate-root-unavailable", message: "暂存失败：无法确定普通用户候选目录（LOCALAPPDATA 缺失或不是绝对路径），不退回工作区 build/tmp", dir: null, manifestPath: null, files: null, candidateHash: 构建.candidateHash, reused: false };
    }
    const 清单路径 = join(目录, 暂存清单名); // 身份清单路径。
    const 现有 = 检查暂存(根, 构建, { 读取哈希, 环境 }); // 已有副本是否可直接复用。
    if (现有.exists && 现有.filesMatch && 现有.manifestMatches) {
        return { ok: true, code: "reused", message: `暂存副本已存在且与当前构建一致：${现有.dir}`, dir: 现有.dir, manifestPath: 现有.manifestPath, files: 现有.files, candidateHash: 构建.candidateHash, reused: true };
    }

    try {
        mkdirSync(目录, { recursive: true });
    } catch (错误) {
        return { ok: false, code: "stage-dir-failed", message: `暂存失败：无法创建目录 ${目录}：${错误.message}`, dir: 目录, manifestPath: 清单路径, files: null, candidateHash: 构建.candidateHash, reused: false };
    }

    const 当前源 = 读取构建身份(根, { 读取哈希 }); // 复制前复验源文件未在读取身份后变化。
    if (!当前源.ok) return { ok: false, code: 当前源.code, message: `暂存失败：${当前源.message}`, dir: 目录, manifestPath: 清单路径, files: null, candidateHash: 构建.candidateHash, reused: false };
    if (当前源.candidateHash !== 构建.candidateHash) {
        return { ok: false, code: "source-changed", message: `暂存失败：读取身份后源制品已变化（原 ${构建.candidateHash.slice(0, 16)} → 现 ${当前源.candidateHash.slice(0, 16)}），请重新运行`, dir: 目录, manifestPath: 清单路径, files: null, candidateHash: 构建.candidateHash, reused: false };
    }

    for (const role of ["main", "guardian"]) {
        const 源路径 = 构建.files[role].path; // 该角色的源文件。
        const 目标路径 = join(目录, 制品名[role]); // 暂存目录内的正式副本名。
        const 临时路径 = join(目录, `${制品名[role]}.${process.pid}.${randomBytes(4).toString("hex")}.tmp`); // 校验前先写临时名。
        try {
            复制文件(源路径, 临时路径);
        } catch (错误) {
            try {
                rmSync(临时路径, { force: true });
            } catch {}
            return { ok: false, code: "copy-failed", message: `暂存失败：复制 ${制品名[role]} 出错：${错误.message}`, dir: 目录, manifestPath: 清单路径, files: null, candidateHash: 构建.candidateHash, reused: false };
        }
        let 副本哈希 = null; // 副本复算的哈希。
        try {
            副本哈希 = 读取哈希(临时路径);
        } catch (错误) {
            try {
                rmSync(临时路径, { force: true });
            } catch {}
            return { ok: false, code: "stage-verify-failed", message: `暂存失败：无法复算 ${制品名[role]} 副本哈希：${错误.message}`, dir: 目录, manifestPath: 清单路径, files: null, candidateHash: 构建.candidateHash, reused: false };
        }
        if (副本哈希 !== 构建.files[role].sha256) {
            let 现源哈希 = null; // 区分复制损坏与源文件在复制期间变化。
            try {
                现源哈希 = 读取哈希(源路径);
            } catch {}
            try {
                rmSync(临时路径, { force: true });
            } catch {}
            const 原因是源变化 = 现源哈希 !== null && 现源哈希 !== 构建.files[role].sha256; // 源哈希已变则归为源变化。
            return {
                ok: false,
                code: 原因是源变化 ? "source-changed" : "copy-hash-mismatch",
                message: 原因是源变化
                    ? `暂存失败：复制期间源制品 ${制品名[role]} 已变化`
                    : `暂存失败：${制品名[role]} 副本哈希与源制品不一致（期望 ${构建.files[role].sha256}，实际 ${副本哈希}）`,
                dir: 目录,
                manifestPath: 清单路径,
                files: null,
                candidateHash: 构建.candidateHash,
                reused: false,
            };
        }
        try {
            renameSync(临时路径, 目标路径);
        } catch (错误) {
            try {
                rmSync(临时路径, { force: true });
            } catch {}
            return { ok: false, code: "rename-failed", message: `暂存失败：落位 ${制品名[role]} 出错：${错误.message}`, dir: 目录, manifestPath: 清单路径, files: null, candidateHash: 构建.candidateHash, reused: false };
        }
    }

    const 复核 = 检查暂存(根, 构建, { 读取哈希, 环境 }); // 落位后整体复核副本哈希。
    if (!复核.filesMatch) {
        return { ok: false, code: "stage-verify-failed", message: `暂存失败：落位后副本与构建身份不一致`, dir: 目录, manifestPath: 清单路径, files: 复核.files, candidateHash: 构建.candidateHash, reused: false };
    }

    const 清单 = {
        schema: "desktop-tools/native-candidate@1",
        candidateHash: 构建.candidateHash,
        sourceDir: 构建.sourceDir,
        files: {
            main: { name: 制品名.main, sha256: 构建.files.main.sha256, size: 构建.files.main.size },
            guardian: { name: 制品名.guardian, sha256: 构建.files.guardian.sha256, size: 构建.files.guardian.size },
        },
    }; // 暂存清单记录源身份与两制品哈希，不记录 ACL 或其他环境状态。
    try {
        写清单(清单路径, `${JSON.stringify(清单, null, 2)}\n`);
    } catch (错误) {
        return { ok: false, code: "manifest-write-failed", message: `暂存失败：写入暂存清单出错：${错误.message}`, dir: 目录, manifestPath: 清单路径, files: 复核.files, candidateHash: 构建.candidateHash, reused: false };
    }

    return {
        ok: true,
        code: 现有.exists ? "restaged" : "staged",
        message: `已暂存两制品到 ${目录}，副本哈希已复核；源构建目录未修改`,
        dir: 目录,
        manifestPath: 清单路径,
        files: 复核.files,
        candidateHash: 构建.candidateHash,
        reused: false,
    };
}

// stage 子命令：读取身份、暂存并输出结果。
export function 执行暂存(选项 = {}, 依赖 = {}) {
    const 根 = 选项.根 ?? 仓库根; // 工作树根。
    const 环境 = 依赖.环境 ?? 选项.候选环境 ?? process.env; // 普通用户候选目录解析环境。
    const 构建 = (依赖.读取构建身份 ?? (() => 读取构建身份(根, 依赖)))(根); // 当前 release 身份。
    if (!构建.ok) return { ok: false, code: 构建.code, exitCode: 1, message: `暂存失败：${构建.message}`, build: 构建, staged: null, candidateRoot: 候选根目录(环境) };
    const 暂存 = 确保暂存(根, 构建, { ...依赖, 环境 }); // 执行暂存；失败时保留已分类原因。
    return { ok: 暂存.ok, code: 暂存.code, exitCode: 暂存.ok ? 0 : 1, message: 暂存.message, build: 构建, staged: 暂存 };
}

// PowerShell 进程查询：只读 PID、名称、路径、启动时间与窗口标题，不使用会挂起的 wmic/CIM。
export const 进程查询脚本 = [
    '$ErrorActionPreference = "SilentlyContinue"',
    "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8",
    '$items = @(Get-Process -Name "desktop-tools","desktop-tools-guardian" -ErrorAction SilentlyContinue | ForEach-Object {',
    "    $p = $_",
    "    $path = $null; try { $path = $p.Path } catch {}",
    "    $start = $null; try { $start = $p.StartTime.ToUniversalTime().ToString(\"o\") } catch {}",
    "    $title = $null; try { $title = $p.MainWindowTitle } catch {}",
    "    [pscustomobject]@{ Id = [int]$p.Id; Name = [string]$p.ProcessName; Path = $path; StartTime = $start; MainWindowTitle = $title }",
    "})",
    "[Console]::Out.Write((ConvertTo-Json -InputObject $items -Compress -Depth 3))",
].join("\n"); // 经 -Command 传入 PowerShell，避免本地化文本解析。

// 解析 PowerShell JSON 输出；兼容空输出、单个对象、BOM 与中文路径。
export function 解析进程输出(文本) {
    const 内容 = String(文本 ?? "").replace(/^\uFEFF/, "").trim(); // 去掉 BOM 与首尾空白。
    if (内容 === "") return [];
    const 值 = JSON.parse(内容); // 非 JSON 输出由调用方分类为解析失败。
    const 列表 = Array.isArray(值) ? 值 : 值 && typeof 值 === "object" ? [值] : [];
    return 列表
        .map((项) => ({
            pid: Number(项.Id ?? 项.pid),
            name: String(项.Name ?? 项.name ?? ""),
            path: typeof (项.Path ?? 项.path) === "string" ? (项.Path ?? 项.path) : null,
            startTime: typeof (项.StartTime ?? 项.startTime) === "string" ? (项.StartTime ?? 项.startTime) : null,
            mainWindowTitle: typeof (项.MainWindowTitle ?? 项.mainWindowTitle) === "string" ? (项.MainWindowTitle ?? 项.mainWindowTitle) : null,
        }))
        .filter((项) => Number.isFinite(项.pid) && 项.name !== ""); // 过滤缺少关键身份的条目。
}

// 默认进程查询适配器；执行函数可注入以便测试失败分类。
export function 查询进程默认(依赖 = {}) {
    const 命令 = 依赖.命令 ?? "powershell.exe"; // Windows 自带 PowerShell。
    const 执行 =
        依赖.执行 ??
        ((程序, 参数, 选项) =>
            spawnSync(程序, 参数, 选项)); // 注入点：返回 {status, stdout, stderr, error}。
    let 结果;
    try {
        结果 = 执行(命令, ["-NoProfile", "-NonInteractive", "-Command", 进程查询脚本], { encoding: "utf8", windowsHide: true, timeout: 依赖.超时毫秒 ?? 15000 });
    } catch (错误) {
        return { ok: false, code: "process-query-failed", message: `进程查询失败：${错误.message}`, processes: [] };
    }
    if (结果.error) return { ok: false, code: "process-query-failed", message: `进程查询失败：${结果.error.message}`, processes: [] };
    if (结果.status !== 0) return { ok: false, code: "process-query-failed", message: `进程查询失败（退出码 ${结果.status}）：${String(结果.stderr ?? "").trim()}`, processes: [] };
    try {
        return { ok: true, code: null, message: "", processes: 解析进程输出(结果.stdout) };
    } catch (错误) {
        return { ok: false, code: "process-parse-failed", message: `进程查询输出解析失败：${错误.message}`, processes: [] };
    }
}

// 由进程名识别角色；Get-Process 名称不含 .exe，仍兼容带扩展名的输入。
export function 进程角色(名称) {
    const 规范 = String(名称 ?? "").toLowerCase().replace(/\.exe$/, ""); // 统一小写并去掉可选扩展名。
    if (规范 === "desktop-tools") return "main";
    if (规范 === "desktop-tools-guardian") return "guardian";
    return "other";
}

// 为每个进程读取可执行文件哈希，并和当前构建对应制品比较。
export function 补充进程身份(进程列表 = [], 构建, 依赖 = {}) {
    const 读取哈希 = 依赖.读取哈希 ?? 计算文件哈希; // 运行中 exe 的哈希读取。
    return 进程列表
        .map((进程) => {
            const role = 进程角色(进程.name); // 主程序或守护。
            if (role === "other") return null; // 只保留两个受管程序。
            const expected = 构建?.ok ? 构建.files?.[role]?.sha256 ?? null : null; // 当前构建对应期望哈希。
            let sha256 = null; // 运行 exe 的内容哈希。
            let issue = null; // 身份异常分类。
            if (!进程.path) issue = "missing-path";
            else if (!existsSync(进程.path)) issue = "path-missing";
            else {
                try {
                    sha256 = 读取哈希(进程.path);
                } catch {
                    issue = "hash-unreadable";
                }
            }
            let matchesBuild = null; // 三态：true 一致、false hash mismatch、null 无法判断。
            if (sha256 !== null && expected !== null) matchesBuild = sha256.toLowerCase() === expected.toLowerCase();
            if (matchesBuild === false) issue = "hash-mismatch";
            else if (matchesBuild === true) issue = null;
            return { ...进程, role, sha256, expectedSha256: expected, matchesBuild, issue };
        })
        .filter(Boolean);
}

// 生成进程摘要文本，供人类输出与错误信息复用。
export function 进程摘要(进程列表 = []) {
    return 进程列表.map((进程) => `${进程.role === "main" ? "主程序" : "守护"} PID=${进程.pid} 路径=${进程.path ?? "未知"}`).join("；"); // 按角色与 PID 列出。
}

// 评估当前运行实例：无实例、同哈希运行、旧哈希 hash mismatch、哈希未知或缺少配对进程。
export function 评估实例状态(进程列表 = [], 构建, 暂存 = null) {
    const 主程序 = 进程列表.filter((进程) => 进程.role === "main"); // 主程序实例。
    const 守护 = 进程列表.filter((进程) => 进程.role === "guardian"); // 守护实例。
    const 基础 = { main: 主程序, guardian: 守护, hashMismatch: false, blocked: false }; // 共同返回字段。
    if (!构建?.ok) {
        return { ...基础, state: "build-unavailable", blocked: true, message: `构建制品不可用，无法判定运行实例身份：${构建?.message ?? "未读取到构建身份"}` };
    }
    const 不一致 = 进程列表.filter((进程) => 进程.matchesBuild === false); // 运行 exe 与构建哈希不同。
    if (不一致.length > 0) {
        const 细节 = 不一致.map((进程) => `${进程.role === "main" ? "主程序" : "守护"} PID=${进程.pid} 运行哈希=${进程.sha256} 期望哈希=${进程.expectedSha256}`).join("；"); // 列出每个不一致实例。
        return { ...基础, state: "hash-mismatch", blocked: true, hashMismatch: true, message: `hash mismatch：运行实例与当前构建不一致（${细节}）` };
    }
    const 未知 = 进程列表.filter((进程) => 进程.matchesBuild === null); // 路径缺失或哈希不可读。
    if (未知.length > 0) {
        return { ...基础, state: "hash-unknown", blocked: true, message: `无法确认运行实例哈希：${进程摘要(未知)}（${未知.map((进程) => 进程.issue ?? "未知原因").join("、")}）` };
    }
    if (主程序.length === 0 && 守护.length === 0) {
        return { ...基础, state: "none", message: "无运行实例" };
    }
    if (主程序.length > 0 && 守护.length > 0) {
        return { ...基础, state: "same-running", message: `同哈希已运行：${进程摘要(主程序)}；${进程摘要(守护)}` };
    }
    if (主程序.length > 0) {
        return { ...基础, state: "main-without-guardian", blocked: true, message: `运行实例缺少 guardian，不视为就绪：${进程摘要(主程序)}` };
    }
    return { ...基础, state: "guardian-only", blocked: true, message: `仅存在 guardian，运行实例不完整：${进程摘要(守护)}` };
}

// 由实例分类决定启动动作：无实例才启动；同哈希幂等；旧哈希/不一致/未知哈希一律阻止且不结束进程。
export function 启动策略(分类) {
    if (分类.state === "none") return { action: "launch", code: "launch", exitCode: 0, message: "无运行实例，允许从暂存目录启动" };
    if (分类.state === "same-running") return { action: "reuse", code: "already-running", exitCode: 0, message: `${分类.message}（幂等，不再启动第二份）` };
    if (分类.state === "hash-mismatch") return { action: "block", code: "hash-mismatch", exitCode: 1, message: 分类.message };
    if (分类.state === "hash-unknown") return { action: "block", code: "hash-unknown", exitCode: 1, message: 分类.message };
    if (分类.state === "build-unavailable") return { action: "block", code: "build-unavailable", exitCode: 1, message: 分类.message };
    return { action: "block", code: "inconsistent-instances", exitCode: 1, message: 分类.message };
}

// 解析 --trace 取值：省略时在 build/tmp 下生成带时间戳的绝对 jsonl 路径；显式值也必须在 build/tmp 内。
export function 解析轨迹(参数值, 根 = 仓库根, 现在 = new Date()) {
    const 临时根 = join(根, "build", "tmp"); // 轨迹只写入本轮 build/tmp。
    if (参数值 === true || 参数值 === undefined || 参数值 === null) {
        const 时间戳 = 现在.toISOString().replace(/[:.]/g, "-"); // 文件名使用 UTC 时间戳避免冒号。
        return { ok: true, path: resolve(临时根, `native-layer-trace-${时间戳}.jsonl`), message: "使用默认轨迹路径" };
    }
    const 文本 = String(参数值).trim(); // 显式路径去空白。
    if (文本 === "") return { ok: false, code: "invalid-trace-path", message: "--trace 需要 build/tmp 下的 .jsonl 路径，或省略以使用默认路径" };
    if (!文本.toLowerCase().endsWith(".jsonl")) return { ok: false, code: "invalid-trace-path", message: "--trace 路径必须以 .jsonl 结尾" };
    const 目标 = isAbsolute(文本) ? resolve(文本) : resolve(临时根, 文本); // 相对路径按 build/tmp 解析。
    const 相对 = relative(临时根, 目标); // 判断是否仍位于 build/tmp 内。
    if (相对 === "" || 相对.startsWith("..") || isAbsolute(相对)) return { ok: false, code: "invalid-trace-path", message: `--trace 路径必须位于 ${临时根} 内` };
    return { ok: true, path: 目标, message: "使用显式轨迹路径" };
}

// 默认用户日志目录：%LOCALAPPDATA%\TIAmo\DesktopTools。
export function 日志目录(环境 = process.env) {
    const 根 = 环境.LOCALAPPDATA; // Windows 当前用户本地应用数据目录。
    if (!根 || !isAbsolute(根)) return null;
    return join(根, "TIAmo", "DesktopTools");
}

// 记录启动前各日志文件大小基线，后续只读取新增内容，避免把上一轮的接管标记误当本次成功。
export function 记录日志基线(目录) {
    const 基线 = {}; // 路径到启动前字节数。
    if (!目录) return 基线;
    try {
        for (const 名称 of readdirSync(目录)) {
            if (!名称.toLowerCase().endsWith(".log")) continue;
            const 路径 = join(目录, 名称);
            try {
                基线[路径] = statSync(路径).size;
            } catch {}
        }
    } catch {}
    return 基线;
}

// 在日志目录中查找基线之后新增的接管完成标记；文件新建、追加、截断后重写都能处理。
export function 查找接管证据(目录, 基线 = {}) {
    if (!目录) return false;
    let 名称列表 = [];
    try {
        名称列表 = readdirSync(目录).filter((名称) => 名称.toLowerCase().endsWith(".log"));
    } catch {
        return false;
    }
    for (const 名称 of 名称列表) {
        const 路径 = join(目录, 名称);
        try {
            const 信息 = statSync(路径);
            let 起点 = Number.isFinite(基线[路径]) ? 基线[路径] : 0; // 基线缺失视为新文件从 0 读取。
            if (信息.size < 起点) 起点 = 0; // 文件被截断或轮转时从新文件头读取。
            if (信息.size <= 起点) continue;
            const 长度 = 信息.size - 起点;
            const 缓冲 = Buffer.alloc(长度);
            const 句柄 = openSync(路径, "r");
            try {
                readSync(句柄, 缓冲, 0, 长度, 起点);
            } finally {
                closeSync(句柄);
            }
            if (缓冲.toString("utf8").includes(接管日志标记)) return true;
        } catch {}
    }
    return false;
}

// 就绪快照判定：主进程立即退出、缺少 guardian 或未见接管完成证据都不算成功。
export function 评估就绪快照(快照) {
    const 退出 = 快照.退出状态 ?? { exited: false }; // 主进程退出信息。
    if (退出.exited) return { ok: false, code: "main-exited", message: `主进程立即退出（退出码 ${退出.code ?? 退出.signal ?? "未知"}${退出.error ? `，${退出.error}` : ""}）` };
    if (快照.进程查询错误) return { ok: false, code: "process-query-failed", message: 快照.进程查询错误 };
    if (!快照.主进程) return { ok: false, code: "main-not-running", message: "主进程不在运行列表中" };
    if (!快照.守护进程 || 快照.守护进程.length === 0) return { ok: false, code: "missing-guardian", message: "缺少 guardian 进程，未就绪" };
    if (!快照.接管证据) return { ok: false, code: "missing-takeover", message: `未见接管完成证据（日志缺少“${接管日志标记}”）` };
    return { ok: true, code: "ready", message: `已就绪：主程序 PID=${快照.主进程.pid}，守护 PID=${快照.守护进程.map((进程) => 进程.pid).join(",")}` };
}

// 判断两个路径是否指向同一文件；Windows 大小写不敏感。
function 同路径(左, 右) {
    if (!左 || !右) return false;
    return resolve(左).toLowerCase() === resolve(右).toLowerCase();
}

// 有界等待启动就绪：轮询进程身份与新增接管日志，不使用无限等待。
export async function 等待就绪(参数, 依赖 = {}) {
    const 延时 = 依赖.延时 ?? ((毫秒) => new Promise((完成) => setTimeout(完成, 毫秒))); // 测试可注入零延时。
    const 时钟 = 依赖.现在 ?? (() => Date.now()); // 单调推进的截止判断。
    const 读取进程 = 参数.读取进程 ?? (() => 查询进程默认()); // 进程查询注入点。
    const 查找证据 = 依赖.查找接管证据 ?? 查找接管证据; // 日志证据读取。
    const 日志根 = 参数.日志目录 ?? 日志目录(); // 默认当前用户日志目录。
    const 超时毫秒 = Number.isFinite(参数.超时毫秒) ? 参数.超时毫秒 : 默认启动超时毫秒; // 等待上限。
    const 轮询毫秒 = Number.isFinite(参数.轮询毫秒) ? 参数.轮询毫秒 : 500; // 轮询间隔。
    const 截止 = 时钟() + 超时毫秒; // 截止时刻。
    const 守护路径 = 参数.暂存?.files?.guardian?.path ?? null; // 必须来自本次暂存目录的守护进程。
    let 最后 = null; // 最后一次判定结果。
    for (;;) {
        const 退出状态 = 参数.退出状态?.() ?? { exited: false }; // 主进程是否已退出。
        const 查询 = 读取进程(); // 当前进程快照。
        let 主进程 = null; // 本次启动的主程序。
        let 守护进程 = []; // 本次启动的守护进程。
        if (查询.ok) {
            const 标注 = 补充进程身份(查询.processes, 参数.构建, { 读取哈希: 依赖.读取哈希 }); // 附带运行 exe 哈希。
            主进程 = 标注.find((进程) => 进程.role === "main" && 进程.pid === 参数.主PID) ?? null;
            守护进程 = 标注.filter((进程) => 进程.role === "guardian" && (!守护路径 || 同路径(进程.path, 守护路径))); // 只认暂存目录内 guardian。
        }
        const 接管证据 = 查找证据(日志根, 参数.日志基线 ?? {}); // 只看启动前基线之后的新增日志。
        最后 = 评估就绪快照({ 主进程, 守护进程, 接管证据, 退出状态, 进程查询错误: 查询.ok ? null : 查询.message });
        if (最后.ok) return { ...最后, mainProcess: 主进程, guardians: 守护进程, timedOut: false };
        if (时钟() >= 截止) return { ...最后, mainProcess: 主进程, guardians: 守护进程, timedOut: true };
        await 延时(轮询毫秒);
    }
}

// 默认启动适配器：从暂存目录启动主程序，独立进程组且不继承控制台，父命令退出后仍可运行。
export function 启动进程默认(规格) {
    let 子进程;
    try {
        子进程 = spawn(规格.exe, 规格.args ?? [], { cwd: 规格.cwd, env: 规格.env, stdio: "ignore", detached: true, windowsHide: true });
    } catch (错误) {
        return { ok: false, pid: null, exitState: () => ({ exited: true, code: null, signal: null, error: 错误.message }), error: 错误.message };
    }
    let 已退出 = false; // 子进程退出事件状态。
    let 退出码 = null; // 退出码。
    let 信号 = null; // 终止信号。
    let 启动错误 = null; // 启动错误消息。
    子进程.on("exit", (码, 信号值) => {
        已退出 = true;
        退出码 = 码;
        信号 = 信号值;
    });
    子进程.on("error", (错误) => {
        已退出 = true;
        启动错误 = 错误.message;
    });
    if (typeof 子进程.unref === "function") {
        try {
            子进程.unref(); // 不阻止启动器命令退出。
        } catch {}
    }
    return {
        ok: Boolean(子进程.pid),
        pid: 子进程.pid ?? null,
        exitState: () => ({ exited: 已退出, code: 退出码, signal: 信号, error: 启动错误 }),
        error: 启动错误,
    };
}

// 读写启动状态文件；只有启动并确认就绪后才写入。
export function 写状态文件(根, 内容) {
    const 路径 = 状态文件路径(根); // build/tmp/native-candidate-state.json。
    mkdirSync(dirname(路径), { recursive: true });
    原子写文件(路径, `${JSON.stringify(内容, null, 2)}\n`);
    return 路径;
}

// 只读状态文件；不存在或解析失败都作为事实报告，不抛错。
export function 读状态文件(根 = 仓库根) {
    const 路径 = 状态文件路径(根); // 固定状态文件位置。
    if (!existsSync(路径)) return { exists: false, path: 路径, content: null };
    try {
        return { exists: true, path: 路径, content: JSON.parse(readFileSync(路径, "utf8")) };
    } catch (错误) {
        return { exists: true, path: 路径, content: null, error: `状态文件解析失败：${错误.message}` };
    }
}

// 状态查询：给出构建制品、暂存副本、运行进程、实例结论与状态文件事实。
export function 执行状态(选项 = {}, 依赖 = {}) {
    const 根 = 选项.根 ?? 仓库根; // 工作树根。
    const 读取哈希 = 依赖.读取哈希 ?? 计算文件哈希; // 哈希读取注入点。
    const 环境 = 依赖.环境 ?? 选项.候选环境 ?? process.env; // 普通用户候选目录解析环境。
    const 构建 = (依赖.读取构建身份 ?? (() => 读取构建身份(根, { 读取哈希 })))(根); // 当前 release 身份。
    const 暂存 = 构建.ok ? 检查暂存(根, 构建, { 读取哈希, 环境 }) : null; // 只读检查暂存副本，不复制。
    const 查询 = (依赖.读取进程 ?? (() => 查询进程默认()))(); // 当前进程快照。
    const 标注 = 补充进程身份(查询.processes ?? [], 构建, { 读取哈希 }); // 运行 exe 哈希与构建比较。
    const 分类 = 评估实例状态(标注, 构建, 暂存); // 实例状态结论。
    const 状态 = (依赖.读状态文件 ?? (() => 读状态文件(根)))(); // 最近一次成功启动记录。
    const ok = Boolean(构建.ok && 查询.ok); // 构建与进程事实都读到才算查询成功。
    const code = !构建.ok ? 构建.code : !查询.ok ? 查询.code : "status"; // 查询失败分类。
    const message = !构建.ok ? 构建.message : !查询.ok ? 查询.message : 分类.message; // 主要结论。
    return {
        ok,
        code,
        exitCode: ok ? 0 : 1,
        message,
        build: 构建,
        staged: 暂存,
        processes: 标注,
        instance: 分类,
        stateFile: 状态,
        processQuery: { ok: 查询.ok, code: 查询.code ?? null, message: 查询.message ?? "" },
    };
}

// 启动候选：先查运行实例，旧哈希阻止、同哈希幂等；无实例时暂存并从暂存目录启动，确认 guardian 与接管后才写状态文件。
export async function 执行启动(选项 = {}, 依赖 = {}) {
    const 根 = 选项.根 ?? 仓库根; // 工作树根。
    const 读取哈希 = 依赖.读取哈希 ?? 计算文件哈希; // 哈希读取注入点。
    const 候选环境 = 依赖.环境 ?? 选项.候选环境 ?? process.env; // 普通用户候选目录解析环境。
    const 时钟 = 依赖.现在 ?? (() => new Date()); // 可注入时钟，便于测试确定时间。
    const 构建 = (依赖.读取构建身份 ?? (() => 读取构建身份(根, { 读取哈希 })))(根); // release 身份。
    if (!构建.ok) return { ok: false, code: 构建.code, exitCode: 1, message: `启动失败：${构建.message}`, build: 构建, staged: null, instance: null, stateFile: null };

    const 查询前 = (依赖.读取进程 ?? (() => 查询进程默认()))(); // 先检查运行实例，再决定是否暂存/启动。
    if (!查询前.ok) return { ok: false, code: "process-query-failed", exitCode: 1, message: `启动失败：无法确认运行实例：${查询前.message}`, build: 构建, staged: null, instance: null, stateFile: null, processes: [] };
    const 标注前 = 补充进程身份(查询前.processes, 构建, { 读取哈希 }); // 启动前实例哈希。
    const 分类前 = 评估实例状态(标注前, 构建, null); // 实例状态。
    const 策略 = 启动策略(分类前); // 启动/复用/阻止决策。
    if (策略.action === "reuse") {
        return { ok: true, code: "already-running", exitCode: 0, message: 策略.message, build: 构建, staged: null, instance: 分类前, processes: 标注前, stateFile: null };
    }
    if (策略.action !== "launch") {
        return {
            ok: false,
            code: 策略.code,
            exitCode: 1,
            message: `启动被阻止：${策略.message}`,
            hashMismatch: 分类前.state === "hash-mismatch",
            build: 构建,
            staged: null,
            instance: 分类前,
            processes: 标注前,
            stateFile: null,
        };
    }

    let 轨迹 = null; // 本次传给候选的轨迹文件绝对路径。
    if (选项.trace !== undefined && 选项.trace !== false && 选项.trace !== null) {
        const 解析 = 解析轨迹(选项.trace, 根, 时钟()); // 校验并规范化轨迹路径。
        if (!解析.ok) return { ok: false, code: 解析.code, exitCode: 2, message: 解析.message, build: 构建, staged: null, instance: 分类前, stateFile: null };
        轨迹 = 解析.path;
    }

    const 暂存 = (依赖.确保暂存 ?? ((当前构建) => 确保暂存(根, 当前构建, { ...依赖, 环境: 候选环境 })))(构建); // 无运行实例时才保证暂存副本并复核哈希。
    if (!暂存.ok) return { ok: false, code: 暂存.code, exitCode: 1, message: `启动失败：${暂存.message}`, build: 构建, staged: 暂存, instance: 分类前, stateFile: null };
    if (轨迹) {
        try {
            mkdirSync(dirname(轨迹), { recursive: true }); // 轨迹父目录不存在时先创建，仍只落在 build/tmp。
        } catch (错误) {
            return { ok: false, code: "trace-dir-failed", exitCode: 2, message: `无法创建轨迹目录：${错误.message}`, build: 构建, staged: 暂存, instance: 分类前, stateFile: null };
        }
    }

    const 日志根 = 依赖.日志目录 ?? 日志目录(); // 当前用户日志目录。
    const 日志基线 = (依赖.记录日志基线 ?? (() => 记录日志基线(日志根)))(); // 启动前日志大小基线。
    const 环境 = { ...(选项.env ?? process.env) }; // 保留调用方环境。
    if (轨迹) 环境[轨迹环境变量] = 轨迹; // --trace 传入原生层级轨迹绝对路径。
    const 规格 = { exe: 暂存.files.main.path, args: [], cwd: 暂存.dir, env: 环境 }; // 启动暂存目录内的主程序。
    const 启动时间 = 时钟().getTime(); // 本次启动时刻，用于状态文件与就绪判定。
    const 启动 = (依赖.启动进程 ?? 启动进程默认)(规格); // 启动进程适配器。
    if (!启动.ok) {
        return { ok: false, code: "spawn-failed", exitCode: 1, message: `启动失败：${启动.error ?? "未能创建进程"}`, build: 构建, staged: 暂存, instance: 分类前, trace: 轨迹, launch: { pid: null, exe: 规格.exe, cwd: 规格.cwd, trace: 轨迹 }, stateFile: null };
    }

    const 就绪参数 = {
        主PID: 启动.pid,
        退出状态: 启动.exitState,
        启动时间,
        日志基线,
        日志目录: 日志根,
        超时毫秒: 选项.timeoutMs ?? 默认启动超时毫秒,
        轮询毫秒: 选项.pollMs ?? 500,
        根,
        构建,
        暂存,
        读取进程: 依赖.读取进程,
    }; // 默认等待所需上下文。
    const 就绪 = await (依赖.等待就绪 ?? ((参数) => 等待就绪(参数, 依赖)))(就绪参数, 依赖); // 等待主进程、guardian 与接管证据。
    if (!就绪.ok) {
        return {
            ok: false,
            code: 就绪.code,
            exitCode: 1,
            message: `启动未就绪：${就绪.message}`,
            build: 构建,
            staged: 暂存,
            instance: 分类前,
            trace: 轨迹,
            launch: { pid: 启动.pid, exe: 规格.exe, cwd: 规格.cwd, trace: 轨迹 },
            readiness: 就绪,
            stateFile: null,
        };
    }

    const 守护进程 = 就绪.guardians ?? 就绪.守护进程 ?? []; // 就绪时确认的 guardian。
    const 状态内容 = {
        schema: "desktop-tools/native-candidate-state@1",
        candidateHash: 构建.candidateHash,
        stagedDir: 暂存.dir,
        main: { pid: 启动.pid, path: 规格.exe, sha256: 构建.files.main.sha256 },
        guardian: 守护进程.map((进程) => ({ pid: 进程.pid, path: 进程.path ?? null, sha256: 进程.sha256 ?? 构建.files.guardian.sha256, startTime: 进程.startTime ?? null })),
        launchedAt: new Date(启动时间).toISOString(),
        trace: 轨迹,
    }; // 成功启动事实：只在确认就绪后生成。
    let 状态路径;
    try {
        状态路径 = (依赖.写状态文件 ?? (() => 写状态文件(根, 状态内容)))();
    } catch (错误) {
        return {
            ok: false,
            code: "state-write-failed",
            exitCode: 1,
            message: `已启动并确认就绪，但状态文件写入失败：${错误.message}`,
            build: 构建,
            staged: 暂存,
            instance: 分类前,
            trace: 轨迹,
            launch: { pid: 启动.pid, exe: 规格.exe, cwd: 规格.cwd, trace: 轨迹 },
            readiness: 就绪,
            stateFile: null,
        };
    }

    return {
        ok: true,
        code: "launched",
        exitCode: 0,
        message: `启动成功并就绪：${就绪.message}；状态文件 ${状态路径}`,
        build: 构建,
        staged: 暂存,
        instance: 分类前,
        processes: 标注前,
        trace: 轨迹,
        launch: { pid: 启动.pid, exe: 规格.exe, cwd: 规格.cwd, trace: 轨迹 },
        readiness: 就绪,
        stateFile: 状态路径,
    };
}

// 命令行用法文本。
export const 用法文本 = `用法：
  node scripts/native-candidate.mjs status [--json]
  node scripts/native-candidate.mjs stage [--json]
  node scripts/native-candidate.mjs launch [--trace[=路径.jsonl]] [--timeout 毫秒] [--json]

说明：
  stage   把 build/target/release 的 desktop-tools.exe 与 desktop-tools-guardian.exe 按哈希复制到
          普通用户目录 %LOCALAPPDATA%\\TIAmo\\DesktopTools\\candidates\\<组合哈希>\\release
          并逐个复核副本哈希；不修改源构建目录 ACL，也不把候选放回带低完整性标签的 build/tmp。
  launch  先检查运行实例：无实例时从暂存目录启动；同哈希已运行幂等报告；旧哈希运行报告
          hash mismatch 并拒绝，不结束任何现有进程。确认 guardian 与接管日志后才写状态文件。
  status  输出构建制品哈希/大小/修改时间、运行进程身份与是否和构建一致、暂存副本和状态文件事实。
  状态文件仍写 build/tmp/native-candidate-state.json；--trace 设置 DESKTOP_NATIVE_LAYER_TRACE 为
  build/tmp 下的绝对 .jsonl 路径，不带值时自动命名。
  --timeout 启动就绪等待上限（毫秒，默认 ${默认启动超时毫秒}）。
退出码：0 成功（含同哈希幂等）；1 阻止/失败/未就绪；2 用法或参数错误。`;

// 解析命令行参数：命令必须在首位，仅 launch 接受 --trace/--timeout。
export function 解析命令行(参数列表 = []) {
    const 选项 = { command: null, json: false, trace: undefined, timeoutMs: 默认启动超时毫秒 }; // 默认值。
    if (参数列表.length === 0) return { ok: false, code: "usage", message: "缺少子命令（stage、launch 或 status）", options: 选项 };
    if (参数列表[0] === "--help" || 参数列表[0] === "-h") return { ok: true, help: true, options: 选项 };
    const 命令 = 参数列表[0]; // 首个参数是子命令。
    if (!["stage", "launch", "status"].includes(命令)) return { ok: false, code: "usage", message: `未知子命令：${命令}`, options: 选项 };
    选项.command = 命令;
    for (let 索引 = 1; 索引 < 参数列表.length; 索引 += 1) {
        const 参数 = 参数列表[索引]; // 当前参数。
        if (参数 === "--help" || 参数 === "-h") return { ok: true, help: true, options: 选项 };
        if (参数 === "--json") {
            选项.json = true;
            continue;
        }
        if (参数 === "--trace" || 参数.startsWith("--trace=")) {
            if (命令 !== "launch") return { ok: false, code: "usage", message: "--trace 只适用于 launch", options: 选项 };
            if (参数.startsWith("--trace=")) {
                const 值 = 参数.slice("--trace=".length); // --trace=值 形式。
                if (值.trim() === "") return { ok: false, code: "usage", message: "--trace 不能为空；省略值由启动器自动命名", options: 选项 };
                选项.trace = 值;
                continue;
            }
            const 下一个 = 参数列表[索引 + 1]; // 可选的下一个路径值。
            if (下一个 !== undefined && !下一个.startsWith("-")) {
                选项.trace = 下一个;
                索引 += 1;
            } else {
                选项.trace = true; // 不带值，由解析轨迹生成默认路径。
            }
            continue;
        }
        if (参数 === "--timeout" || 参数.startsWith("--timeout=")) {
            if (命令 !== "launch") return { ok: false, code: "usage", message: "--timeout 只适用于 launch", options: 选项 };
            let 文本; // 超时毫秒文本。
            if (参数.startsWith("--timeout=")) 文本 = 参数.slice("--timeout=".length);
            else {
                文本 = 参数列表[索引 + 1];
                if (文本 === undefined) return { ok: false, code: "usage", message: "--timeout 缺少毫秒数", options: 选项 };
                索引 += 1;
            }
            const 毫秒 = Number(文本); // 解析正整数毫秒。
            if (!Number.isInteger(毫秒) || 毫秒 <= 0 || 毫秒 > 600000) return { ok: false, code: "usage", message: "--timeout 需要 1 到 600000 之间的整数毫秒", options: 选项 };
            选项.timeoutMs = 毫秒;
            continue;
        }
        return { ok: false, code: "usage", message: `未知参数：${参数}`, options: 选项 };
    }
    return { ok: true, help: false, options: 选项 };
}

// 格式化制品身份行，状态与暂存命令共用。
function 制品行(角色名, 制品) {
    if (!制品) return `[制品] ${角色名}：无`;
    if (!制品.exists) return `[制品] ${角色名}：${制品.path}（缺失）`;
    return `[制品] ${角色名}：${制品.path}\n        sha256=${制品.sha256 ?? "不可读"} size=${制品.size ?? "未知"} mtime=${制品.mtime ?? "未知"}`;
}

// 格式化进程与实例行，确保旧哈希时明确出现 hash mismatch。
function 进程行(进程) {
    const 角色名 = 进程.role === "main" ? "主程序" : "守护"; // 中文角色名。
    const 一致 =
        进程.matchesBuild === true
            ? "与构建一致"
            : 进程.matchesBuild === false
              ? `hash mismatch（运行=${进程.sha256}，期望=${进程.expectedSha256}）`
              : `无法判断（${进程.issue ?? "哈希不可读"}）`; // 三态文本。
    return `[进程] ${角色名} PID=${进程.pid} 路径=${进程.path ?? "未知"} 启动时间=${进程.startTime ?? "未知"} sha256=${进程.sha256 ?? "未知"} ${一致}`;
}

// 状态文件摘要行。
function 状态文件行(状态) {
    if (!状态?.exists) return `[状态文件] ${状态?.path ?? ""}（不存在）`;
    const 内容 = 状态.content;
    if (!内容) return `[状态文件] ${状态.path}（${状态.error ?? "内容无效"}）`;
    return `[状态文件] ${状态.path}：启动于 ${内容.launchedAt ?? "未知"}，主程序 PID=${内容.main?.pid ?? "未知"}，守护 PID=${(内容.guardian ?? []).map((项) => 项.pid).join(",") || "无"}，轨迹=${内容.trace ?? "未启用"}`;
}

// 人类可读状态输出。
export function 格式化状态(结果) {
    const 行 = [];
    行.push(`[构建] 源目录：${结果.build?.sourceDir ?? "未知"}`);
    行.push(制品行("主程序", 结果.build?.files?.main));
    行.push(制品行("守护", 结果.build?.files?.guardian));
    if (结果.staged) {
        if (!结果.staged.dir) {
            行.push(`[暂存] 无法确定普通用户候选目录：${结果.staged.error ?? "LOCALAPPDATA 不可用"}`);
        } else {
            const 暂存说明 = !结果.staged.exists ? "暂存目录不存在" : 结果.staged.filesMatch && 结果.staged.manifestMatches ? "副本与构建一致" : "副本与构建不一致或清单缺失";
            行.push(`[暂存] 目录：${结果.staged.dir}（${暂存说明}）`);
        }
    }
    if (!结果.processQuery.ok) 行.push(`[进程] 查询失败：${结果.processQuery.message}`);
    else if (结果.processes.length === 0) 行.push("[进程] 无 desktop-tools / desktop-tools-guardian 进程");
    else for (const 进程 of 结果.processes) 行.push(进程行(进程));
    行.push(`[实例] ${结果.instance.message}`);
    行.push(状态文件行(结果.stateFile));
    return 行.join("\n");
}

// 人类可读暂存输出。
export function 格式化暂存(结果) {
    const 行 = [];
    行.push(制品行("主程序", 结果.build?.files?.main));
    行.push(制品行("守护", 结果.build?.files?.guardian));
    if (结果.staged) {
        行.push(`[暂存] ${结果.ok ? "成功" : "失败"}（${结果.code}）：${结果.message}`);
        if (结果.staged.dir) 行.push(`[暂存] 目录：${结果.staged.dir}`);
        if (结果.staged.manifestPath) 行.push(`[暂存] 清单：${结果.staged.manifestPath}`);
    } else {
        行.push(`[暂存] 失败（${结果.code}）：${结果.message}`);
    }
    return 行.join("\n");
}

// 人类可读启动输出。
export function 格式化启动(结果) {
    const 行 = [];
    if (结果.instance) 行.push(`[实例] ${结果.instance.message}`);
    if (结果.launch) {
        if (结果.launch.pid) 行.push(`[启动] PID=${结果.launch.pid} 可执行文件=${结果.launch.exe} 工作目录=${结果.launch.cwd}`);
        if (结果.launch.trace) 行.push(`[轨迹] ${轨迹环境变量}=${结果.launch.trace}`);
    }
    if (结果.readiness) 行.push(`[就绪] ${结果.readiness.message}`);
    if (结果.stateFile) 行.push(`[状态文件] ${结果.stateFile}`);
    行.push(`[结果] ${结果.message}`);
    return 行.join("\n");
}

// 根据命令选择人类格式。
export function 格式化结果(命令, 结果) {
    if (命令 === "stage") return 格式化暂存(结果);
    if (命令 === "status") return 格式化状态(结果);
    return 格式化启动(结果);
}

// 只有直接运行本文件时才执行主流程，被测试 import 时不启动任何命令。
function 是入口() {
    return Boolean(process.argv[1]) && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
}

// CLI 主流程：解析参数、分发命令、输出 JSON 或人类可读文本，并返回对应退出码。
async function 主流程() {
    const 解析 = 解析命令行(process.argv.slice(2));
    if (!解析.ok) {
        console.error(`[用法] ${解析.message}\n${用法文本}`);
        process.exit(2);
    }
    if (解析.help) {
        console.log(用法文本);
        return;
    }
    const 选项 = { ...解析.options, 根: 仓库根 }; // 固定工作树根。
    const 结果 = 选项.command === "stage" ? 执行暂存(选项) : 选项.command === "status" ? 执行状态(选项) : await 执行启动(选项);
    if (选项.json) console.log(JSON.stringify(结果, null, 2));
    else console.log(格式化结果(选项.command, 结果));
    process.exit(结果.exitCode ?? (结果.ok ? 0 : 1));
}

if (是入口()) {
    主流程().catch((错误) => {
        console.error(`[环境] 执行失败：${错误.stack ?? 错误.message}`);
        process.exit(2);
    });
}
