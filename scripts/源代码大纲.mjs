// 本地源码大纲/符号定位：只读扫描 Rust 与 TypeScript/JavaScript，输出相对路径和起止行号。
// 启发式词法与作用域扫描，不执行类型检查，不冒充完整语法分析；限制见 --help。
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs"; // 只读访问源码。
import { extname, join, relative, resolve } from "node:path"; // 路径解析与规范化。
import { fileURLToPath } from "node:url"; // 判断是否作为 CLI 入口。

// 支持扩展名到语言的映射；扩展名统一小写后查表。
const 支持扩展名 = new Map([
    [".rs", "rust"],
    [".ts", "ts"],
    [".tsx", "ts"],
    [".mts", "ts"],
    [".cts", "ts"],
    [".mjs", "js"],
    [".js", "js"],
    [".jsx", "js"],
]);
// 目录扫描跳过的无关或产物目录，避免把依赖和构建缓存当源码。
const 跳过目录 = new Set(["node_modules", "build", "dist", "target", ".git", ".scratch", ".agents", "coverage", ".next", "out", "vendor", "__pycache__"]);
// 所有可用的 kind；--kind 只接受这些值。
const 全部种类 = ["fn", "struct", "enum", "union", "trait", "type", "const", "static", "mod", "macro_rules", "impl", "interface", "class", "let", "var"];
const 默认上限 = 200; // 默认最多输出的符号条数。
const 最大上限 = 1000; // --max 的硬上限，保证输出有界。
const 帮助文本 = [
    "用法: node scripts/源代码大纲.mjs <文件或目录> [选项]",
    "",
    "选项:",
    "  --query <文本|/正则/标志>  按符号名或所属 impl 过滤；纯文本为不区分大小写的子串匹配",
    "  --regex                    把 --query 的值直接当作正则表达式",
    "  --kind <k1,k2>             只保留指定种类",
    `                             可选: ${全部种类.join(", ")}`,
    "  --max <N>                  最多显示 N 条，默认 200，上限 1000",
    "  --json                     输出机器可读 JSON（含截断与总数信息）",
    "  -h, --help                 显示本帮助",
    "",
    "支持: Rust(.rs)，TypeScript/TSX(.ts/.tsx/.mts/.cts) 与 JavaScript(.mjs/.js/.jsx)。",
    "退出码: 0 成功（包括无匹配），1 输入路径缺失/不可读/类型不支持，2 参数错误。",
    "",
    "限制（启发式解析，不是完整语法或语义分析）:",
    "  - 只扫描文件顶层、impl 块与 mod 块内的声明；函数/结构体/类方法体内部不递归。",
    "  - Rust 能屏蔽行/块注释、普通字符串、原始字符串、字符/字节字符字面量，并跳过宏体与宏调用。",
    "  - TS/JS 能屏蔽注释、字符串、模板字面量与常见正则字面量；类成员方法会被记录。",
    "  - 不支持 TS 类型别名/变量缺少分号的复杂 ASI 推断；缺少分号时结束行可能取到作用域末尾。",
    "  - TS 函数返回类型若是未包在泛型里的对象/联合字面量，函数体边界启发式可能偏移。",
    "  - TS/JS 解构声明不记录符号，逗号分隔的多变量声明只记录首个标识符；不展开枚举成员、结构体字段或类普通字段。",
    "  - 不处理条件编译展开、宏生成符号、类型解析、重载去重、namespace 别名等语义。",
    "  - 起始行指向声明起始（含 pub/export 等修饰符，不含属性/装饰器）；结束行是启发式找到的块或分号。",
    "  - test 标记仅由 #[test]/#[tokio::test 等属性、#[cfg(test)] 或 mod tests 语境推导。",
].join("\n");

// 参数错误：与输入路径错误区分，统一以退出码 2 返回。
class 参数错误 extends Error {}

// 判断字符是否是 Rust 标识符起始（支持 unicode）。
function 是Rust标识起始(c) {
    if (!c) return false;
    const k = c.charCodeAt(0);
    if ((k >= 65 && k <= 90) || (k >= 97 && k <= 122) || k === 95) return true;
    if (k < 128) return false;
    return /[\p{ID_Start}_]/u.test(c);
}

// 判断字符是否是 Rust 标识符继续（支持 unicode）。
function 是Rust标识继续(c) {
    if (!c) return false;
    const k = c.charCodeAt(0);
    if ((k >= 48 && k <= 57) || (k >= 65 && k <= 90) || (k >= 97 && k <= 122) || k === 95) return true;
    if (k < 128) return false;
    return /[\p{ID_Continue}]/u.test(c);
}

// 判断字符是否是 JS 标识符起始（额外允许 $ 与 unicode）。
function 是JS标识起始(c) {
    if (!c) return false;
    const k = c.charCodeAt(0);
    if (k === 36) return true;
    if ((k >= 65 && k <= 90) || (k >= 97 && k <= 122) || k === 95) return true;
    if (k < 128) return false;
    return /[\p{ID_Start}_]/u.test(c);
}

// 判断字符是否是 JS 标识符继续（额外允许 $ 与 unicode）。
function 是JS标识继续(c) {
    if (!c) return false;
    const k = c.charCodeAt(0);
    if (k === 36) return true;
    if ((k >= 48 && k <= 57) || (k >= 65 && k <= 90) || (k >= 97 && k <= 122) || k === 95) return true;
    if (k < 128) return false;
    return /[\p{ID_Continue}]/u.test(c);
}

// Rust 字符或字节字符字面量：匹配到收尾单引号，支持转义与 unicode 码点。
const 字符字面量正则 = /^'(?:\\(?:u\{[0-9A-Fa-f_]+\}|x[0-9A-Fa-f]{2}|.)|[^'\\\n])'/u;

// 返回从 i 开始的字符字面量长度；不是字符字面量（例如生命周期 'a）时返回 0。
function 匹配字符字面量(src, i) {
    const 片段 = src.slice(i, i + 24);
    const 匹配 = 字符字面量正则.exec(片段);
    return 匹配 ? 匹配[0].length : 0;
}

// 扫描普通字符串（可带 b/c 前缀），返回闭合引号之后的下标；转义跳过下一个字符。
function 扫描Rust普通字符串(src, i) {
    const n = src.length;
    let k = i + 1;
    while (k < n) {
        const c = src[k];
        if (c === "\\") {
            k += 2;
            continue;
        }
        if (c === '"') return k + 1;
        k++;
    }
    return n;
}

