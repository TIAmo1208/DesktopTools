import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmdirSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { 解析Rust源码, 解析TS源码, 解析源码 } from "./源代码大纲.mjs";

const 脚本 = fileURLToPath(new URL("./源代码大纲.mjs", import.meta.url));
const 仓库根 = fileURLToPath(new URL("..", import.meta.url));

// 以子进程方式运行 CLI，返回退出码与标准输出/错误。
function 运行(参数, 工作目录 = 仓库根) {
    const 结果 = spawnSync(process.execPath, [脚本, ...参数], { cwd: 工作目录, encoding: "utf8" });
    return { code: 结果.status, stdout: 结果.stdout, stderr: 结果.stderr };
}

// 按行拆源码，用于核对符号起止行内容。
function 行数组(源) {
    return 源.split(/\r?\n/);
}

// 找到夹具中某段文本第一次出现的 1 基行号。
function 行号(源, 文本) {
    const 行 = 行数组(源);
    const 下标 = 行.findIndex((项) => 项.includes(文本));
    assert.notEqual(下标, -1, `夹具中找不到文本：${文本}`);
    return 下标 + 1;
}

// 按名称和种类筛选符号，要求至少命中一条。
function 取(符号列表, 名称, 种类) {
    const 命中 = 符号列表.filter((符号) => 符号.name === 名称 && (!种类 || 符号.kind === 种类));
    assert.ok(命中.length > 0, `期望至少一个符号 ${名称}${种类 ? `(${种类})` : ""}`);
    return 命中;
}

// 要求某名称只出现一次并返回对应符号。
function 唯一(符号列表, 名称, 种类) {
    const 命中 = 取(符号列表, 名称, 种类);
    assert.equal(命中.length, 1, `期望唯一符号 ${名称}${种类 ? `(${种类})` : ""}，实际 ${命中.length}`);
    return 命中[0];
}

let 临时根;

test.before(() => {
    临时根 = mkdtempSync(join(tmpdir(), "源代码大纲-"));
});

// 逐项删除临时目录：本机 Node 对顶层目录调用 rmSync({recursive:true}) 会原生崩溃。
function 删除临时目录(目录) {
    for (const 项 of readdirSync(目录, { withFileTypes: true })) {
        const 路径 = join(目录, 项.name);
        if (项.isDirectory()) 删除临时目录(路径);
        else unlinkSync(路径);
    }
    rmdirSync(目录);
}

test.after(() => {
    if (临时根) 删除临时目录(临时根);
});

// 在临时目录中写夹具文件，返回绝对路径。
function 写夹具(相对路径, 内容) {
    const 绝对 = join(临时根, 相对路径);
    mkdirSync(dirname(绝对), { recursive: true });
    writeFileSync(绝对, 内容, "utf8");
    return 绝对;
}

const rust夹具 = `// fn 假注释() {}
/* struct 假块注释 { }
   /* 嵌套注释 */ fn 假嵌套() {} */
#[derive(Debug)]
struct 配置<T>
where
    T: Clone,
{
    字段: T, // fn 假字段() {}
}

pub(crate) enum 模式 {
    甲,
    乙 { 值: i32 },
}

pub trait 能力: Send {
    fn 接口方法(&self);
}

type 别名<T> = Vec<T>;
pub const 上限: usize = 3;
static mut 计数: usize = 0;
mod 外部;

mod 工具 {
    pub fn 辅助() -> &'static str {
        "fn 假字符串() { }"
    }
    #[cfg(test)]
    mod 内部测试 {
        #[test]
        fn 嵌套测试() {}
    }
}

macro_rules! 生成 {
    ($名:ident) => { fn $名() {} };
}
生成!(假宏函数);

impl<T: Clone> 配置<T>
where
    T: Send,
{
    pub fn 新建(值: T) -> Self {
        let 空 = "";
        let 文本 = "fn 假方法() { }";
        let 原始 = r#"fn 假原始字符串() { "}" }"#;
        let 原始二 = r##"里边的 "# 不是结尾 fn 假原始二() {}"##;
        let 字符 = ['{', '}', '"', b'{', b'\\'', '\\u{7D}'];
        Self { 字段: 值 }
    }
    async fn 加载(&mut self) -> Result<(), String> {
        Ok(())
    }
    unsafe extern "C" fn 回调(&self) {}
}

impl 能力 for 配置<u8> {
    fn 接口方法(&self) {}
}

pub async fn 异步入口() {}
pub unsafe extern "C" fn 顶层外部() {}
#[test]
fn 顶层测试() {}
#[test]
#[ignore]
fn 忽略测试() {}
`;

