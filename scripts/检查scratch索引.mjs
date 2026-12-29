// .scratch 索引与磁盘漂移检查：只读核对根索引、顶层目录、问题记录状态与本地链接。
// 只做结构核验，不判断语义上的完成度，也不删除、移动或改写任何文件。
// 检查边界：
// - 根索引只检查 .scratch/架构深化评审-索引.md 的本地链接与图片；外链只计数、不访问。
// - 顶层目录必须被该索引的有效本地链接覆盖；根目录不允许散落文件。
// - 问题记录仅识别顶层目录下的 问题.md（大小写不敏感）与 issues/issue 子目录中的 Markdown。
// - 问题记录的状态取自显式 Status/状态字段与含状态词的标题；其他方案稿与旧稿不要求状态，
//   只拦截显式状态字段中的已闭环表述。正文语义是否真的完成不在检查判断范围。
import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs"; // 只读文件系统探测。
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path"; // 路径解析与范围判断。
import { fileURLToPath } from "node:url"; // 判断脚本是否被直接运行。

// 根索引固定文件名；其余根文件视为散落项。
export const 索引文件名 = "架构深化评审-索引.md";
// 默认检查仓库下的 .scratch。
const 默认根 = resolve(process.cwd(), ".scratch");
// 需要联网或站点的外链：只计数，不跟随、不判为断链。
const 外链协议 = /^(?:https?:|mailto:|tel:|data:|ftp:|javascript:)/i;
// 问题记录允许的未闭环状态词（含“已实现待验收”这类等待验收的组合）。
const 未闭环状态 = /(?:待验收|待观察|待决策|已暂停|未修复|未闭环|未完成|未验收|未验证|未定位|未解决|未实施|未迁移|未确认|待验证|待确认|待处理|待实施|待决定|待复验|待人工|待补充|待继续|尚未验收|尚未修复|尚未完成|尚未验证|进行中|处理中|调研中|部分收口|\b(?:claimed|pending|open|todo)\b|\bin[- ]progress\b)/i;
// 明确已收口的状态词：即使同时写了“待验收”也必须报错。
const 已闭环状态 = /(?:已完成|已修复|已移除|已验收|已关闭|已解决|已删除|已实施|已废弃|已作废|已归档|已取消|已通过|已确认完成|已处理完|\b(?:resolved|completed|closed|fixed|removed|done)\b)/i;
// 发现类别的中文标签，便于人读输出。
const 类别标签 = {
    "missing-index": "缺少索引",
    "stray-root-entry": "根目录多余项",
    "unindexed-directory": "孤立目录",
    "broken-link": "失效链接",
    "out-of-scope-link": "越界链接",
    "missing-status": "缺少状态",
    "closed-status": "已闭环状态",
    "invalid-status": "非法状态",
};

// 路径是否落在给定根目录之外；根自身与子路径返回 false。
function 越界(相对路径) {
    return 相对路径 === ".." || 相对路径.startsWith(`..${sep}`) || isAbsolute(相对路径);
}

// 安全判断一个路径是否为目录；不跟随导致的异常按否处理。
function 是目录(绝对路径) {
    try {
        return statSync(绝对路径).isDirectory();
    } catch {
        return false;
    }
}

// 安全判断一个路径是否为文件。
function 是文件(绝对路径) {
    try {
        return statSync(绝对路径).isFile();
    } catch {
        return false;
    }
}

// 修复后的相对路径展示：统一用正斜杠，便于跨平台阅读。
function 展示相对路径(根, 绝对路径) {
    return relative(根, 绝对路径).split(sep).join("/");
}