// Rust 词法：注释、字符串、原始字符串、字符/字节字符字面量整体屏蔽，只留下标识符、字面量与标点。
export function 词法Rust(src) {
    const 词 = [];
    const n = src.length;
    let i = 0;
    let 行 = 1;
    // 按区间统计换行，推进当前行号。
    const 计数换行 = (起, 止) => {
        for (let k = 起; k < 止; k++) if (src.charCodeAt(k) === 10) 行++;
    };
    while (i < n) {
        const c = src[i];
        if (c === "\n") {
            行++;
            i++;
            continue;
        }
        if (c === " " || c === "\t" || c === "\r" || c === "\f" || c === "\v" || c === "\uFEFF") {
            i++;
            continue;
        }
        if (c === "/" && src[i + 1] === "/") {
            while (i < n && src[i] !== "\n") i++;
            continue;
        }
        if (c === "/" && src[i + 1] === "*") {
            // Rust 块注释可嵌套。
            let 层 = 1;
            i += 2;
            while (i < n && 层 > 0) {
                if (src[i] === "/" && src[i + 1] === "*") {
                    层++;
                    i += 2;
                } else if (src[i] === "*" && src[i + 1] === "/") {
                    层--;
                    i += 2;
                } else {
                    if (src[i] === "\n") 行++;
                    i++;
                }
            }
            continue;
        }
        // b'{' / c'x' 这类带前缀字符字面量，避免把花括号当标点。
        if ((c === "b" || c === "c") && src[i + 1] === "'") {
            const 长度 = 匹配字符字面量(src, i + 1);
            if (长度 > 0) {
                词.push({ t: "lit", v: "char", line: 行 });
                i += 1 + 长度;
                continue;
            }
        }
        // 原始字符串与普通/字节/C 字符串（r#"..."#、br#"..."#、b"..."、c"..."）。
        {
            let j = i;
            if (c === "b" || c === "c") j++;
            if (src[j] === "r") {
                let k = j + 1;
                let 井号数 = 0;
                while (src[k] === "#") {
                    井号数++;
                    k++;
                }
                if (src[k] === '"') {
                    const 收尾 = '"' + "#".repeat(井号数);
                    let 结束 = src.indexOf(收尾, k + 1);
                    结束 = 结束 === -1 ? n : 结束 + 收尾.length;
                    词.push({ t: "lit", v: "rawstr", line: 行 });
                    计数换行(i, 结束);
                    i = 结束;
                    continue;
                }
            }
            if (j > i && src[j] === '"') {
                const 结束 = 扫描Rust普通字符串(src, j);
                词.push({ t: "lit", v: "str", line: 行 });
                计数换行(i, 结束);
                i = 结束;
                continue;
            }
        }
        if (c === '"') {
            const 结束 = 扫描Rust普通字符串(src, i);
            词.push({ t: "lit", v: "str", line: 行 });
            计数换行(i, 结束);
            i = 结束;
            continue;
        }
        if (c === "'") {
            const 长度 = 匹配字符字面量(src, i);
            if (长度 > 0) {
                词.push({ t: "lit", v: "char", line: 行 });
                i += 长度;
                continue;
            }
            // 生命周期：单引号作为标点，后面的标识符照常扫描。
            词.push({ t: "p", v: "'", line: 行 });
            i++;
            continue;
        }
        // 原始标识符 r#type。
        if (c === "r" && src[i + 1] === "#" && 是Rust标识起始(src[i + 2])) {
            let e = i + 2;
            while (e < n && 是Rust标识继续(src[e])) e++;
            词.push({ t: "id", v: src.slice(i, e), line: 行 });
            i = e;
            continue;
        }
        if (是Rust标识起始(c)) {
            let e = i + 1;
            while (e < n && 是Rust标识继续(src[e])) e++;
            词.push({ t: "id", v: src.slice(i, e), line: 行 });
            i = e;
            continue;
        }
        if (c >= "0" && c <= "9") {
            let e = i + 1;
            while (e < n && /[0-9A-Za-z_]/.test(src[e])) e++;
            if (src[e] === "." && src[e + 1] >= "0" && src[e + 1] <= "9") {
                e++;
                while (e < n && /[0-9A-Za-z_]/.test(src[e])) e++;
            }
            词.push({ t: "lit", v: "num", line: 行 });
            i = e;
            continue;
        }
        词.push({ t: "p", v: c, line: 行 });
        i++;
    }
    return 词;
}

// 扫描 JS 普通字符串，返回闭合引号后的下标；未闭合时停在行尾。
function 扫描JS普通字符串(src, i) {
    const n = src.length;
    const 引号 = src[i];
    let k = i + 1;
    while (k < n) {
        const c = src[k];
        if (c === "\\") {
            k += 2;
            continue;
        }
        if (c === 引号) return k + 1;
        if (c === "\n") return k;
        k++;
    }
    return n;
}

// 跳过模板字面量中的 ${...} 表达式，返回匹配右花括号之后的下标。
function 跳过JS模板表达式(src, i) {
    const n = src.length;
    let k = i;
    let 深度 = 1;
    while (k < n) {
        const c = src[k];
        if (c === "/" && src[k + 1] === "/") {
            while (k < n && src[k] !== "\n") k++;
            continue;
        }
        if (c === "/" && src[k + 1] === "*") {
            const 闭 = src.indexOf("*/", k + 2);
            k = 闭 === -1 ? n : 闭 + 2;
            continue;
        }
        if (c === '"' || c === "'") {
            k = 扫描JS普通字符串(src, k);
            continue;
        }
        if (c === "`") {
            k = 跳过JS模板(src, k);
            continue;
        }
        if (c === "{") 深度++;
        else if (c === "}") {
            深度--;
            if (深度 === 0) return k + 1;
        }
        k++;
    }
    return n;
}

// 扫描整个模板字面量（含嵌套模板），返回闭合反引号之后的下标。
function 跳过JS模板(src, i) {
    const n = src.length;
    let k = i + 1;
    while (k < n) {
        const c = src[k];
        if (c === "\\") {
            k += 2;
            continue;
        }
        if (c === "`") return k + 1;
        if (c === "$" && src[k + 1] === "{") {
            k = 跳过JS模板表达式(src, k + 2);
            continue;
        }
        k++;
    }
    return n;
}

// 尝试扫描正则字面量，返回结束下标；未闭合或跨行时返回 -1。
function 扫描JS正则(src, i) {
    const n = src.length;
    let k = i + 1;
    let 字符类 = false;
    while (k < n) {
        const c = src[k];
        if (c === "\\") {
            k += 2;
            continue;
        }
        if (c === "\n") return -1;
        if (c === "[") 字符类 = true;
        else if (c === "]") 字符类 = false;
        else if (c === "/" && !字符类) {
            k++;
            while (k < n && /[a-z]/i.test(src[k])) k++;
            return k;
        }
        k++;
    }
    return -1;
}

// 判断前一个有效词法单元之后是否可能开始正则字面量（启发式，用于避免把除法当正则）。
function 可开始正则(前) {
    if (!前) return true;
    if (前.t === "id") return ["return", "typeof", "instanceof", "in", "of", "case", "delete", "void", "new", "throw", "else", "do", "yield", "await", "extends"].includes(前.v);
    if (前.t === "lit") return false;
    return 前.t === "p" && !")]}".includes(前.v);
}