test("Rust 大纲：识别声明、impl、mod、测试并屏蔽注释与各类字面量", () => {
    const 符号 = 解析Rust源码(rust夹具);
    const 行 = 行数组(rust夹具);

    // 多行泛型/where 的 struct：起始行在 struct 关键字，结束行在闭合花括号。
    const 结构 = 取(符号, "配置", "struct")[0];
    assert.equal(结构.start, 行号(rust夹具, "struct 配置<T>"));
    assert.equal(行[结构.end - 1].trim(), "}");
    assert.ok(结构.end > 结构.start + 3, "多行 where 签名应覆盖到结构体末尾");

    assert.equal(取(符号, "模式", "enum")[0].start, 行号(rust夹具, "enum 模式"));
    assert.equal(取(符号, "能力", "trait")[0].start, 行号(rust夹具, "trait 能力"));
    assert.equal(取(符号, "别名", "type")[0].start, 行号(rust夹具, "type 别名"));
    assert.equal(取(符号, "上限", "const")[0].start, 行号(rust夹具, "const 上限"));
    assert.equal(取(符号, "计数", "static")[0].start, 行号(rust夹具, "static mut 计数"));
    assert.equal(取(符号, "生成", "macro_rules")[0].start, 行号(rust夹具, "macro_rules! 生成"));

    // 外部模块单行结束；内部模块和测试语境。
    const 外部 = 取(符号, "外部", "mod")[0];
    assert.equal(外部.start, 行号(rust夹具, "mod 外部"));
    assert.equal(外部.end, 外部.start);
    const 工具 = 唯一(符号, "工具", "mod");
    assert.equal(工具.test, undefined);
    const 内部测试 = 唯一(符号, "内部测试", "mod");
    assert.equal(内部测试.test, true);
    const 嵌套测试 = 唯一(符号, "嵌套测试", "fn");
    assert.equal(嵌套测试.test, true);
    assert.ok(嵌套测试.start > 内部测试.start && 嵌套测试.end < 内部测试.end);

    // impl 目标类型（带泛型与 trait impl 两种）以及方法所属。
    const impl列表 = 符号.filter((符号) => 符号.kind === "impl" && 符号.name === "配置");
    assert.equal(impl列表.length, 2);
    const 新建 = 唯一(符号, "新建", "fn");
    assert.equal(新建.owner, "配置");
    assert.equal(新建.start, 行号(rust夹具, "pub fn 新建"));
    assert.equal(新建.test, undefined);
    // 空字符串 ""、原始字符串与字符字面量之后的声明仍应完整可见。
    assert.equal(唯一(符号, "加载", "fn").owner, "配置");
    assert.equal(唯一(符号, "回调", "fn").owner, "配置");
    assert.ok(取(符号, "接口方法", "fn").some((符号) => 符号.owner === "配置"));
    assert.equal(唯一(符号, "异步入口", "fn").start, 行号(rust夹具, "pub async fn 异步入口"));
    assert.equal(唯一(符号, "顶层外部", "fn").start, 行号(rust夹具, "pub unsafe extern"));
    assert.equal(唯一(符号, "辅助", "fn").start, 行号(rust夹具, "pub fn 辅助"));

    // #[test] 与 #[ignore] 组合仍标记测试。
    assert.equal(唯一(符号, "顶层测试", "fn").test, true);
    assert.equal(唯一(符号, "忽略测试", "fn").test, true);

    // 注释、字符串、原始字符串、宏体/宏调用里的伪声明不能被报告。
    const 名称集合 = new Set(符号.map((符号) => 符号.name));
    for (const 假名 of ["假注释", "假块注释", "假嵌套", "假字段", "假字符串", "假方法", "假原始字符串", "假原始二", "假宏函数", "假接口方法", "$名"]) {
        assert.ok(!名称集合.has(假名), `不应报告伪符号：${假名}`);
    }
    // trait 内的方法声明归属 trait，impl 里的实现归属目标类型。
    const 接口方法列表 = 符号.filter((符号) => 符号.name === "接口方法");
    assert.equal(接口方法列表.length, 2);
    assert.ok(接口方法列表.some((符号) => 符号.owner === "能力"));
    assert.ok(接口方法列表.some((符号) => 符号.owner === "配置"));
    // 所有符号的起止行均落在文件范围内。
    const 总行 = 行.length;
    for (const 条目 of 符号) {
        assert.ok(条目.start >= 1 && 条目.end >= 条目.start && 条目.end <= 总行, `行号越界：${JSON.stringify(条目)}`);
    }
});