// 解析一条 Markdown 链接或图片目标：外链跳过，越界绝对路径标出，其余解析为本地绝对路径。
function 解析链接目标(原始, 索引目录) {
    let 文本 = 原始.trim();
    if (文本.startsWith("<")) {
        const 闭括号 = 文本.indexOf(">");
        文本 = 闭括号 === -1 ? 文本.slice(1) : 文本.slice(1, 闭括号);
    } else {
        // 去掉 Markdown 链接后面的可选标题，只保留第一个空白前的目标。
        文本 = 文本.split(/\s+/)[0];
    }
    if (!文本 || 文本.startsWith("#")) return { 种类: "跳过" };
    if (文本.startsWith("//") || 外链协议.test(文本)) return { 种类: "外链" };
    if (/^file:/i.test(文本)) return { 种类: "越界", 显示: 文本 };
    // 锚点与查询不参与磁盘路径比较。
    const 去锚 = 文本.split("#")[0].split("?")[0];
    if (!去锚) return { 种类: "跳过" };
    let 解码;
    try {
        解码 = decodeURIComponent(去锚);
    } catch {
        解码 = 去锚;
    }
    if (/^[a-zA-Z]:[\\/]/.test(解码) || 解码.startsWith("/") || 解码.startsWith("\\")) {
        return { 种类: "越界", 显示: 解码 };
    }
    return { 种类: "本地", 目标: resolve(索引目录, 解码) };
}

// 匹配显式状态行，如“状态：待验收”“Status: 已实现待验收”“> **Status:** ...”。
function 匹配状态字段行(行) {
    const 匹配 = 行.match(/^\s*(?:>\s*)*(?:[-*+]\s+)?(?:\*\*)?(?:Status|状态)(?:\*\*)?\s*[:：]\s*(?:\*\*)?\s*(.*)$/i);
    return 匹配 ? 匹配[1].trim() : null;
}

// 提取所有显式状态字段行，返回行号与文本。
function 提取显式状态行(行集) {
    const 结果 = [];
    行集.forEach((行, 序号) => {
        const 文本 = 匹配状态字段行(行);
        if (文本 !== null) 结果.push({ 行号: 序号 + 1, 文本 });
    });
    return 结果;
}