// JS/TS 词法：注释、字符串、模板字面量与常见正则整体屏蔽，保留标识符、字面量与标点。
function 词法JS(src) {
    const 词 = [];
    const n = src.length;
    let i = 0;
    let 行 = 1;
    let 前 = null;
    const 计数换行 = (起, 止) => {
        for (let k = 起; k < 止; k++) if (src.charCodeAt(k) === 10) 行++;
    };
    const 推出 = (t, v) => {
        const 项 = { t, v, line: 行 };
        词.push(项);
        前 = 项;
    };
    while (i < n) {
        const c = src[i];
        if (c === "\n") {
            行++;
            i++;
            continue;
        }
        if (c === " " || c === "\t" || c === "\r" || c === "\f" || c === "\v" || c === "\uFEFF") {
            i++;
            continue;
        }
        if (c === "/" && src[i + 1] === "/") {
            while (i < n && src[i] !== "\n") i++;
            continue;
        }
        if (c === "/" && src[i + 1] === "*") {
            const 闭 = src.indexOf("*/", i + 2);
            const 止 = 闭 === -1 ? n : 闭 + 2;
            计数换行(i, 止);
            i = 止;
            continue;
        }
        if (c === '"' || c === "'") {
            const 结束 = 扫描JS普通字符串(src, i);
            推出("lit", "str");
            计数换行(i, 结束);
            i = 结束;
            continue;
        }
        if (c === "`") {
            const 结束 = 跳过JS模板(src, i);
            推出("lit", "template");
            计数换行(i, 结束);
            i = 结束;
            continue;
        }
        if (c === "/" && 可开始正则(前)) {
            const 结束 = 扫描JS正则(src, i);
            if (结束 > 0) {
                推出("lit", "regex");
                i = 结束;
                continue;
            }
        }
        if (是JS标识起始(c)) {
            let e = i + 1;
            while (e < n && 是JS标识继续(src[e])) e++;
            推出("id", src.slice(i, e));
            i = e;
            continue;
        }
        if (c >= "0" && c <= "9") {
            let e = i + 1;
            while (e < n && /[0-9A-Za-z_]/.test(src[e])) e++;
            if (src[e] === "." && src[e + 1] >= "0" && src[e + 1] <= "9") {
                e++;
                while (e < n && /[0-9A-Za-z_]/.test(src[e])) e++;
            }
            推出("lit", "num");
            i = e;
            continue;
        }
        推出("p", c);
        i++;
    }
    return 词;
}

// 计算 ()、[]、{} 的配对下标，返回 Map（开下标 <-> 闭下标）。
export function 计算定界符配对(词) {
    const 栈 = [];
    const 配对 = new Map();
    const 对应闭合 = { "{": "}", "(": ")", "[": "]" };
    for (let i = 0; i < 词.length; i++) {
        const t = 词[i];
        if (t.t !== "p") continue;
        if (对应闭合[t.v]) {
            栈.push({ v: t.v, i });
        } else if (t.v === "}" || t.v === ")" || t.v === "]") {
            // 容忍不配对内容：回退到最近的同类开括号。
            for (let k = 栈.length - 1; k >= 0; k--) {
                if (对应闭合[栈[k].v] === t.v) {
                    const 开项 = 栈[k];
                    栈.length = k;
                    配对.set(开项.i, i);
                    配对.set(i, 开项.i);
                    break;
                }
            }
        }
    }
    return 配对;
}

// 从起点找顶层第一个 { 或 ;（遇到 ()/[] 整组跳过）；可选跟踪尖括号以跳过 TS 泛型里的对象类型。
function 找主体或分号(词, 起, 止, 配对, 跟踪尖括号 = false) {
    let i = 起;
    let 尖 = 0;
    while (i < 止) {
        const t = 词[i];
        if (t.t === "p" && (t.v === "(" || t.v === "[")) {
            const 闭 = 配对.get(i);
            if (闭 !== undefined && 闭 < 止) {
                i = 闭 + 1;
                continue;
            }
        }
        if (跟踪尖括号 && t.t === "p" && t.v === "<") {
            尖++;
            i++;
            continue;
        }
        if (跟踪尖括号 && t.t === "p" && t.v === ">") {
            尖 = Math.max(0, 尖 - 1);
            i++;
            continue;
        }
        if (t.t === "p" && t.v === "{") {
            const 闭 = 配对.get(i);
            if (尖 > 0) {
                // 泛型约束里的对象类型，整组跳过。
                if (闭 !== undefined && 闭 < 止) {
                    i = 闭 + 1;
                    continue;
                }
                i++;
                continue;
            }
            // 函数返回类型里的对象字面量：紧跟着另一个 { 时，前者是类型而非函数体。
            if (闭 !== undefined && 闭 < 止 && 词[闭 + 1]?.t === "p" && 词[闭 + 1].v === "{") {
                i = 闭 + 1;
                continue;
            }
            if (闭 !== undefined && 闭 < 止) return { 类型: "块", 开: i, 闭 };
            return { 类型: "块", 开: i, 闭: 止 - 1 };
        }
        if (t.t === "p" && t.v === ";" && 尖 === 0) return { 类型: "分号", 开: i, 闭: i };
        i++;
    }
    return { 类型: "无", 开: 止 - 1, 闭: 止 - 1 };
}

// 从起点找顶层分号，跨过整组 ()/[]/{}（用于声明、类型别名、常量表达式）。
function 找分号(词, 起, 止, 配对) {
    let i = 起;
    while (i < 止) {
        const t = 词[i];
        if (t.t === "p" && (t.v === "(" || t.v === "[" || t.v === "{")) {
            const 闭 = 配对.get(i);
            if (闭 !== undefined && 闭 < 止) {
                i = 闭 + 1;
                continue;
            }
            return 止 - 1;
        }
        if (t.t === "p" && t.v === ";") return i;
        i++;
    }
    return 止 - 1;
}

// 从起点找顶层满足条件的下标（跳过整组定界符）；找不到返回 -1。
function 找顶层(词, 起, 止, 配对, 判断) {
    let i = 起;
    while (i < 止) {
        const t = 词[i];
        if (t.t === "p" && (t.v === "(" || t.v === "[" || t.v === "{")) {
            const 闭 = 配对.get(i);
            if (闭 !== undefined && 闭 < 止) {
                i = 闭 + 1;
                continue;
            }
        }
        if (判断(词, i)) return i;
        i++;
    }
    return -1;
}

// 跳过未知内容：整组定界符、空语句或到分号为止，保证外层循环前进。
function 跳过未知(词, i, 止, 配对) {
    const t = 词[i];
    if (!t) return i + 1;
    if (t.t === "p" && (t.v === "{" || t.v === "(" || t.v === "[")) {
        const 闭 = 配对.get(i);
        return (闭 !== undefined && 闭 < 止 ? 闭 : i) + 1;
    }
    if (t.t === "p" && t.v === ";") return i + 1;
    const 分号 = 找分号(词, i, 止, 配对);
    return 分号 + 1 > i ? 分号 + 1 : i + 1;
}

// 拼接属性内部文本，判断是否带测试标记（#[test]、#[tokio::test]、#[cfg(test)] 等）。
function 属性是测试(属性文本) {
    const 内部 = 属性文本.trim();
    if (!内部) return false;
    const 调用位置 = 内部.indexOf("(");
    const 名称 = (调用位置 === -1 ? 内部 : 内部.slice(0, 调用位置)).trim();
    if (/(^|::)test$/.test(名称)) return true;
    if (/(^|::)(cfg|cfg_attr)$/.test(名称) && /(^|[^A-Za-z0-9_])test([^A-Za-z0-9_]|$)/.test(内部)) return true;
    return false;
}