const ts夹具 = `// function 假注释() {}
/* interface 假注释类型 { a: string } */
interface 配置 {
    名称: string;
    回调: (值: number) => void;
}

export type 联合 = "甲" | "乙" | { 字段: string; 嵌套: { 值: number } };

export enum 模式 {
    甲 = "甲",
    乙 = "乙",
}

export const enum 常量枚举 {
    甲 = 1,
    乙 = 2,
}

namespace 命名空间 {
    export const 值 = 1;
}

export async function 顶层函数<T extends { 键: string }>(
    参数: T,
    选项: { 启用: boolean } = { 启用: true },
): Promise<{ 结果: T }> {
    const 假局部变量 = "function 假字符串() {}";
    const 模板 = \`function 假模板() { \${参数.键} }\`;
    const 正则 = /function 假正则\\(\\) \\{ \\{/g;
    return { 结果: 参数 };
}

export const 箭头 = async (路径: string): Promise<void> => {
    const 元素 = <div data-x="}">{路径}</div>;
    void 元素;
};

export const 普通常量 = 42;
const 多行类型: { 名称: string; 列表: string[] } = {
    名称: "x",
    列表: [],
};

export class 服务<T> extends 基类 implements 接口 {
    private 状态: T;
    constructor(状态: T) {
        super();
        this.状态 = 状态;
    }
    @装饰({ 键: "}" })
    async 保存(值: T): Promise<void> {
        const 假类内函数 = "function 假类方法() {}";
        void 值;
        void 假类内函数;
    }
    处理器 = (事件: Event): void => {
        void 事件;
    };
    get 当前(): T {
        return this.状态;
    }
}

export default function 默认导出(参数: number): number {
    return 参数 + 1;
}
`;