// 提取问题记录的状态声明：显式状态字段、含状态词的标题、以及“## 状态”标题后的下一行值。
function 提取状态声明(行集) {
    const 声明 = [];
    for (let 序号 = 0; 序号 < 行集.length; 序号 += 1) {
        const 行 = 行集[序号];
        const 标题 = 行.match(/^(#{1,6})\s+(.+?)\s*$/);
        if (标题) {
            const 标题文本 = 标题[2].trim();
            const 标签匹配 = 标题文本.match(/^(?:\*\*)?(?:Status|状态)(?:\*\*)?\s*[:：]?\s*(.*)$/i);
            if (标签匹配) {
                // “## 状态：值”直接取值；“## 状态”则向下寻找第一行非空正文作为值。
                let 值 = 标签匹配[1].trim().replace(/\*\*$/, "").trim();
                let 行号 = 序号 + 1;
                if (!值) {
                    let 后续 = 序号 + 1;
                    while (后续 < 行集.length && 行集[后续].trim() === "") 后续 += 1;
                    if (后续 < 行集.length && !/^#{1,6}\s+/.test(行集[后续])) {
                        值 = 行集[后续].trim();
                        行号 = 后续 + 1;
                    }
                }
                声明.push({ 行号, 文本: 值 });
                continue;
            }
            // 标题本身包含状态词时同样算状态声明（例如“# 剩余项（未验收／未修复）”）。
            if (未闭环状态.test(标题文本) || 已闭环状态.test(标题文本)) {
                声明.push({ 行号: 序号 + 1, 文本: 标题文本 });
            }
            continue;
        }
        const 字段文本 = 匹配状态字段行(行);
        if (字段文本 !== null) 声明.push({ 行号: 序号 + 1, 文本: 字段文本 });
    }
    return 声明;
}

// 收集某个顶层目录下的问题记录：直接子项的 问题.md（忽略大小写）与 issues/issue 子目录内的 Markdown。
function 收集问题记录(根, 顶层目录) {
    const 结果 = [];
    const 目录绝对 = join(根, 顶层目录);
    const 递归收集 = (当前目录) => {
        for (const 项 of readdirSync(当前目录, { withFileTypes: true })) {
            const 绝对 = join(当前目录, 项.name);
            if (是目录(绝对)) {
                递归收集(绝对);
            } else if (是文件(绝对) && 项.name.toLowerCase().endsWith(".md")) {
                结果.push(绝对);
            }
        }
    };
    for (const 项 of readdirSync(目录绝对, { withFileTypes: true })) {
        const 绝对 = join(目录绝对, 项.name);
        if (是目录(绝对)) {
            if (/^issues?$/i.test(项.name)) 递归收集(绝对);
        } else if (项.name.toLowerCase() === "问题.md") {
            结果.push(绝对);
        }
    }
    return 结果;
}

// 递归收集目录下全部 Markdown，用于检查非问题记录是否残留显式已闭环状态。
function 收集全部Markdown(当前目录, 结果) {
    for (const 项 of readdirSync(当前目录, { withFileTypes: true })) {
        const 绝对 = join(当前目录, 项.name);
        if (是目录(绝对)) {
            收集全部Markdown(绝对, 结果);
        } else if (是文件(绝对) && 项.name.toLowerCase().endsWith(".md")) {
            结果.push(绝对);
        }
    }
    return 结果;
}

// 执行完整只读检查；根目录不存在或不可读时抛出运行错误，由命令行转换为退出码 2。
export function 检查scratch索引(根 = 默认根) {
    const 输入根 = resolve(根);
    if (!existsSync(输入根)) throw new Error(`找不到目录：${输入根}`);
    if (!是目录(输入根)) throw new Error(`不是目录：${输入根}`);
    const 实际根 = realpathSync(输入根);
    const 发现 = [];
    const 统计 = { directories: 0, localLinks: 0, externalLinks: 0, images: 0, problemRecords: 0, markdownFiles: 0 };

    // 先枚举根目录：只接受固定索引文件与顶层目录，其余文件属于散落项。
    const 根项列表 = readdirSync(实际根, { withFileTypes: true }).sort((左, 右) => 左.name.localeCompare(右.name, "zh"));
    const 顶层目录 = [];
    for (const 项 of 根项列表) {
        const 绝对 = join(实际根, 项.name);
        if (项.name === 索引文件名 && 是文件(绝对)) continue;
        if (是目录(绝对)) {
            顶层目录.push(项.name);
            continue;
        }
        发现.push({
            code: "stray-root-entry",
            path: 项.name,
            line: null,
            message: `根目录只允许 ${索引文件名} 与顶层问题目录，发现多余项：${项.name}`,
        });
    }
    顶层目录.sort((左, 右) => 左.localeCompare(右, "zh"));
    统计.directories = 顶层目录.length;

    const 索引路径 = join(实际根, 索引文件名);
    const 索引存在 = 是文件(索引路径);
    const 已覆盖目录 = new Set();
    if (!索引存在) {
        发现.push({
            code: "missing-index",
            path: 索引文件名,
            line: null,
            message: `缺少根索引：${索引文件名}`,
        });
    } else {
        const 索引行集 = readFileSync(索引路径, "utf8").split(/\r?\n/);
        for (let 序号 = 0; 序号 < 索引行集.length; 序号 += 1) {
            const 行 = 索引行集[序号];
            for (const 匹配 of 行.matchAll(/(!?)\[([^\]]*)\]\(([^)]+)\)/g)) {
                const 是图片 = 匹配[1] === "!";
                const 原始 = 匹配[3];
                const 解析 = 解析链接目标(原始, 实际根);
                if (解析.种类 === "跳过") continue;
                if (解析.种类 === "外链") {
                    统计.externalLinks += 1;
                    continue;
                }
                if (解析.种类 === "越界") {
                    统计.localLinks += 1;
                    if (是图片) 统计.images += 1;
                    发现.push({
                        code: "out-of-scope-link",
                        path: 索引文件名,
                        line: 序号 + 1,
                        message: `${是图片 ? "图片" : "链接"}目标超出 .scratch 范围：${解析.显示}`,
                    });
                    continue;
                }
                统计.localLinks += 1;
                if (是图片) 统计.images += 1;
                const 目标 = 解析.目标;
                if (越界(relative(实际根, 目标))) {
                    发现.push({
                        code: "out-of-scope-link",
                        path: 索引文件名,
                        line: 序号 + 1,
                        message: `${是图片 ? "图片" : "链接"}目标超出 .scratch 范围：${原始}`,
                    });
                    continue;
                }
                if (!existsSync(目标)) {
                    发现.push({
                        code: "broken-link",
                        path: 索引文件名,
                        line: 序号 + 1,
                        message: `${是图片 ? "图片" : "链接"}目标不存在：${原始}`,
                    });
                    continue;
                }
                let 真实目标;
                try {
                    真实目标 = realpathSync(目标);
                } catch {
                    发现.push({
                        code: "broken-link",
                        path: 索引文件名,
                        line: 序号 + 1,
                        message: `${是图片 ? "图片" : "链接"}目标不可读取：${原始}`,
                    });
                    continue;
                }
                if (越界(relative(实际根, 真实目标))) {
                    发现.push({
                        code: "out-of-scope-link",
                        path: 索引文件名,
                        line: 序号 + 1,
                        message: `${是图片 ? "图片" : "链接"}目标经符号链接解析后超出 .scratch 范围：${原始}`,
                    });
                    continue;
                }
                const 目标相对 = 展示相对路径(实际根, 真实目标);
                if (目标相对 && !目标相对.startsWith("..")) {
                    const 首段 = 目标相对.split("/")[0];
                    已覆盖目录.add(首段.toLowerCase());
                }
            }
        }
    }

    // 顶层目录必须被索引中的有效本地链接直接或间接引用。
    for (const 目录名 of 顶层目录) {
        if (!已覆盖目录.has(目录名.toLowerCase())) {
            发现.push({
                code: "unindexed-directory",
                path: 目录名,
                line: null,
                message: `顶层目录未被 ${索引文件名} 引用：${目录名}`,
            });
        }
    }

    // 收集问题记录与全部 Markdown，分别执行严格状态检查与显式已闭环检查。
    const 问题记录集 = new Set();
    const 全部文档 = [];
    for (const 目录名 of 顶层目录) {
        for (const 记录 of 收集问题记录(实际根, 目录名)) 问题记录集.add(记录);
        收集全部Markdown(join(实际根, 目录名), 全部文档);
    }
    全部文档.sort((左, 右) => 展示相对路径(实际根, 左).localeCompare(展示相对路径(实际根, 右), "zh"));
    统计.markdownFiles = 全部文档.length;

    for (const 文档 of 全部文档) {
        const 相对路径 = 展示相对路径(实际根, 文档);
        const 行集 = readFileSync(文档, "utf8").split(/\r?\n/);
        if (问题记录集.has(文档)) {
            统计.problemRecords += 1;
            const 声明 = 提取状态声明(行集);
            if (声明.length === 0) {
                发现.push({
                    code: "missing-status",
                    path: 相对路径,
                    line: null,
                    message: "问题记录缺少未闭环状态：需用“Status:”/“状态：”或含未闭环关键词的标题标明",
                });
                continue;
            }
            for (const 项 of 声明) {
                const 已闭环词 = 项.文本.match(已闭环状态)?.[0];
                if (已闭环词) {
                    发现.push({
                        code: "closed-status",
                        path: 相对路径,
                        line: 项.行号,
                        message: `问题记录状态出现已闭环表述「${已闭环词}」：${项.文本 || "（空）"}`,
                    });
                } else if (!未闭环状态.test(项.文本)) {
                    发现.push({
                        code: "invalid-status",
                        path: 相对路径,
                        line: 项.行号,
                        message: `问题记录状态不在允许的未闭环范围：${项.文本 || "（空）"}`,
                    });
                }
            }
            continue;
        }
        // 受保护材料、方案稿不要求带状态，也不解析普通标题；只拦截显式状态字段里的已闭环词。
        for (const 项 of 提取显式状态行(行集)) {
            const 已闭环词 = 项.文本.match(已闭环状态)?.[0];
            if (已闭环词) {
                发现.push({
                    code: "closed-status",
                    path: 相对路径,
                    line: 项.行号,
                    message: `文档状态出现已闭环表述「${已闭环词}」：${项.文本}`,
                });
            }
        }
    }

    // 保证发现顺序稳定：先按类别，再按路径与行号。
    const 类别顺序 = Object.keys(类别标签);
    发现.sort((左, 右) => {
        const 类别差 = 类别顺序.indexOf(左.code) - 类别顺序.indexOf(右.code);
        if (类别差 !== 0) return 类别差;
        const 路径差 = 左.path.localeCompare(右.path, "zh");
        if (路径差 !== 0) return 路径差;
        return (左.line ?? 0) - (右.line ?? 0);
    });

    return {
        ok: 发现.length === 0,
        root: 实际根,
        index: 索引文件名,
        summary: { ...统计, findings: 发现.length },
        findings: 发现,
    };
}