// 解析 impl 头部（不含 impl 关键字与 { ），得出目标类型名；泛型参数与 trait 路径不计入 owner。
function 解析impl目标(头部) {
    // 先找顶层最后一个真正的 for（跳过 for<'a> 这类高阶约束绑定）。
    let 尖 = 0;
    let 圆 = 0;
    let 方 = 0;
    let for下标 = -1;
    for (let k = 0; k < 头部.length; k++) {
        const t = 头部[k];
        if (t.t === "p") {
            if (t.v === "(") 圆++;
            else if (t.v === ")") 圆 = Math.max(0, 圆 - 1);
            else if (t.v === "[") 方++;
            else if (t.v === "]") 方 = Math.max(0, 方 - 1);
            else if (t.v === "<" && 圆 === 0 && 方 === 0) 尖++;
            else if (t.v === ">" && 圆 === 0 && 方 === 0) 尖 = Math.max(0, 尖 - 1);
        }
        if (尖 === 0 && 圆 === 0 && 方 === 0 && t.t === "id" && t.v === "for") {
            const 后 = 头部[k + 1];
            if (!(后 && 后.t === "p" && 后.v === "<")) for下标 = k;
        }
    }
    let 起;
    if (for下标 >= 0) {
        起 = for下标 + 1;
    } else {
        起 = 0;
        if (头部[0] && 头部[0].t === "p" && 头部[0].v === "<") {
            // 跳过 impl 泛型参数 <...>。
            let 深 = 0;
            let k = 0;
            for (; k < 头部.length; k++) {
                const t = 头部[k];
                if (t.t === "p" && t.v === "<") 深++;
                else if (t.t === "p" && t.v === ">") {
                    深--;
                    if (深 === 0) {
                        k++;
                        break;
                    }
                }
            }
            起 = k;
        }
    }
    // 收集目标类型，遇到 where 或目标的泛型实参 < 就停。
    let 尖2 = 0;
    let 圆2 = 0;
    let 方2 = 0;
    const 片段 = [];
    for (let k = 起; k < 头部.length; k++) {
        const t = 头部[k];
        if (t.t === "p") {
            if (t.v === "(") 圆2++;
            else if (t.v === ")") 圆2 = Math.max(0, 圆2 - 1);
            else if (t.v === "[") 方2++;
            else if (t.v === "]") 方2 = Math.max(0, 方2 - 1);
            else if (t.v === "<" && 圆2 === 0 && 方2 === 0) {
                if (尖2 === 0) break;
                尖2++;
                continue;
            } else if (t.v === ">" && 圆2 === 0 && 方2 === 0) {
                尖2 = Math.max(0, 尖2 - 1);
                continue;
            } else if (t.v === "'") {
                // 跳过生命周期标记及其名称。
                k++;
                continue;
            }
        }
        if (尖2 === 0 && 圆2 === 0 && 方2 === 0 && t.t === "id" && (t.v === "where" || t.v === "dyn" || t.v === "mut")) continue;
        if (t.t === "id" || (t.t === "p" && (t.v === ":" || t.v === "(" || t.v === ")" || t.v === ","))) 片段.push(t.v);
        else if (t.t === "p" && t.v === "&") continue;
    }
    const 目标 = 片段.join("");
    if (目标 && 目标 !== "(") return 目标;
    return 头部.map((t) => t.v).join("") || "未知类型";
}