test("TS/TSX 大纲：识别接口、类型、类方法、箭头函数并屏蔽注释/模板/正则/JSX", () => {
    const 符号 = 解析TS源码(ts夹具);
    const 行 = 行数组(ts夹具);

    const 接口 = 唯一(符号, "配置", "interface");
    assert.equal(接口.start, 行号(ts夹具, "interface 配置"));
    assert.equal(行[接口.end - 1].trim(), "}");

    assert.equal(唯一(符号, "联合", "type").start, 行号(ts夹具, 'export type 联合'));
    assert.equal(唯一(符号, "模式", "enum").start, 行号(ts夹具, "export enum 模式"));
    assert.equal(唯一(符号, "常量枚举", "enum").start, 行号(ts夹具, "export const enum 常量枚举"));
    assert.equal(唯一(符号, "命名空间", "mod").start, 行号(ts夹具, "namespace 命名空间"));
    assert.equal(唯一(符号, "值", "const").start, 行号(ts夹具, "export const 值 = 1"));

    // 多行泛型参数 + 泛型返回类型中的对象字面量不能被误判为函数体。
    const 顶层函数 = 唯一(符号, "顶层函数", "fn");
    assert.equal(顶层函数.start, 行号(ts夹具, "export async function 顶层函数"));
    assert.ok(顶层函数.end > 行号(ts夹具, "return { 结果: 参数 }"), "函数结束行应在函数体末尾");
    assert.equal(行[顶层函数.end - 1].trim(), "}");

    const 箭头 = 唯一(符号, "箭头", "fn");
    assert.equal(箭头.start, 行号(ts夹具, "export const 箭头"));
    assert.ok(箭头.end > 行号(ts夹具, "<div data-x"));
    assert.equal(行[箭头.end - 1].trim(), "};");

    assert.equal(唯一(符号, "普通常量", "const").start, 行号(ts夹具, "export const 普通常量"));
    const 多行类型 = 唯一(符号, "多行类型", "const");
    assert.equal(多行类型.start, 行号(ts夹具, "const 多行类型"));
    assert.equal(行[多行类型.end - 1].trim(), "};");

    // 类与成员：constructor / async 方法 / 箭头字段 / getter。
    const 类 = 唯一(符号, "服务", "class");
    assert.equal(类.start, 行号(ts夹具, "export class 服务"));
    assert.equal(行[类.end - 1].trim(), "}");
    for (const 方法名 of ["constructor", "保存", "处理器", "当前"]) {
        const 方法 = 唯一(符号, 方法名, "fn");
        assert.equal(方法.owner, "服务", `${方法名} 应归属类 服务`);
        assert.ok(方法.start > 类.start && 方法.end <= 类.end, `${方法名} 行号应落在类内`);
    }
    assert.equal(唯一(符号, "保存", "fn").start, 行号(ts夹具, "async 保存"));

    const 默认导出 = 唯一(符号, "默认导出", "fn");
    assert.equal(默认导出.start, 行号(ts夹具, "export default function 默认导出"));

    // 注释、字符串、模板字面量、正则与局部的伪声明不应出现。
    const 名称集合 = new Set(符号.map((符号) => 符号.name));
    for (const 假名 of ["假注释", "假注释类型", "假局部变量", "假字符串", "假模板", "假正则", "假类内函数", "假类方法", "基类", "接口"]) {
        assert.ok(!名称集合.has(假名), `不应报告伪符号：${假名}`);
    }
    const 总行 = 行.length;
    for (const 条目 of 符号) {
        assert.ok(条目.start >= 1 && 条目.end >= 条目.start && 条目.end <= 总行, `行号越界：${JSON.stringify(条目)}`);
    }
});

test("解析源码按扩展名分派，并支持 .mjs/.js", () => {
    const js = "export function 入口() {\n    return 1;\n}\nconst 回调 = () => 2;\n";
    for (const 扩展名 of [".ts", ".tsx", ".mts", ".cts", ".mjs", ".js"]) {
        const 符号 = 解析源码(js, 扩展名);
        assert.equal(唯一(符号, "入口", "fn").start, 1);
        assert.equal(唯一(符号, "回调", "fn").start, 4);
    }
    assert.deepEqual(解析源码("fn x() {}", ".txt"), []);
});