// 命中文案里便于人读的类别前缀。
function 文本输出(结果) {
    const 汇总 = 结果.summary;
    console.log(`[scratch索引] 检查目录：${结果.root}`);
    if (结果.ok) {
        console.log(
            `[scratch索引] 通过：顶层目录 ${汇总.directories} 个，问题记录 ${汇总.problemRecords} 份，` +
                `本地索引链接 ${汇总.localLinks} 条（图片 ${汇总.images} 条），已跳过外部链接 ${汇总.externalLinks} 条。`,
        );
        return;
    }
    console.log(`[scratch索引] 发现 ${汇总.findings} 个问题：`);
    结果.findings.forEach((项, 序号) => {
        const 位置 = 项.line ? `${项.path}:${项.line}` : 项.path;
        console.log(`${序号 + 1}. [${类别标签[项.code] ?? 项.code}] ${位置}：${项.message}`);
    });
    console.log(`[scratch索引] 未通过：${汇总.findings} 个问题（未修改或删除任何文件，请人工处理）。`);
}

// 解析命令行参数；未知参数或缺少取值按用法错误处理。
function 解析参数(参数表) {
    const 选项 = { 根: 默认根, json: false, help: false };
    for (let 序号 = 0; 序号 < 参数表.length; 序号 += 1) {
        const 参数 = 参数表[序号];
        if (参数 === "--json") {
            选项.json = true;
        } else if (参数 === "--help" || 参数 === "-h") {
            选项.help = true;
        } else if (参数 === "--root") {
            const 取值 = 参数表[序号 + 1];
            if (!取值 || 取值.startsWith("--")) throw new Error("--root 需要一个目录参数");
            选项.根 = resolve(取值);
            序号 += 1;
        } else if (参数.startsWith("--root=")) {
            const 取值 = 参数.slice("--root=".length);
            if (!取值) throw new Error("--root 需要一个目录参数");
            选项.根 = resolve(取值);
        } else if (参数.startsWith("-")) {
            throw new Error(`未知参数：${参数}`);
        } else {
            throw new Error(`不接受位置参数：${参数}（请用 --root <目录>）`);
        }
    }
    return 选项;
}