// 解析 Rust 源码，返回 { name, kind, start, end, owner?, test? } 列表。
export function 解析Rust源码(src) {
    const 词 = 词法Rust(src);
    const 配对 = 计算定界符配对(词);
    const 结果 = [];

    // 识别从 start 开始的宏调用（path! { } / path!(...) / path![...]），返回结束下标或 -1。
    const 识别宏调用 = (start, 止) => {
        let k = start;
        if (词[k]?.t !== "id" || 词[k].v === "macro_rules") return -1;
        while (k < 止) {
            if (词[k].t === "id") {
                k++;
                if (词[k]?.t === "p" && 词[k].v === ":") {
                    while (k < 止 && 词[k].t === "p" && 词[k].v === ":") k++;
                    continue;
                }
                continue;
            }
            break;
        }
        if (k < 止 && 词[k].t === "p" && 词[k].v === "!" && 词[k + 1]?.t === "p" && ["{", "(", "["].includes(词[k + 1].v)) {
            const 开 = k + 1;
            const 闭 = 配对.get(开);
            return 闭 !== undefined && 闭 < 止 ? 闭 : -1;
        }
        return -1;
    };

    // 记录一个符号；owner/test 按需附带。
    const 记录 = (name, kind, 起行, 止行, owner, test) => {
        const 符号 = { name, kind, start: 起行, end: 止行 };
        if (owner) 符号.owner = owner;
        if (test) 符号.test = true;
        结果.push(符号);
    };

    // 递归解析一个作用域：顶层、impl 内或 mod 内；不进入函数/结构体等主体。
    const 解析范围 = (起, 止, 上下文) => {
        let i = 起;
        let 属性 = [];
        while (i < 止) {
            const 首 = 词[i];
            if (!首) break;
            // 收集 #[...] / #![...] 属性，跳过整个方括号组。
            if (首.t === "p" && 首.v === "#") {
                let k = i + 1;
                if (词[k]?.t === "p" && 词[k].v === "!") k++;
                if (词[k]?.t === "p" && 词[k].v === "[") {
                    const 闭 = 配对.get(k);
                    if (闭 !== undefined && 闭 < 止) {
                        属性.push(词.slice(k + 1, 闭).map((t) => t.v).join(""));
                        i = 闭 + 1;
                        continue;
                    }
                }
                i++;
                continue;
            }
            if (首.t === "p" && 首.v === ";") {
                i++;
                属性 = [];
                continue;
            }
            if (首.t === "p" && (首.v === "}" || 首.v === ")" || 首.v === "]")) {
                i++;
                continue;
            }

            const 起始 = i;
            const 本项属性 = 属性;
            属性 = [];

            // 顶层宏调用整个跳过，避免把宏 token 树里的伪声明当真。
            const 宏结束 = 识别宏调用(起始, 止);
            if (宏结束 >= 0) {
                i = 宏结束 + 1;
                continue;
            }

            // 跳过可见性 pub / pub(crate) / pub(in path)。
            let j = i;
            if (词[j]?.t === "id" && 词[j].v === "pub") {
                j++;
                if (词[j]?.t === "p" && 词[j].v === "(") {
                    const 闭 = 配对.get(j);
                    if (闭 !== undefined && 闭 < 止) j = 闭 + 1;
                }
            }

            // 处理修饰符；已处理外部块时直接进入下一轮。
            let 已处理 = false;
            let 继续 = true;
            while (j < 止 && 继续) {
                const t = 词[j];
                if (t.t !== "id") break;
                if (t.v === "async" || t.v === "unsafe" || t.v === "default" || t.v === "auto") {
                    j++;
                    continue;
                }
                if (t.v === "const") {
                    // const 是修饰符还是常量项：向后找最近的 fn 判断。
                    let k = j + 1;
                    while (k < 止) {
                        const u = 词[k];
                        if (u.t === "id" && (u.v === "async" || u.v === "unsafe")) {
                            k++;
                            continue;
                        }
                        if (u.t === "id" && u.v === "extern") {
                            k++;
                            if (词[k]?.t === "lit") k++;
                            continue;
                        }
                        break;
                    }
                    if (词[k]?.t === "id" && 词[k].v === "fn") {
                        j++;
                        continue;
                    }
                    break;
                }
                if (t.v === "extern") {
                    let k = j + 1;
                    if (词[k]?.t === "lit") k++;
                    if (词[k]?.t === "id" && 词[k].v === "crate") {
                        const 分号 = 找分号(词, k, 止, 配对);
                        i = 分号 + 1;
                        已处理 = true;
                        break;
                    }
                    if (词[k]?.t === "id" && (词[k].v === "fn" || 词[k].v === "unsafe" || 词[k].v === "async")) {
                        j = k;
                        continue;
                    }
                    if (词[k]?.t === "p" && 词[k].v === "{") {
                        const 闭 = 配对.get(k);
                        if (闭 !== undefined && 闭 < 止) 解析范围(k + 1, 闭, { 种类: "extern", owner: null, test: 上下文.test });
                        i = (闭 !== undefined && 闭 < 止 ? 闭 : k) + 1;
                        已处理 = true;
                        break;
                    }
                    j = k;
                    continue;
                }
                break;
            }
            if (已处理) continue;

            const 起始行 = 词[起始].line;
            const 关键 = 词[j]?.t === "id" ? 词[j].v : null;
            const 取名 = (下标) => (词[下标]?.t === "id" ? 词[下标].v : null);
            const 测试属性 = 本项属性.some(属性是测试);

            if (关键 === "fn") {
                const 名 = 取名(j + 1);
                if (!名) {
                    i = j + 1;
                    continue;
                }
                const 主体 = 找主体或分号(词, j + 2, 止, 配对);
                const 结束 = 主体.类型 === "无" ? 止 - 1 : 主体.闭;
                记录(名, "fn", 起始行, 词[结束].line, 上下文.owner, 测试属性 || 上下文.test);
                i = 结束 + 1;
                continue;
            }
            if (关键 === "struct" || 关键 === "enum" || 关键 === "union" || 关键 === "trait") {
                const 名 = 取名(j + 1);
                if (!名) {
                    i = j + 1;
                    continue;
                }
                const 主体 = 找主体或分号(词, j + 2, 止, 配对);
                const 结束 = 主体.类型 === "无" ? 止 - 1 : 主体.闭;
                const 测试 = 测试属性 || 上下文.test;
                记录(名, 关键, 起始行, 词[结束].line, 上下文.owner, 测试);
                // trait 内部的方法/关联类型也作为可导航声明，owner 记为 trait 名。
                if (关键 === "trait" && 主体.类型 === "块") {
                    解析范围(主体.开 + 1, 主体.闭, { 种类: "trait", owner: 名, test: 测试 });
                }
                i = 结束 + 1;
                continue;
            }
            if (关键 === "type") {
                const 名 = 取名(j + 1);
                if (!名) {
                    i = j + 1;
                    continue;
                }
                const 分号 = 找分号(词, j + 2, 止, 配对);
                记录(名, "type", 起始行, 词[分号].line, 上下文.owner, 测试属性 || 上下文.test);
                i = 分号 + 1;
                continue;
            }
            if (关键 === "const") {
                const 名 = 取名(j + 1);
                if (!名) {
                    i = j + 1;
                    continue;
                }
                const 分号 = 找分号(词, j + 2, 止, 配对);
                记录(名, "const", 起始行, 词[分号].line, 上下文.owner, 测试属性 || 上下文.test);
                i = 分号 + 1;
                continue;
            }
            if (关键 === "static") {
                let k = j + 1;
                if (词[k]?.t === "id" && 词[k].v === "mut") k++;
                const 名 = 取名(k);
                if (!名) {
                    i = j + 1;
                    continue;
                }
                const 分号 = 找分号(词, k + 1, 止, 配对);
                记录(名, "static", 起始行, 词[分号].line, 上下文.owner, 测试属性 || 上下文.test);
                i = 分号 + 1;
                continue;
            }
            if (关键 === "mod") {
                const 名 = 取名(j + 1);
                if (!名) {
                    i = j + 1;
                    continue;
                }
                const 下 = 词[j + 2];
                const 测试 = 上下文.test || 名 === "tests" || 测试属性;
                if (下?.t === "p" && 下.v === ";") {
                    记录(名, "mod", 起始行, 下.line, 上下文.owner, 测试);
                    i = j + 3;
                    continue;
                }
                if (下?.t === "p" && 下.v === "{") {
                    const 闭 = 配对.get(j + 2);
                    if (闭 === undefined || 闭 >= 止) {
                        i = 跳过未知(词, j + 2, 止, 配对);
                        continue;
                    }
                    记录(名, "mod", 起始行, 词[闭].line, 上下文.owner, 测试);
                    解析范围(j + 3, 闭, { 种类: "mod", owner: 上下文.owner, test: 测试 });
                    i = 闭 + 1;
                    continue;
                }
                i = j + 1;
                continue;
            }
            if (关键 === "macro_rules") {
                const 名 = 取名(j + 2);
                const 开 = 词[j + 3];
                if (名 && 词[j + 1]?.t === "p" && 词[j + 1].v === "!" && 开?.t === "p" && ["{", "(", "["].includes(开.v)) {
                    const 闭 = 配对.get(j + 3);
                    const 结束 = 闭 !== undefined && 闭 < 止 ? 闭 : j + 3;
                    记录(名, "macro_rules", 起始行, 词[结束].line, 上下文.owner, 测试属性 || 上下文.test);
                    i = 结束 + 1;
                    continue;
                }
                i = j + 1;
                continue;
            }
            if (关键 === "macro" && 取名(j + 1)) {
                // Rust 2.0 声明宏：macro name(...) { ... }。
                const 名 = 取名(j + 1);
                const 主体 = 找主体或分号(词, j + 2, 止, 配对);
                const 结束 = 主体.类型 === "无" ? 止 - 1 : 主体.闭;
                记录(名, "macro_rules", 起始行, 词[结束].line, 上下文.owner, 测试属性 || 上下文.test);
                i = 结束 + 1;
                continue;
            }
            if (关键 === "impl") {
                const 主体 = 找主体或分号(词, j + 1, 止, 配对);
                if (主体.类型 === "块") {
                    const 头部 = 词.slice(j + 1, 主体.开);
                    const 目标 = 解析impl目标(头部);
                    const 测试 = 测试属性 || 上下文.test;
                    记录(目标, "impl", 起始行, 词[主体.闭].line, null, 测试);
                    解析范围(主体.开 + 1, 主体.闭, { 种类: "impl", owner: 目标, test: 测试 });
                    i = 主体.闭 + 1;
                    continue;
                }
                i = 主体.闭 + 1;
                continue;
            }
            if (关键 === "use") {
                const 分号 = 找分号(词, j + 1, 止, 配对);
                i = 分号 + 1;
                continue;
            }
            // 未识别内容：跳过整组或到分号，防止死循环。
            i = 跳过未知(词, j, 止, 配对);
        }
    };

    解析范围(0, 词.length, { 种类: "file", owner: null, test: false });
    return 结果;
}