test("目录扫描：路径相对、递归、跳过依赖目录且结果确定", () => {
    写夹具("扫描/a/一.rs", "pub fn 甲() {}\n");
    写夹具("扫描/b/二.tsx", "export const 乙 = () => 1;\nexport function 丙() {}\n");
    写夹具("扫描/node_modules/跳过.ts", "export function 不应出现() {}\n");
    写夹具("扫描/说明.txt", "fn 不应出现() {}\n");
    写夹具("空目录/说明.txt", "没有源码\n");

    const 结果 = 运行(["扫描", "--json", "--max", "20"], 临时根);
    assert.equal(结果.code, 0, 结果.stderr);
    const 数据 = JSON.parse(结果.stdout);
    assert.equal(数据.files, 2);
    assert.equal(数据.truncated, false);
    assert.deepEqual(
        数据.symbols.map((符号) => `${符号.file}:${符号.kind}:${符号.name}`),
        ["扫描/a/一.rs:fn:甲", "扫描/b/二.tsx:fn:乙", "扫描/b/二.tsx:fn:丙"],
    );
    assert.ok(!结果.stdout.includes("不应出现"));
    for (const 符号 of 数据.symbols) assert.ok(!符号.file.includes("\\"), "路径分隔符应统一为 /");

    const 空 = 运行(["空目录", "--json"], 临时根);
    assert.equal(空.code, 0);
    assert.equal(JSON.parse(空.stdout).files, 0);
    assert.deepEqual(JSON.parse(空.stdout).symbols, []);
});

test("CLI 查询、kind、max、json 与无匹配", () => {
    const 文件 = 写夹具("查询/样式.rs", "pub struct 配置 { 值: i32 }\nimpl 配置 {\n    pub fn 新建() -> Self { Self { 值: 0 } }\n    pub fn 读取(&self) -> i32 { self.值 }\n}\n");
    写夹具("查询/组件.tsx", "export interface 配置视图 { 名称: string }\nexport function 渲染() {}\n");

    // 子串（不区分大小写）与所属 impl 都能匹配。
    const 子串 = 运行([文件, "--json", "--query", "配置"]);
    assert.equal(子串.code, 0, 子串.stderr);
    const 子串数据 = JSON.parse(子串.stdout);
    assert.ok(子串数据.symbols.some((符号) => 符号.name === "配置" && 符号.kind === "struct"));
    assert.ok(子串数据.symbols.some((符号) => 符号.name === "新建" && 符号.owner === "配置"));

    // /正则/ 写法只按符号名匹配。
    const 正则 = 运行([文件, "--json", "--query", "/^配置$/"]);
    assert.equal(正则.code, 0, 正则.stderr);
    const 正则数据 = JSON.parse(正则.stdout);
    assert.deepEqual(
        正则数据.symbols.map((符号) => `${符号.kind}:${符号.name}`).sort(),
        ["impl:配置", "struct:配置"],
    );

    // --kind 过滤与 --regex 强制正则。
    const 仅函数 = 运行([文件, "--json", "--kind", "fn"]);
    const 仅函数数据 = JSON.parse(仅函数.stdout);
    assert.ok(仅函数数据.symbols.length === 2);
    assert.ok(仅函数数据.symbols.every((符号) => 符号.kind === "fn" && 符号.owner === "配置"));

    const 强制正则 = 运行([文件, "--json", "--regex", "--query", "新建|读取"]);
    assert.equal(强制正则.code, 0, 强制正则.stderr);
    assert.deepEqual(JSON.parse(强制正则.stdout).symbols.map((符号) => 符号.name), ["新建", "读取"]);

    // --max 有界，JSON 标记截断，人类输出有截断提示。
    const 截断 = 运行([文件, "--json", "--max", "2"]);
    const 截断数据 = JSON.parse(截断.stdout);
    assert.equal(截断数据.shown, 2);
    assert.equal(截断数据.symbols.length, 2);
    assert.equal(截断数据.truncated, true);
    assert.ok(截断数据.matched > 2);
    const 人类 = 运行([文件, "--max", "2"]);
    const 人类行 = 人类.stdout.trim().split(/\r?\n/);
    assert.equal(人类行.length, 4, "摘要 + 2 条符号 + 截断提示");
    assert.ok(人类行.at(-1).includes("已省略"));

    // 无匹配：退出码 0，JSON 空列表。
    const 无匹配 = 运行([文件, "--json", "--query", "不存在的符号"]);
    assert.equal(无匹配.code, 0);
    const 无匹配数据 = JSON.parse(无匹配.stdout);
    assert.equal(无匹配数据.matched, 0);
    assert.equal(无匹配数据.truncated, false);
    assert.deepEqual(无匹配数据.symbols, []);
    const 人类无匹配 = 运行([文件, "--query", "不存在的符号"]);
    assert.equal(人类无匹配.code, 0);
    assert.ok(人类无匹配.stdout.includes("没有匹配的符号"));
});