// 用法说明；--help 时打印。
const 用法 = [
    "用法：node scripts/检查scratch索引.mjs [--root <目录>] [--json]",
    "  --root <目录>  要检查的 .scratch 目录，默认 <当前目录>/.scratch",
    "  --json         输出机器可读 JSON",
    "退出码：0 通过；1 有发现；2 用法或运行错误。",
    "只读检查：不跟随外部网络、不删除或移动任何文件。",
].join("\n");

// 命令行入口；返回退出码。
function 主函数(参数表) {
    const 要json = 参数表.includes("--json");
    let 选项;
    try {
        选项 = 解析参数(参数表);
    } catch (错误) {
        if (要json) console.log(JSON.stringify({ ok: false, error: 错误.message }, null, 2));
        else console.error(`[scratch索引] 用法错误：${错误.message}`);
        return 2;
    }
    if (选项.help) {
        console.log(用法);
        return 0;
    }
    let 结果;
    try {
        结果 = 检查scratch索引(选项.根);
    } catch (错误) {
        if (选项.json) console.log(JSON.stringify({ ok: false, error: 错误.message }, null, 2));
        else console.error(`[scratch索引] 无法检查：${错误.message}`);
        return 2;
    }
    if (选项.json) console.log(JSON.stringify(结果, null, 2));
    else 文本输出(结果);
    return 结果.ok ? 0 : 1;
}

const 是入口 = Boolean(process.argv[1]) && resolve(process.argv[1]) === fileURLToPath(import.meta.url); // 被测试 import 时不执行。
if (是入口) process.exitCode = 主函数(process.argv.slice(2));