// 跳过 TS/JS 装饰器 @foo.bar(...)，返回下一个待处理下标。
function 跳过装饰器(词, i, 止, 配对) {
    let k = i + 1;
    if (词[k]?.t === "id") {
        k++;
        while (词[k]?.t === "p" && 词[k].v === "." && 词[k + 1]?.t === "id") k += 2;
    }
    if (词[k]?.t === "p" && 词[k].v === "(") {
        const 闭 = 配对.get(k);
        if (闭 !== undefined && 闭 < 止) k = 闭 + 1;
    }
    return k;
}

// 找顶层成员初始化等号（跳过 => 与类型标注里的括号/尖括号），找不到返回 -1。
function 找初始等号(词, 起, 止, 配对) {
    let k = 起;
    let 尖 = 0;
    while (k < 止) {
        const t = 词[k];
        if (t.t === "p" && (t.v === "(" || t.v === "[" || t.v === "{")) {
            const 闭 = 配对.get(k);
            if (闭 !== undefined && 闭 < 止) {
                k = 闭 + 1;
                continue;
            }
        }
        if (t.t === "p") {
            if (t.v === "<") 尖++;
            else if (t.v === ">") 尖 = Math.max(0, 尖 - 1);
            else if (t.v === ";" && 尖 === 0) return -1;
            else if (t.v === "=" && 尖 === 0) {
                if (词[k + 1]?.t === "p" && 词[k + 1].v === ">") {
                    k += 2;
                    continue;
                }
                return k;
            }
        }
        k++;
    }
    return -1;
}

// 判断 initializer 是否是函数形态：function 关键字或顶层 =>。
function 判断函数初值(词, 起, 止, 配对) {
    let k = 起;
    if (词[k]?.t === "id" && 词[k].v === "async") k++;
    if (词[k]?.t === "id" && 词[k].v === "function") return { 是函数: true, 箭头: false, 起: k };
    const 箭头 = 找顶层(词, 起, 止, 配对, (tokens, idx) => tokens[idx].t === "p" && tokens[idx].v === "=" && tokens[idx + 1]?.t === "p" && tokens[idx + 1].v === ">");
    if (箭头 >= 0) return { 是函数: true, 箭头: true, 起: 箭头 };
    return { 是函数: false, 箭头: false, 起: -1 };
}