test("输入路径与参数错误退出码", () => {
    const 文本 = 写夹具("错误/说明.txt", "fn 假() {}\n");

    assert.equal(运行(["不存在/任何路径"]).code, 1);
    assert.ok(运行(["不存在/任何路径"]).stderr.includes("路径不存在"));

    const 不支持 = 运行([文本]);
    assert.equal(不支持.code, 1);
    assert.ok(不支持.stderr.includes("不支持的源码类型"));

    const 坏参数组 = [
        ["--wat"],
        ["--max", "0"],
        ["--max", "abc"],
        ["--max", "99999"],
        ["--kind", "nope"],
        ["--query"],
        ["路径A", "路径B"],
    ];
    for (const 参数 of 坏参数组) {
        const 结果 = 运行(参数);
        assert.equal(结果.code, 2, `参数应报 2：${参数.join(" ")}，实际 ${结果.code}，stderr=${结果.stderr}`);
        assert.ok(结果.stderr.includes("参数错误"));
    }
    // 无效正则也要退出 2，且必须已通过路径校验。
    const 文件 = 写夹具("错误/样本.rs", "fn 样例() {}\n");
    for (const 参数 of [
        [文件, "--query", "/[/"],
        [文件, "--regex", "--query", "("],
    ]) {
        const 结果 = 运行(参数);
        assert.equal(结果.code, 2, `无效正则应报 2：${参数.join(" ")}`);
        assert.ok(结果.stderr.includes("参数错误"));
    }

    const 帮助 = 运行(["--help"]);
    assert.equal(帮助.code, 0);
    assert.ok(帮助.stdout.includes("用法:"));
    assert.ok(帮助.stdout.includes("限制"));
});