// 解析 TS/JS 源码，返回与 Rust 相同结构的符号列表。
export function 解析TS源码(src) {
    const 词 = 词法JS(src);
    const 配对 = 计算定界符配对(词);
    const 结果 = [];

    // 记录一个符号；owner/test 按需附带。
    const 记录 = (name, kind, 起行, 止行, owner, test) => {
        const 符号 = { name, kind, start: 起行, end: 止行 };
        if (owner) 符号.owner = owner;
        if (test) 符号.test = true;
        结果.push(符号);
    };

    // 解析变量声明 const/let/var；不把解构绑定记为符号，但整条语句仍会被跳过。
    const 解析变量 = (j, 止, kind) => {
        const 名节点 = 词[j + 1];
        if (!名节点 || 名节点.t !== "id") {
            const 分号 = 找分号(词, j + 1, 止, 配对);
            return 分号 + 1;
        }
        const 名 = 名节点.v;
        const 等号 = 找初始等号(词, j + 2, 止, 配对);
        if (等号 < 0) {
            const 分号 = 找分号(词, j + 2, 止, 配对);
            记录(名, kind, 词[j].line, 词[分号].line, null, false);
            return 分号 + 1;
        }
        const 分号 = 找分号(词, 等号 + 1, 止, 配对);
        const 形态 = 判断函数初值(词, 等号 + 1, 分号, 配对);
        if (形态.是函数) {
            let 结束行 = 词[分号].line;
            const 箭尾起 = 形态.箭头 ? 形态.起 + 2 : 形态.起 + 1;
            const 主体 = 找主体或分号(词, 箭尾起, 分号 + 1, 配对);
            if (主体.类型 === "块") 结束行 = 词[主体.闭].line;
            记录(名, "fn", 词[j].line, 结束行, null, false);
        } else {
            记录(名, kind, 词[j].line, 词[分号].line, null, false);
        }
        return 分号 + 1;
    };

    // 解析 class 体：记录构造器、方法、箭头函数字段；跳过其他字段与所有方法体。
    const 解析类体 = (起, 止, 类名) => {
        let i = 起;
        while (i < 止) {
            const 首 = 词[i];
            if (!首) break;
            if (首.t === "p" && (首.v === ";" || 首.v === "}")) {
                i++;
                continue;
            }
            if (首.t === "p" && 首.v === "@") {
                i = 跳过装饰器(词, i, 止, 配对);
                continue;
            }
            let j = i;
            while (j < 止) {
                const t = 词[j];
                const v = t.t === "id" ? t.v : "";
                if (["public", "private", "protected", "static", "readonly", "async", "abstract", "override", "declare", "get", "set", "accessor"].includes(v)) {
                    j++;
                    continue;
                }
                if (t.t === "p" && t.v === "*") {
                    j++;
                    continue;
                }
                break;
            }
            if (j >= 止) break;
            if (词[j].t === "p" && 词[j].v === "{") {
                i = 跳过未知(词, j, 止, 配对);
                continue;
            }
            if (词[j].t !== "id") {
                i = 跳过未知(词, j, 止, 配对);
                continue;
            }
            const 成员名 = 词[j].v;
            let k = j + 1;
            if (词[k]?.t === "p" && (词[k].v === "?" || 词[k].v === "!")) k++;
            if (词[k]?.t === "p" && 词[k].v === "<") {
                // 跳过方法泛型 <T>。
                let 深 = 0;
                while (k < 止) {
                    if (词[k].t === "p" && 词[k].v === "<") 深++;
                    else if (词[k].t === "p" && 词[k].v === ">") {
                        深--;
                        if (深 === 0) {
                            k++;
                            break;
                        }
                    }
                    k++;
                }
            }
            if (词[k]?.t === "p" && 词[k].v === "(") {
                const 主体 = 找主体或分号(词, k, 止, 配对, true);
                const 结束 = 主体.类型 === "无" ? 止 - 1 : 主体.闭;
                记录(成员名, "fn", 词[i].line, 词[结束].line, 类名, false);
                i = 结束 + 1;
                continue;
            }
            // 类字段：只把箭头函数/函数表达式字段记为 fn，其余字段跳过。
            const 分号 = 找分号(词, k, 止, 配对);
            const 等号 = 找初始等号(词, k, 分号 + 1, 配对);
            if (等号 >= 0 && 等号 < 分号) {
                const 形态 = 判断函数初值(词, 等号 + 1, 分号, 配对);
                if (形态.是函数) {
                    let 结束行 = 词[分号].line;
                    const 箭尾起 = 形态.箭头 ? 形态.起 + 2 : 形态.起 + 1;
                    const 主体 = 找主体或分号(词, 箭尾起, 分号 + 1, 配对);
                    if (主体.类型 === "块") 结束行 = 词[主体.闭].line;
                    记录(成员名, "fn", 词[i].line, 结束行, 类名, false);
                }
            }
            i = 分号 + 1;
        }
    };

    // 解析一个作用域（顶层或 namespace）；只处理声明，不进入函数/类方法体。
    const 解析范围 = (起, 止) => {
        let i = 起;
        while (i < 止) {
            const 首 = 词[i];
            if (!首) break;
            if (首.t === "p" && (首.v === ";" || 首.v === "}" || 首.v === ")" || 首.v === "]")) {
                i++;
                continue;
            }
            if (首.t === "p" && 首.v === "@") {
                i = 跳过装饰器(词, i, 止, 配对);
                continue;
            }
            const 起始 = i;
            // 跳过 export/default/declare/async/abstract 等前导修饰符。
            let j = i;
            while (j < 止) {
                const t = 词[j];
                if (t.t === "id" && ["export", "default", "declare", "abstract"].includes(t.v)) {
                    j++;
                    continue;
                }
                if (t.t === "id" && t.v === "async") {
                    const 后 = 词[j + 1];
                    if (后?.t === "id" && (后.v === "function" || 后.v === "class")) {
                        j++;
                        continue;
                    }
                    if (后?.t === "id" && 后.v === "const") {
                        j++;
                        continue;
                    }
                }
                break;
            }
            let k = j;
            if (j >= 止) break;
            const 关键字 = 词[j].t === "id" ? 词[j].v : null;
            let 声明关键字 = 关键字;
            // const enum。
            if (关键字 === "const" && 词[j + 1]?.t === "id" && 词[j + 1].v === "enum") {
                k = j + 1;
                声明关键字 = "enum";
            }
            const 名节点 = 词[k + 1];

            if (声明关键字 === "const") {
                i = 解析变量(j, 止, "const");
                continue;
            }
            if (声明关键字 === "let" || 声明关键字 === "var") {
                i = 解析变量(j, 止, 关键字);
                continue;
            }
            if (声明关键字 === "function") {
                let 名下标 = j + 1;
                if (词[名下标]?.t === "p" && 词[名下标].v === "*") 名下标++;
                 const 名 = 词[名下标]?.t === "id" ? 词[名下标].v : "default";
                const 主体 = 找主体或分号(词, 名下标 + 1, 止, 配对, true);
                const 结束 = 主体.类型 === "无" ? 止 - 1 : 主体.闭;
                记录(名, "fn", 词[起始].line, 词[结束].line, null, false);
                i = 结束 + 1;
                continue;
            }
            if (声明关键字 === "interface" || 声明关键字 === "class" || 声明关键字 === "enum") {
                const 名 = 名节点?.t === "id" ? 名节点.v : "default";
                const 主体 = 找主体或分号(词, k + 2, 止, 配对, true);
                const 结束 = 主体.类型 === "无" ? 止 - 1 : 主体.闭;
                const 种类 = 声明关键字 === "interface" ? "interface" : 声明关键字 === "class" ? "class" : "enum";
                记录(名, 种类, 词[起始].line, 词[结束].line, null, false);
                if (声明关键字 === "class" && 主体.类型 === "块") 解析类体(主体.开 + 1, 主体.闭, 名);
                i = 结束 + 1;
                continue;
            }
            if (声明关键字 === "type") {
                const 名 = 名节点?.t === "id" ? 名节点.v : null;
                if (!名) {
                    i = j + 1;
                    continue;
                }
                const 分号 = 找分号(词, k + 2, 止, 配对);
                记录(名, "type", 词[起始].line, 词[分号].line, null, false);
                i = 分号 + 1;
                continue;
            }
            if (声明关键字 === "namespace" || 声明关键字 === "module") {
                const 名 = 名节点?.t === "id" ? 名节点.v : "module";
                const 主体 = 找主体或分号(词, k + 2, 止, 配对, true);
                const 结束 = 主体.类型 === "无" ? 止 - 1 : 主体.闭;
                记录(名, "mod", 词[起始].line, 词[结束].line, null, false);
                if (主体.类型 === "块") 解析范围(主体.开 + 1, 主体.闭);
                i = 结束 + 1;
                continue;
            }
            if (声明关键字 === "import") {
                const 分号 = 找分号(词, j + 1, 止, 配对);
                i = 分号 + 1;
                continue;
            }
            if (声明关键字 === "export") {
                if (词[j + 1]?.t === "p" && 词[j + 1].v === "{") {
                    const 闭 = 配对.get(j + 1);
                    i = (闭 !== undefined && 闭 < 止 ? 闭 : j + 1) + 1;
                    continue;
                }
                i = j + 1;
                continue;
            }
            // 未识别内容：跳过整组或到分号。
            i = 跳过未知(词, j, 止, 配对);
        }
    };

    解析范围(0, 词.length);
    return 结果;
}

// 按扩展名分派解析器，返回规范化的符号列表。
export function 解析源码(src, 扩展名) {
    const 语言 = 支持扩展名.get(String(扩展名).toLowerCase());
    if (语言 === "rust") return 解析Rust源码(src);
    if (语言 === "ts" || 语言 === "js") return 解析TS源码(src);
    return [];
}

// 递归收集目录下的受支持源码文件；目录与文件按名称排序，结果确定。
export function 收集源码文件(根) {
    const 结果 = [];
    const 遍历 = (目录) => {
        let 项列表;
        try {
            项列表 = readdirSync(目录, { withFileTypes: true });
        } catch {
            return;
        }
        项列表.sort((左, 右) => 左.name.localeCompare(右.name, "zh"));
        for (const 项 of 项列表) {
            const 绝对 = join(目录, 项.name);
            if (项.isDirectory()) {
                if (!跳过目录.has(项.name)) 遍历(绝对);
            } else if (项.isFile() && 支持扩展名.has(extname(项.name).toLowerCase())) {
                结果.push(绝对);
            }
        }
    };
    遍历(根);
    return 结果;
}

// 解析命令行参数；非法参数抛出 参数错误。
export function 解析命令行(argv) {
    const 选项 = { 路径: null, query: null, kinds: null, json: false, max: 默认上限, regex: false, 帮助: false };
    for (let i = 0; i < argv.length; i++) {
        const a = argv[i];
        if (a === "--json") {
            选项.json = true;
        } else if (a === "--regex") {
            选项.regex = true;
        } else if (a === "--help" || a === "-h") {
            选项.帮助 = true;
        } else if (a === "--query" || a === "-q") {
            if (i + 1 >= argv.length) throw new 参数错误("--query 缺少值");
            const 值 = argv[++i];
            if (值 === "") throw new 参数错误("--query 不能为空");
            选项.query = 值;
        } else if (a === "--kind" || a === "-k") {
            if (i + 1 >= argv.length) throw new 参数错误("--kind 缺少值");
            const 值 = argv[++i];
            const 列表 = 值.split(",").map((x) => x.trim()).filter(Boolean);
            if (列表.length === 0) throw new 参数错误("--kind 不能为空");
            for (const 种类 of 列表) {
                if (!全部种类.includes(种类)) throw new 参数错误(`未知 --kind：${种类}；可选：${全部种类.join(", ")}`);
            }
            选项.kinds = new Set(列表);
        } else if (a === "--max" || a === "-m") {
            if (i + 1 >= argv.length) throw new 参数错误("--max 缺少值");
            const 值 = argv[++i];
            if (!/^\d+$/.test(值) || Number(值) <= 0) throw new 参数错误(`--max 必须是正整数：${值}`);
            if (Number(值) > 最大上限) throw new 参数错误(`--max 不能超过 ${最大上限}：${值}`);
            选项.max = Number(值);
        } else if (a.startsWith("-")) {
            throw new 参数错误(`未知参数：${a}`);
        } else if (选项.路径 === null) {
            选项.路径 = a;
        } else {
            throw new 参数错误(`只能指定一个路径，多余参数：${a}`);
        }
    }
    if (!选项.帮助 && 选项.路径 === null) throw new 参数错误("缺少 <文件或目录>");
    return 选项;
}

// 根据 --query/--regex 构造匹配函数；支持 "/模式/标志" 写法与普通子串（忽略大小写）。
export function 构造匹配器(query, 强制正则) {
    if (query === null) return () => true;
    if (强制正则 || (query.length >= 2 && query.startsWith("/") && /^\/.*\/[a-z]*$/s.test(query))) {
        let 源 = query;
        let 标志 = "";
        if (!强制正则) {
            const 末 = query.lastIndexOf("/");
            源 = query.slice(1, 末);
            标志 = query.slice(末 + 1);
        }
        let 正则;
        try {
            正则 = new RegExp(源, 标志);
        } catch (错误) {
            throw new 参数错误(`无效正则：${错误.message}`);
        }
        return (文本) => {
            正则.lastIndex = 0;
            return 正则.test(文本);
        };
    }
    const 小写 = query.toLowerCase();
    return (文本) => 文本.toLowerCase().includes(小写);
}

// 把符号格式化为人类可读的一行（文件:起-止、kind、名称、所属 impl、test）。
function 格式化符号(符号) {
    const 尾 = [];
    if (符号.owner) 尾.push(`owner=${符号.owner}`);
    if (符号.test) 尾.push("test");
    return `${符号.file}:${符号.start}-${符号.end}\t${符号.kind}\t${符号.name}${尾.length ? "\t" + 尾.join(" ") : ""}`;
}

// 主流程，返回退出码；便于测试直接调用与 CLI 复用。
export function 主函数(argv) {
    let 选项;
    try {
        选项 = 解析命令行(argv);
    } catch (错误) {
        if (错误 instanceof 参数错误) {
            console.error(`[源代码大纲] 参数错误：${错误.message}`);
            return 2;
        }
        throw 错误;
    }
    if (选项.帮助) {
        console.log(帮助文本);
        return 0;
    }

    const 绝对 = resolve(process.cwd(), 选项.路径);
    if (!existsSync(绝对)) {
        console.error(`[源代码大纲] 路径不存在：${选项.路径}`);
        return 1;
    }

    let 文件列表;
    try {
        const 状态 = statSync(绝对);
        if (状态.isDirectory()) {
            文件列表 = 收集源码文件(绝对);
        } else if (状态.isFile()) {
            const 扩展名 = extname(绝对).toLowerCase();
            if (!支持扩展名.has(扩展名)) {
                console.error(`[源代码大纲] 不支持的源码类型：${选项.路径}（支持 .rs/.ts/.tsx/.mts/.cts/.mjs/.js/.jsx）`);
                return 1;
            }
            文件列表 = [绝对];
        } else {
            console.error(`[源代码大纲] 既不是文件也不是目录：${选项.路径}`);
            return 1;
        }
    } catch (错误) {
        console.error(`[源代码大纲] 读取路径失败：${错误.message}`);
        return 1;
    }

    let 匹配器;
    try {
        匹配器 = 构造匹配器(选项.query, 选项.regex);
    } catch (错误) {
        if (错误 instanceof 参数错误) {
            console.error(`[源代码大纲] 参数错误：${错误.message}`);
            return 2;
        }
        throw 错误;
    }

    const 全部符号 = [];
    for (const 文件 of 文件列表) {
        let 内容;
        try {
            内容 = readFileSync(文件, "utf8");
        } catch (错误) {
            console.error(`[源代码大纲] 读取源码失败：${文件}：${错误.message}`);
            return 1;
        }
        const 相对 = relative(process.cwd(), 文件).replaceAll("\\", "/");
        const 解析结果 = 解析源码(内容, extname(文件).toLowerCase());
        for (const 符号 of 解析结果) {
            全部符号.push({ file: 相对, start: 符号.start, end: 符号.end, kind: 符号.kind, name: 符号.name, owner: 符号.owner ?? null, test: 符号.test === true });
        }
    }

    const 筛选后 = [];
    for (const 符号 of 全部符号) {
        if (选项.kinds && !选项.kinds.has(符号.kind)) continue;
        const 目标文本 = 符号.owner ? `${符号.name} ${符号.owner}` : 符号.name;
        if (!匹配器(目标文本)) continue;
        筛选后.push(符号);
    }
    const 显示 = 筛选后.slice(0, 选项.max);
    const 截断 = 筛选后.length > 显示.length;

    if (选项.json) {
        console.log(
            JSON.stringify(
                {
                    input: 选项.路径,
                    files: 文件列表.length,
                    total: 全部符号.length,
                    matched: 筛选后.length,
                    shown: 显示.length,
                    truncated: 截断,
                    symbols: 显示.map((符号) => {
                        const 项 = { file: 符号.file, start: 符号.start, end: 符号.end, kind: 符号.kind, name: 符号.name };
                        if (符号.owner) 项.owner = 符号.owner;
                        if (符号.test) 项.test = true;
                        return 项;
                    }),
                },
                null,
                2,
            ),
        );
        return 0;
    }

    console.log(`[源代码大纲] ${文件列表.length} 个文件，共 ${全部符号.length} 个符号，匹配 ${筛选后.length} 条${截断 ? `，显示前 ${显示.length} 条` : ""}`);
    for (const 符号 of 显示) console.log(格式化符号(符号));
    if (截断) console.log(`[源代码大纲] 其余 ${筛选后.length - 显示.length} 条已省略；用 --query 缩小范围或 --max 调整（上限 ${最大上限}）。`);
    if (筛选后.length === 0) console.log("[源代码大纲] 没有匹配的符号。");
    return 0;
}

const 是入口 = Boolean(process.argv[1]) && resolve(process.argv[1]) === fileURLToPath(import.meta.url); // 被测试 import 时不执行。
if (是入口) {
    process.exitCode = 主函数(process.argv.slice(2));
}