test("真实大文件：resident.rs 与浮岛 mod.rs 的行号与源文一致且输出有界", () => {
    const 住宅路径 = "src-tauri/src/native_ui/render/platform/resident.rs";
    const 住宅源 = readFileSync(join(仓库根, 住宅路径), "utf8");
    const 住宅行 = 行数组(住宅源);
    const 住宅 = 运行([住宅路径, "--json", "--max", "1000"]);
    assert.equal(住宅.code, 0, 住宅.stderr);
    const 住宅数据 = JSON.parse(住宅.stdout);
    assert.equal(住宅数据.files, 1);
    assert.ok(住宅数据.total > 300, `resident.rs 符号数偏少：${住宅数据.total}`);
    assert.equal(住宅数据.truncated, false, "1000 上限下不应截断");

    const wake = 唯一(住宅数据.symbols, "wake_pump", "fn");
    assert.equal(wake.start, 行号(住宅源, "fn wake_pump()"));
    assert.ok(住宅行[wake.start - 1].includes("fn wake_pump"));
    // 用顶格右括号定位函数末行，避免把内部 if 或 unsafe 块的结尾当作函数结尾。
    assert.equal(wake.end, 住宅行.indexOf("}", wake.start) + 1);

    const 测试模块 = 住宅数据.symbols.find((符号) => 符号.kind === "mod" && 符号.name === "tests");
    assert.ok(测试模块, "应识别 mod tests");
    assert.equal(测试模块.test, true);
    assert.ok(住宅行[测试模块.start - 1].includes("mod tests"));
    const 测试函数 = 住宅数据.symbols.filter((符号) => 符号.kind === "fn" && 符号.test === true && 符号.start > 测试模块.start && 符号.end <= 测试模块.end);
    assert.ok(测试函数.length > 10, `mod tests 内应识别出多个测试函数，实际 ${测试函数.length}`);
    for (const 符号 of 测试函数) assert.ok(住宅行[符号.start - 1].includes("fn "));
    assert.ok(测试模块.end <= 住宅行.length);

    // 默认上限 200 条，输出体积受控。
    const 默认 = 运行([住宅路径, "--json"]);
    assert.equal(默认.code, 0);
    const 默认数据 = JSON.parse(默认.stdout);
    assert.equal(默认数据.symbols.length, 200);
    assert.equal(默认数据.truncated, true);
    assert.ok(默认.stdout.length < 100_000);
    const 人类默认 = 运行([住宅路径]);
    assert.ok(人类默认.stdout.split(/\r?\n/).length < 210);
    // 按符号定位后只输出少量行。
    const 查询 = 运行([住宅路径, "--query", "wake_pump"]);
    assert.equal(查询.code, 0);
    assert.ok(查询.stdout.split(/\r?\n/).length <= 4);
    assert.ok(查询.stdout.includes("fn\twake_pump"));

    const 浮岛路径 = "src-tauri/src/native_ui/render/widgets/island/mod.rs";
    const 浮岛源 = readFileSync(join(仓库根, 浮岛路径), "utf8");
    const 浮岛行 = 行数组(浮岛源);
    const 浮岛 = 运行([浮岛路径, "--json", "--max", "1000"]);
    assert.equal(浮岛.code, 0, 浮岛.stderr);
    const 浮岛数据 = JSON.parse(浮岛.stdout);
    assert.ok(浮岛数据.total > 150, `浮岛 mod.rs 符号数偏少：${浮岛数据.total}`);
    const timer = 唯一(浮岛数据.symbols, "timer_ticks", "fn");
    assert.equal(timer.start, 行号(浮岛源, "fn timer_ticks"));
    assert.ok(浮岛行[timer.start - 1].includes("fn timer_ticks"));
    const 状态实现 = 浮岛数据.symbols.find((符号) => 符号.kind === "impl" && 符号.name === "IslandState");
    assert.ok(状态实现, "应识别 impl IslandState");
    assert.equal(状态实现.start, 行号(浮岛源, "impl IslandState"));
    assert.ok(浮岛行[状态实现.start - 1].includes("impl IslandState"));
    assert.ok(状态实现.end <= 浮岛行.length);
});

test("真实 TSX：典型页面符号与源文行号一致", () => {
    const 路径 = "src/features/settings/plugins/PluginSettingsPage.tsx";
    const 源 = readFileSync(join(仓库根, 路径), "utf8");
    const 行 = 行数组(源);
    const 结果 = 运行([路径, "--json", "--max", "1000"]);
    assert.equal(结果.code, 0, 结果.stderr);
    const 数据 = JSON.parse(结果.stdout);
    assert.ok(数据.total > 10, `TSX 符号数偏少：${数据.total}`);
    const 页面 = 数据.symbols.find((符号) => 符号.kind === "fn" && 符号.name === "PluginSettingsPage");
    assert.ok(页面, "应识别 PluginSettingsPage");
    assert.equal(页面.start, 行号(源, "export const PluginSettingsPage"));
    assert.ok(行[页面.start - 1].includes("PluginSettingsPage"));
    const 接口 = 数据.symbols.find((符号) => 符号.kind === "interface" && 符号.name === "PluginLoopbackCredential");
    assert.ok(接口, "应识别 PluginLoopbackCredential 接口");
    assert.equal(接口.start, 行号(源, "interface PluginLoopbackCredential"));
    assert.ok(行[接口.start - 1].includes("interface PluginLoopbackCredential"));
    for (const 符号 of 数据.symbols) assert.ok(符号.end <= 行.length, `行号越界：${JSON.stringify(符号)}`);
});
