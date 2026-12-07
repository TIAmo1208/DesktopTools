// 旧 WebView 基准夹具：用只读对照项目的前端副本 + 桩桥在无头 Edge 里渲染真实旧 UI，
// 按「屏幕 × 尺寸 × 主题 × DPI × 状态」矩阵抓取每个元素的 getBoundingClientRect / getComputedStyle 与截图，
// 写出 `build/reference/`（不入库），并据此生成 `docs/design/原生还原契约.md`。
//
// 只读约束：对照项目只复制 `src`、`resources`、`index.html`，不改它的工作区、不提交。
// 证据分级：本脚本产出的是「浏览器布局证据」；真机观感与原生渲染仍需另行取证。
import { execFile, execFileSync, spawn } from "node:child_process"; // 构建对照前端、启动/回收无头浏览器。
import { createHash } from "node:crypto"; // 对照副本戳记。
import { existsSync } from "node:fs"; // 探测浏览器与产物。
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"; // 对照副本、截图与结果落盘。
import { createServer, request } from "node:http"; // 静态服务与 CDP 探测。
import { extname, join, resolve } from "node:path"; // 路径拼接。
import { fileURLToPath } from "node:url"; // 由模块地址推导仓库根。

// 退出码语义与其它取证脚本一致：0 全部完成，1 有覆盖/几何断言失败，2 环境问题。
const 退出码 = { 通过: 0, 失败: 1, 环境: 2 };

const 仓库根 = resolve(fileURLToPath(new URL(".", import.meta.url)), ".."); // scripts/ 的上级即仓库根。
const 默认对照目录 = resolve(仓库根, "..", "DesktopTools_temp", "DesktopTools"); // 只读对照项目。
const 默认输出根 = join(仓库根, "build", "reference");
const 对照副本 = join(默认输出根, "对照前端"); // 构建缓存固定在仓库内，以便解析 node_modules。
const 契约路径 = join(仓库根, "docs", "design", "原生还原契约.md");
const 清单路径 = join(仓库根, "scripts", "几何元素清单.json");
const 浏览器临时根 = join(仓库根, "build", "tmp");
const 几何模式 = "desktop-tools/geometry@1";
const 轮询间隔毫秒 = 100;
const 端点超时毫秒 = 30000;
const 页面稳定超时毫秒 = 20000;
// 格子在工作区里的落点与四周留白；截图与元素度量都以格子外框左上角为原点。
const 格子原点 = { x: 40, y: 40 };
const 页面留白 = 40;

const 用法 = `用法：node scripts/旧UI夹具.mjs [选项]
  --对照目录 <路径>   只读对照项目根（默认 ${默认对照目录}）
  --输出 <目录>       产物目录（默认 build/reference）
  --屏幕 <id,...>     只跑指定屏幕：music|portal|weather|collect-box|fence
  --跳过构建          复用已有对照前端构建产物
  --跳过截图          只抓几何（更快）
  --交互              额外跑交互骨架（点标题折叠 / 250ms 拖动落位 / 滚轮 / hover 工具列）
  --对比 <路径>       抓完后与原生几何导出 JSON 逐项比较，写出差异并打印摘要
  --只生成契约        不启动浏览器，直接由 build/reference/矩阵.json 重新生成契约
  --超时 <毫秒>       单页等待上限（默认 ${页面稳定超时毫秒}）
  --详细             打印每个变体的过程`;

// 打印用法并以环境码退出；参数错误不当成夹具失败。
function 参数错误(说明)
{
    console.error(`[环境] ${说明}`);
    console.error(用法);
    process.exit(退出码.环境);
}

// 逐项解析参数：所有影响运行范围与等待上限的输入都必须显式给出。
const 选项 = { 对照目录: 默认对照目录, 输出: 默认输出根, 屏幕: "", 跳过构建: false, 跳过截图: false, 交互: false, 对比: "", 只生成契约: false, 超时毫秒: 页面稳定超时毫秒, 详细: false };
const 原始参数 = process.argv.slice(2);
for (let 索引 = 0; 索引 < 原始参数.length; 索引 += 1)
{
    const 当前 = 原始参数[索引];
    if (当前 === "--对照目录") 选项.对照目录 = resolve(原始参数[(索引 += 1)] ?? "");
    else if (当前 === "--输出") 选项.输出 = resolve(原始参数[(索引 += 1)] ?? "");
    else if (当前 === "--屏幕") 选项.屏幕 = 原始参数[(索引 += 1)] ?? "";
    else if (当前 === "--跳过构建") 选项.跳过构建 = true;
    else if (当前 === "--跳过截图") 选项.跳过截图 = true;
    else if (当前 === "--交互") 选项.交互 = true;
    else if (当前 === "--对比") 选项.对比 = resolve(原始参数[(索引 += 1)] ?? "");
    else if (当前 === "--只生成契约") 选项.只生成契约 = true;
    else if (当前 === "--超时") 选项.超时毫秒 = Number(原始参数[(索引 += 1)]);
    else if (当前 === "--详细") 选项.详细 = true;
    else if (!当前) 参数错误("缺少参数");
    else 参数错误(`未知参数：${当前}`);
}
if (!Number.isFinite(选项.超时毫秒) || 选项.超时毫秒 <= 0) 参数错误("--超时需要正整数毫秒");

const 输出根 = 选项.输出;
const 截图目录 = join(输出根, "截图");
const 原始目录 = join(输出根, "原始");

// 有界等待：只等一次，不循环重试。
const 等待 = (毫秒) => new Promise((完成) => setTimeout(完成, 毫秒));

// 读取共享元素清单；两侧（夹具与原生导出）必须使用同一份键集合。
const 清单 = JSON.parse(await readFile(清单路径, "utf8"));
const 屏幕表 = 清单.屏幕;
const 矩阵 = 清单.矩阵;
const 选中屏幕 = 选项.屏幕 ? 选项.屏幕.split(",").map((id) => id.trim()).filter(Boolean) : Object.keys(屏幕表);
for (const id of 选中屏幕) if (!Object.hasOwn(屏幕表, id)) 参数错误(`未知屏幕：${id}（可用：${Object.keys(屏幕表).join("|")}）`);

// 主题与 DPI 轴来自清单，保证夹具与原生导出覆盖同一组合。
const 主题轴 = 矩阵.主题;
const DPI轴 = 矩阵.DPI;

// 单次 HTTP 读取（本机端点，绕开系统代理）。
function 取文本(地址, 超时毫秒 = 5000)
{
    return new Promise((完成, 失败) =>
    {
        const 目标 = new URL(地址);
        const 请求 = request({ host: 目标.hostname, port: 目标.port, path: `${目标.pathname}${目标.search}`, method: "GET", timeout: 超时毫秒 }, (响应) =>
        {
            let 体 = "";
            响应.setEncoding("utf8");
            响应.on("data", (块) => (体 += 块));
            响应.on("end", () => (响应.statusCode >= 400 ? 失败(new Error(`HTTP ${响应.statusCode} ${目标.pathname}`)) : 完成(体)));
        });
        请求.on("timeout", () => 请求.destroy(new Error(`请求超时 ${超时毫秒}ms`)));
        请求.on("error", 失败);
        请求.end();
    });
}

// 在仓库 node_modules 里找 vite；找不到按环境问题处理，不去装依赖。
function 定位Vite()
{
    const 路径 = join(仓库根, "node_modules", "vite", "bin", "vite.js");
    if (!existsSync(路径)) throw new Error(`未找到 vite（${路径}）；请先在仓库根执行 npm install`);
    return 路径;
}

// 找本机 Edge；DESKTOP_TOOLS_EDGE 可覆盖。
function 定位浏览器()
{
    const 候选 = [
        process.env.DESKTOP_TOOLS_EDGE,
        join(process.env["ProgramFiles(x86)"] ?? "", "Microsoft", "Edge", "Application", "msedge.exe"),
        join(process.env.ProgramFiles ?? "", "Microsoft", "Edge", "Application", "msedge.exe"),
    ].filter(Boolean);
    const 命中 = 候选.map((路径) => resolve(路径)).find((路径) => existsSync(路径));
    if (!命中) throw new Error("未找到 Edge；可用 DESKTOP_TOOLS_EDGE 指定 msedge.exe 路径");
    return 命中.replaceAll("\\", "/");
}

// 对照前端版本戳：git HEAD + 清单版本 + 本脚本内容摘要；任一项变化都重建副本。
async function 对照版本(对照目录)
{
    const 摘要 = createHash("sha256");
    摘要.update(JSON.stringify(清单));
    摘要.update(await readFile(new URL(import.meta.url), "utf8"));
    let git = "";
    try
    {
        git = (await 执行("git", ["-C", 对照目录, "rev-parse", "HEAD"])).trim();
    }
    catch
    {
        git = "no-git";
    }
    return { git, 内容: 摘要.digest("hex") };
}

// 执行外部命令并把 stdout 交给调用方；非 0 退出统一抛错（由调用方决定是否环境问题）。
function 执行(命令, 参数, 选项参数 = {})
{
    return new Promise((完成, 失败) =>
    {
        execFile(命令, 参数, { cwd: 仓库根, windowsHide: true, maxBuffer: 32 * 1024 * 1024, ...选项参数 }, (错误, 标准输出, 标准错误) =>
        {
            if (错误) 失败(Object.assign(new Error(`${命令} ${参数.join(" ")} 失败：${标准错误 || 错误.message}`), { 标准输出, 标准错误 }));
            else 完成(标准输出);
        });
    });
}

// 准备对照前端副本：只复制运行所需的 `src`、`resources` 与 `index.html`，依赖从主仓 node_modules 向上解析。
async function 准备对照前端()
{
    const 戳路径 = join(对照副本, ".fixture-stamp.json");
    const 期望 = await 对照版本(选项.对照目录);
    if (选项.跳过构建 && existsSync(join(对照副本, "dist", "index.html"))) return;
    if (existsSync(戳路径) && existsSync(join(对照副本, "dist", "index.html")))
    {
        const 已有 = JSON.parse(await readFile(戳路径, "utf8").catch(() => "{}"));
        if (已有.git === 期望.git && 已有.内容 === 期望.内容)
        {
            if (选项.详细) console.log("[对照] 副本与产物已是最新，跳过重建");
            return;
        }
    }
    if (!existsSync(join(选项.对照目录, "src", "main.tsx"))) throw new Error(`对照目录不像旧前端：缺少 src/main.tsx（${选项.对照目录}）`);
    await rm(对照副本, { recursive: true, force: true });
    await mkdir(对照副本, { recursive: true });
    await cp(join(选项.对照目录, "src"), join(对照副本, "src"), { recursive: true });
    await cp(join(选项.对照目录, "resources"), join(对照副本, "resources"), { recursive: true });
    await cp(join(选项.对照目录, "index.html"), join(对照副本, "index.html"));
    await writeFile(
        join(对照副本, "vite.config.mjs"),
        `// 由 scripts/旧UI夹具.mjs 生成：以对照前端副本为 root，产物落在同目录 dist。\nimport path from "node:path";\nimport { fileURLToPath } from "node:url";\nimport { defineConfig } from "vite";\nconst dir = fileURLToPath(new URL(".", import.meta.url));\nexport default defineConfig({ root: dir, base: "./", build: { outDir: path.join(dir, "dist"), emptyOutDir: true, target: "es2022" }, logLevel: "warn" });\n`,
    );
    console.log("[对照] 构建旧前端副本…");
    await 执行(process.execPath, [定位Vite(), "build", "--config", join(对照副本, "vite.config.mjs")]);
    await writeFile(戳路径, JSON.stringify({ ...期望, 构建时间: new Date().toISOString() }, null, 2));
}

// 静态服务对照前端产物；只读、本机回环、随机端口。
function 起服务(根目录)
{
    const 类型 = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".svg": "image/svg+xml", ".png": "image/png", ".jpg": "image/jpeg", ".woff2": "font/woff2", ".woff": "font/woff", ".ttf": "font/ttf", ".json": "application/json; charset=utf-8" };
    const 服务 = createServer(async (请求, 响应) =>
    {
        const 路径 = decodeURIComponent((请求.url ?? "/").split("?")[0]);
        const 文件 = join(根目录, 路径 === "/" ? "index.html" : 路径);
        try
        {
            const 体 = await readFile(文件);
            响应.setHeader("content-type", 类型[extname(文件)] ?? "application/octet-stream");
            响应.end(体);
        }
        catch
        {
            响应.statusCode = 404;
            响应.end("not found");
        }
    });
    return new Promise((完成) => 服务.listen(0, "127.0.0.1", () => 完成({ 服务, 端口: 服务.address().port })));
}

// 启动无头 Edge，等它写出调试端点；每轮一个独立 user-data-dir。
async function 起浏览器()
{
    await mkdir(浏览器临时根, { recursive: true });
    const 目录 = await mkdtemp(join(浏览器临时根, "edge-旧UI-"));
    const 端点文件 = join(目录, "DevToolsActivePort");
    const 进程 = spawn(
        定位浏览器(),
        ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${目录}`, "--no-first-run", "--no-default-browser-check", "--disable-gpu", "--hide-scrollbars", "--force-color-profile=srgb", "--font-render-hinting=none"],
        { stdio: ["ignore", "ignore", "pipe"], windowsHide: true, detached: true },
    );
    进程.unref();
    let 错误输出 = "";
    进程.stderr.on("data", (块) =>
    {
        错误输出 += 块.toString("utf8");
        if (错误输出.length > 20000) 错误输出 = 错误输出.slice(-20000);
    });
    const 截止 = Date.now() + 端点超时毫秒;
    while (Date.now() < 截止)
    {
        await 等待(轮询间隔毫秒);
        if (existsSync(端点文件))
        {
            const 端口 = (await readFile(端点文件, "utf8").catch(() => "")).split(/\r?\n/)[0].trim();
            if (/^\d+$/.test(端口)) return { 进程, 目录, 端口: Number(端口) };
        }
    }
    try
    {
        execFileSync("taskkill", ["/PID", String(进程.pid), "/T", "/F"], { stdio: "ignore" });
    }
    catch {}
    await rm(目录, { recursive: true, force: true }).catch(() => {});
    throw new Error(`等待 Edge 调试端点超时（${端点超时毫秒}ms）${错误输出 ? `\nEdge stderr：${错误输出.slice(-500)}` : ""}`);
}

// 连页面级 CDP：命令/响应按 id 配对，单条命令有界超时；事件留给调用方。
function 连页面(地址)
{
    return new Promise((完成, 失败) =>
    {
        const 套接字 = new WebSocket(地址);
        const 待响应 = new Map();
        const 事件 = [];
        let 序号 = 0;
        套接字.addEventListener("open", () =>
        {
            const 发送 = (方法, 参数) =>
                new Promise((解析, 拒绝) =>
                {
                    const id = (序号 += 1);
                    const 定时器 = setTimeout(() =>
                    {
                        待响应.delete(id);
                        拒绝(new Error(`CDP 命令 ${方法} 超时`));
                    }, 30000);
                    待响应.set(id, { 解析: (值) => (clearTimeout(定时器), 解析(值)), 拒绝: (错误) => (clearTimeout(定时器), 拒绝(错误)) });
                    套接字.send(JSON.stringify({ id, method: 方法, params: 参数 }));
                });
            套接字.addEventListener("message", (消息事件) =>
            {
                const 消息 = JSON.parse(消息事件.data);
                if (消息.id && 待响应.has(消息.id))
                {
                    const 条目 = 待响应.get(消息.id);
                    待响应.delete(消息.id);
                    if (消息.error) 条目.拒绝(new Error(JSON.stringify(消息.error)));
                    else 条目.解析(消息.result ?? {});
                }
                else if (消息.method) 事件.push(消息);
            });
            套接字.addEventListener("close", () => 事件.push({ method: "cdp-closed" }));
            完成({ 发送, 事件, 关闭: () => 套接字.close() });
        });
        套接字.addEventListener("error", () => 失败(new Error(`CDP 连接失败：${地址}`)));
    });
}

// 桩桥：把 Tauri command/event 换成清单驱动的自包含 fixture；只实现夹具需要的命令与事件。
const 桩桥源码 = String.raw`
(() => {
    const 参数 = new URLSearchParams(location.search);
    let fixture = {};
    try { fixture = JSON.parse(decodeURIComponent(参数.get("fixture") || "%7B%7D")); } catch (错误) { console.error("[fixture] 载荷解析失败", 错误); }
    const 监听表 = new Map();
    const 派发 = (名称, 载荷) => {
        for (const 处理 of 监听表.get(名称) || []) {
            try { 处理(载荷); } catch (错误) { console.error("[fixture] 事件处理失败", 名称, 错误); }
        }
    };
    const 初始事件 = {
        "preferences-changed": fixture.preferences,
        "component-runtime-changed": fixture.runtime,
        "workspace-snapshot-changed": fixture.workspace,
        "desktop-host-snapshot-changed": fixture.host,
        "desktop-item-snapshot-changed": fixture.items,
        "music-session-changed": fixture.music?.session ?? null,
        "music-timeline-changed": fixture.music?.details ?? { timeline: null, lyrics: [] },
        "weather-forecast-changed": fixture.weather?.forecast,
        "weather-configuration-changed": null,
        "collect-items-changed": null,
        "folder-portal-changed": { subscription: 1 },
        "desktop-refresh-policy-changed": { revision: 1, locked: false },
    };
    // 交互骨架上真实提交的布局命令：在本地快照上按最小规则应用，返回新快照。
    const 应用命令 = (命令) => {
        const 快照 = fixture.workspace;
        if (!命令 || typeof 命令 !== "object") return 快照;
        const 改 = (目标, 字段) => Object.assign(目标, 字段);
        if (命令.type === "set-tile-appearance") {
            const 键 = 命令.target?.type === "fence" ? "fence:" + 命令.target.fenceId : "component:" + 命令.target?.componentId;
            const 现有 = { title: null, titleMode: "fixed", buttonMode: "hover", collapsed: false, autoExpand: false, ...(快照.tileAppearances?.[键] || {}) };
            // change 是单字段变更（title / title-mode / button-mode / collapsed / auto-expand），不是补丁对象。
            const 字段 = { title: "title", "title-mode": "titleMode", "button-mode": "buttonMode", collapsed: "collapsed", "auto-expand": "autoExpand" }[命令.change?.type];
            if (字段) 现有[字段] = 命令.change.value;
            快照.tileAppearances = { ...(快照.tileAppearances || {}), [键]: 现有 };
        } else if (命令.type === "update-component-bounds") {
            const 项 = (快照.components || []).find((组件) => 组件.instanceId === 命令.instanceId);
            if (项) 项.bounds = { ...项.bounds, ...命令.bounds };
        } else if (命令.type === "update-component-state") {
            const 项 = (快照.components || []).find((组件) => 组件.instanceId === 命令.instanceId);
            if (项) { 项.state = 命令.state; 项.stateVersion = (项.stateVersion || 0) + 1; }
        } else if (命令.type === "move-component" || 命令.type === "update-component-bounds") {
            const 项 = (快照.components || []).find((组件) => 组件.instanceId === 命令.instanceId);
            if (项 && 命令.bounds) 项.bounds = { ...项.bounds, ...命令.bounds };
        } else if (命令.type === "update-fence-bounds" || 命令.type === "move-fence" || 命令.type === "resize-fence") {
            const 项 = (快照.fences || []).find((围栏) => 围栏.id === (命令.fenceId ?? 命令.id));
            if (项) 项.bounds = { ...项.bounds, ...(命令.bounds || {}) };
        } else if (命令.type === "update-folder-portal-bounds") {
            const 项 = (快照.folderPortals || []).find((门户) => 门户.id === 命令.portalId);
            if (项) 项.bounds = { ...项.bounds, ...命令.bounds };
        } else if (命令.type === "set-fence-sort") {
            const 项 = (快照.fences || []).find((围栏) => 围栏.id === 命令.fenceId);
            if (项) 项.sortMode = 命令.sortMode;
        }
        快照.revision = (快照.revision || 0) + 1;
        return 快照;
    };
    const 应答表 = {
        get_preferences: fixture.preferences,
        get_settings: { preferences: fixture.preferences, autostart: false, version: "fixture", debugBuild: true },
        get_windows_accent_color: null,
        get_component_runtime_snapshot: fixture.runtime,
        get_workspace_snapshot: fixture.workspace,
        get_desktop_host_snapshot: fixture.host,
        get_desktop_item_snapshot: fixture.items,
        get_application_snapshot: { status: "ready", desktopItemSnapshot: fixture.items },
        get_foreground_snapshot: { revision: 1, locked: false },
        get_collect_items: fixture.collect?.items ?? [],
        get_current_music_session: fixture.music?.session ?? null,
        get_music_details: fixture.music?.details ?? { timeline: null, lyrics: [] },
        list_weather_sources: fixture.weather?.sources ?? [],
        get_weather_cities: fixture.weather?.cities ?? [],
        get_weather_forecast: fixture.weather?.forecast ?? null,
        weather_settings: fixture.weather?.settings ?? { sessionId: null, cities: [], checks: [], sources: [] },
        get_folder_portal_snapshot: fixture.portal?.snapshot ?? { rootPath: "", currentPath: "", accessible: false, items: [], error: null },
        read_collect_image: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
        get_desktop_item_image: null,
        watch_folder_portal: 1,
        subscribe_weather: 1,
        unsubscribe_weather: null,
        publish_desktop_host_readiness: fixture.host,
        update_desktop_host_hit_map: fixture.host,
        record_desktop_host_input_probe: fixture.host,
        record_desktop_host_renderer_heartbeat: fixture.host,
        begin_desktop_host_input_drag: fixture.host,
        end_desktop_host_input_drag: fixture.host,
        apply_workspace_command: null,
        apply_workspace_interaction: null,
    };
    window.__DESKTOP_TOOLS_NATIVE__ = {
        isRefreshPaused: () => false,
        invoke: async (命令, 载荷) => {
            // 失败与挂起状态：用于「加载中」「读取错误」两类状态，命令名由 fixture 指定。
            if ((fixture.failures || []).includes(命令)) throw new Error("fixture 指定读取失败");
            if ((fixture.pending || []).includes(命令)) return new Promise(() => {});
            if (命令 === "apply_workspace_command") return 应用命令(载荷?.command);
            if (命令 === "apply_workspace_interaction") return fixture.workspace;
            const 应答 = 应答表[命令];
            if (应答 !== undefined) return 应答;
            console.warn("[fixture] 未桩命令:", 命令, 载荷);
            return null;
        },
        listen: async (名称, 处理) => {
            if (!监听表.has(名称)) 监听表.set(名称, new Set());
            监听表.get(名称).add(处理);
            // 原生桥的订阅自带初读：清单里登记过的事件（含 null 载荷）都要在订阅后补一次。
            if (Object.hasOwn(初始事件, 名称)) setTimeout(() => 处理(初始事件[名称]), 0);
            return () => 监听表.get(名称)?.delete(处理);
        },
        dispatch: 派发,
    };
    window.__FIXTURE__ = fixture;
    window.__FIXTURE_DISPATCH__ = 派发;
})();
`;

// 在页面内执行，保留 CSSOM 的单位、复合值、多段动效与缓动参数。
export function 读取绘制样式(样式)
{
    const 字段 = ["display", "flex-direction", "gap", "padding", "align-items", "font-size", "line-height", "font-weight", "border-radius", "background", "opacity", "transition", "animation", "transition-timing-function", "animation-timing-function"];
    return Object.fromEntries(字段.map((键) => [键, 样式.getPropertyValue(键)]));
}

// 页面内度量：按共享清单逐键读取 rect 与计算样式，并附一份完整 DOM 结构快照。
const 页面度量函数 = String.raw`
(window.__FIXTURE_MEASURE__ = (规格) => {
    const 格子 = document.querySelector(规格.scope || ".desktop-tile");
    if (!格子) return { error: "no-tile", url: location.href, body: document.body.innerText.slice(0, 400) };
    const 原点 = 格子.getBoundingClientRect();
    const 圆整 = (值) => Math.round(值 * 100) / 100;
    const 颜色 = (值) => {
        if (!值 || 值 === "transparent") return null;
        const 取色 = (分量) => {
            const 两位 = (数值) => Math.max(0, Math.min(255, Math.round(数值))).toString(16).padStart(2, "0");
            return "#" + 两位(分量[0]) + 两位(分量[1]) + 两位(分量[2]) + 两位(分量[3] * 255);
        };
        // 现代 CSS 会产出 color(srgb ...)（color-mix 结果），分量是 0–1，需与 rgb() 分开换算。
        const 广色域 = String(值).match(/color\(srgb\s+([^)]+)\)/);
        if (广色域) {
            const 分量 = 广色域[1].split(/[ ,\/]+/).filter(Boolean).map(Number);
            if (分量.length < 3 || 分量.some((数值) => !Number.isFinite(数值))) return null;
            return 取色([分量[0] * 255, 分量[1] * 255, 分量[2] * 255, 分量.length > 3 ? 分量[3] : 1]);
        }
        const 匹配 = String(值).match(/rgba?\(([^)]+)\)/);
        if (!匹配) return null;
        const 分量 = 匹配[1].split(/[ ,\/]+/).filter(Boolean).map(Number);
        if (分量.length < 3 || 分量.some((数值) => !Number.isFinite(数值))) return null;
        if ((分量.length > 3 ? 分量[3] : 1) === 0) return null;
        return 取色([分量[0], 分量[1], 分量[2], 分量.length > 3 ? 分量[3] : 1]);
    };
    const 读取样式 = (${读取绘制样式.toString()});
    const 语义 = [];
    const 校验 = [];
    const 读元素 = (节点, 是文字, 条目, index) => {
        const 框 = 节点.getBoundingClientRect();
        const 样式 = getComputedStyle(节点);
        const 字重 = 样式.fontWeight === "normal" ? 400 : 样式.fontWeight === "bold" ? 700 : Number(样式.fontWeight);
        const rect = { x: 圆整(框.x - 原点.x), y: 圆整(框.y - 原点.y), width: 圆整(框.width), height: 圆整(框.height) };
        if (条目.spec) {
            语义.push({ key: 条目.key, index, style: 读取样式(样式) });
            校验.push({ key: 条目.key, index, rect });
        }
        return {
            present: true, rect,
            // 只有清单标记为文字的元素才比较字号/字重/文字色；容器的继承值没有还原意义。
            fontSize: 是文字 ? (Number.parseFloat(样式.fontSize) || null) : null,
            fontWeight: 是文字 && Number.isFinite(字重) ? 字重 : null,
            color: 是文字 ? 颜色(样式.color) : null,
            backgroundColor: 颜色(样式.backgroundColor),
            borderRadius: 样式.borderRadius === "0px" ? 0 : (Number.parseFloat(样式.borderRadius) || 0),
            opacity: Math.round(Number(样式.opacity) * 100) / 100,
        };
    };
    const 元素 = [];
    for (const 条目 of 规格.elements) {
        let 命中 = [];
        try {
            // 外框键直接取格子自身；querySelector 只查后代，取不到作用域本身。
            命中 = 条目.key === "frame" ? [格子] : (条目.multi ? [...格子.querySelectorAll(条目.selector)] : (格子.querySelector(条目.selector) ? [格子.querySelector(条目.selector)] : []));
        } catch { 命中 = []; }
        if (!命中.length) {
            if (条目.spec) {
                语义.push({ key: 条目.key, index: 0, style: null });
                校验.push({ key: 条目.key, index: 0, rect: null });
            }
            元素.push({ key: 条目.key, index: 0, present: false, rect: null, fontSize: null, fontWeight: null, color: null, backgroundColor: null, borderRadius: null, opacity: null });
            continue;
        }
        const 截取 = 条目.multi ? 命中.slice(0, 规格.multiLimit || 8) : 命中.slice(0, 1);
        截取.forEach((节点, 序号) => 元素.push({ key: 条目.key, index: 序号, ...读元素(节点, 条目.文字 === true, 条目, 序号) }));
    }
    // 完整 DOM 结构快照：保留类名、层级与关键样式，供后续人工复盘（不入契约）。
    const 结构 = [];
    const 遍历 = (节点, 深度) => {
        if (深度 > 8) return;
        const 样式 = getComputedStyle(节点);
        const 框 = 节点.getBoundingClientRect();
        结构.push({
            深度,
            标签: 节点.tagName.toLowerCase(),
            类名: typeof 节点.className === "string" ? 节点.className : "",
            rect: [圆整(框.x - 原点.x), 圆整(框.y - 原点.y), 圆整(框.width), 圆整(框.height)],
            字号: 样式.fontSize,
            字重: 样式.fontWeight,
            颜色: 样式.color,
            背景: 样式.backgroundColor,
            圆角: 样式.borderRadius,
            透明: 样式.opacity,
            文本: (节点.childElementCount ? "" : (节点.textContent || "").trim()).slice(0, 120),
        });
        for (const 子节点 of 节点.children) 遍历(子节点, 深度 + 1);
    };
    遍历(格子, 0);
    return { semantic: 语义, validation: 校验, 原点: { x: 原点.x, y: 原点.y }, 元素, 结构, 内容盒: (() => { const 盒 = 格子.querySelector(".official-component__content, .folder-portal-host__content") || 格子; const 框 = 盒.getBoundingClientRect(); return { x: 圆整(框.x - 原点.x), y: 圆整(框.y - 原点.y), width: 圆整(框.width), height: 圆整(框.height) }; })(), 页面宽高: { width: innerWidth, height: innerHeight }, devicePixelRatio: devicePixelRatio };
})(规格);
`;

// 组装每个屏幕/状态的 fixture 数据：一份 fixture 只描述一个格子，便于逐元素度量。
const 偏好基础 = {
    theme: "dark",
    desktopAppearance: { theme: "dark", accentColor: "#2563eb", useWindowsAccentColor: false },
    doubleClickToOpen: true,
    fontSize: 13,
    cornerRadius: 6,
    fontFamily: "Segoe UI Variable",
    musicEnabled: true,
    weatherEnabled: true,
    collectEnabled: true,
    musicSpectrumEnabled: true,
    musicLyricsEnabled: false,
    musicShowSource: true,
    collectAutoSaveOnExit: false,
    collectImagePreviewWidth: 78,
    clockEnabled: true,
    debugEnabled: false,
    componentSnap: false,
    interfaceAnimations: false,
    followSystemReducedMotion: false,
    folderPortalEnabled: true,
    pauseOnFocus: false,
    pauseOnFullscreen: false,
    islandEnabled: false,
};

// 造一条音乐会话；空态返回 null，界面按「无会话」降级。
function 音乐fixture(状态)
{
    const 会话 = 状态 === "无会话"
        ? null
        : {
              media: {
                  sessionId: "fixture-session",
                  title: "晴天",
                  artist: "周杰伦",
                  source: "Fixture 播放器",
                  playback: 状态 === "暂停" ? "paused" : "playing",
                  canPrevious: true,
                  canPlayPause: true,
                  canNext: true,
                  canSeek: true,
                  seekMinMs: 0,
                  seekMaxMs: 269000,
                  artworkUrl: null,
              },
          };
    return { session: 会话, details: { timeline: null, lyrics: [] } };
}

// 造天气数据：当前、小时与日预报都有值；时间以「本次运行前 5 分钟」为锚，保证数据不被判过期且「今天」可命中。
function 天气fixture()
{
    const 城市 = { id: "101010100", name: "北京", adm1: "北京市", adm2: "北京", country: "中国", lat: "39.90", lon: "116.41", tz: "Asia/Shanghai", fxLink: "" };
    const 锚点 = new Date(Date.now() - 5 * 60 * 1000); // 数据获取时刻：刚过期门槛之外，但仍在 24 小时展示期内。
    const 整点 = new Date(锚点);
    整点.setMinutes(0, 0, 0);
    const 小时 = Array.from({ length: 24 }, (_值, 索引) =>
    {
        const 时间 = new Date(整点.getTime() + 索引 * 60 * 60 * 1000);
        return { forecastTime: 时间.toISOString(), temperature: { value: 2 + (索引 % 7) }, condition: { text: "晴", code: String(100 + (索引 % 3)) } };
    });
    const 今天零点 = new Date(锚点);
    今天零点.setHours(0, 0, 0, 0);
    const 日 = Array.from({ length: 7 }, (_值, 索引) =>
    {
        const 起始 = new Date(今天零点.getTime() + 索引 * 24 * 60 * 60 * 1000);
        const 结束 = new Date(起始.getTime() + 24 * 60 * 60 * 1000);
        return {
            forecastStartTime: 起始.toISOString(),
            forecastEndTime: 结束.toISOString(),
            temperatureMin: { value: -3 + 索引 },
            temperatureMax: { value: 6 + 索引 },
            daytime: { condition: { text: "多云", code: "101" } },
        };
    });
    const 预报 = {
        source: "qweather",
        city: 城市,
        current: { temperature: { value: 3 }, condition: { text: "晴", code: "100" } },
        hourly: { hours: 小时 },
        daily: { days: 日 },
        attributions: ["和风天气"],
        fetchedAt: 锚点.getTime(),
        moduleFetchedAt: { current: 锚点.getTime(), hourly: 锚点.getTime(), daily: 锚点.getTime() },
        moduleErrors: {},
    };
    return {
        forecast: 预报,
        sources: [{ source: "qweather", address: "devapi.qweather.com", identity: {}, availability: "available", cities: [城市] }],
        cities: [城市],
        settings: { sessionId: null, cities: [], checks: [], sources: [] },
    };
}

// 造收集项：文字、图片与文件映射各一条，文字摘要足够长以检验三行摘要与滚动。
function 收集fixture(状态)
{
    if (状态 === "空") return { items: [] };
    const 条目 = [
        { name: "会议纪要.md", kind: "text", displayName: "会议纪要.md", path: null, content: "# 会议纪要\n\n讨论了原生还原契约、四件套前置与矩阵覆盖范围；结论是先把旧 UI 的硬指标固化，再逐屏对齐。\n\n- 音乐格：封面、标题、艺人、频谱\n- 门户：面包屑、列表、空态\n- 天气：四档结构与来源底栏", createdUnixMs: 1764561600000, pinned: true, available: true },
        { name: "桌面截图.png", kind: "image", displayName: "桌面截图.png", path: "C:\\fixture\\桌面截图.png", content: "", createdUnixMs: 1764561700000, pinned: false, available: true },
        { name: "资料映射.lnk", kind: "file", displayName: "资料映射.lnk", path: "C:\\fixture\\资料映射.lnk", content: "", createdUnixMs: 1764561800000, pinned: false, available: true },
        { name: "长文本.md", kind: "text", displayName: "长文本.md", path: null, content: "一行很长的摘要文本，用来验证收集箱条目的三行省略与行高节奏是否和旧 UI 一致；再补充一些字符让摘要必然溢出。", createdUnixMs: 1764561900000, pinned: false, available: true },
        { name: "不可用条目.md", kind: "text", displayName: "不可用条目.md", path: null, content: "", createdUnixMs: 1764562000000, pinned: false, available: false },
    ];
    return { items: 条目 };
}

// 造门户目录：条数超过一屏，目录与文件混合。
function 门户fixture(状态)
{
    const 根 = "C:\\资料";
    const 条目 = 状态 === "空目录" ? [] : Array.from({ length: 18 }, (_值, 索引) => ({ name: 索引 % 4 === 0 ? `项目文件夹 ${索引}` : `素材文件 ${索引}.pdf`, isDirectory: 索引 % 4 === 0, size: 索引 % 4 === 0 ? null : 1024 * (索引 + 1), modifiedUnix: 1764561600 + 索引 * 60 }));
    return { snapshot: { rootPath: 根, currentPath: 根, accessible: true, items: 条目, error: null } };
}

// 造围栏成员：桌面项目快照 + 围栏成员引用，数量超过可视高度以触发覆盖滚动条。
function 围栏fixture(状态)
{
    const 成员 = Array.from({ length: 36 }, (_值, 索引) => `::{fixture-item-${索引}}`);
    const 项目 = 成员.map((引用, 索引) => ({ stableReference: 引用, displayName: `项目 ${索引 + 1}`, systemImage: null, availability: "available" }));
    return {
        items: { revision: 1, items: 项目 },
        fence: { id: "fence-fixture", title: "项目资料", monitorId: "M1", projectionMonitorId: null, projectionBounds: null, bounds: { left: 格子原点.x, top: 格子原点.y, width: 480, height: 360 }, members: 成员, layoutMode: "tile", sortMode: "none", scrollTop: 0, collapsed: 状态 === "折叠", autoExpand: false, lastExpandedHeight: 360, zIndex: 1 },
    };
}

// 把屏幕/状态/尺寸/主题组装成一份完整 fixture。
function 造fixture(屏幕, 状态, 尺寸, 主题)
{
    const 偏好 = { ...偏好基础, theme: 主题, desktopAppearance: { ...偏好基础.desktopAppearance, theme: 主题 } };
    const 组件 = (id, 标题) => ({ instanceId: `inst-${id}`, componentId: id, monitorId: "M1", projectionMonitorId: null, projectionBounds: null, bounds: { left: 格子原点.x, top: 格子原点.y, width: 尺寸.宽, height: 尺寸.高 }, stateVersion: 1, state: null });
    const 注册 = (id, 入口) => ({ instanceId: `inst-${id}`, componentId: id, entry: 入口, authorizedCapabilities: [], status: "ready", error: null });
    const 基础工作区 = {
        schemaVersion: 1,
        revision: 1,
        grid: { left: 20, top: 60, columnWidth: 92, rowHeight: 112, rows: 9, columns: 13 },
        monitorGrids: [{ monitorId: "M1", grid: { left: 20, top: 60, columnWidth: 92, rowHeight: 112, rows: 9, columns: 13 } }],
        fences: [],
        unclassifiedItems: [],
        components: [],
        folderPortals: [],
        tileAppearances: {},
        interaction: { revision: 0, selectedItemIds: [], selectionAnchorId: null, keyboardFocus: { type: "background" } },
    };
    const 宿主 = {
        phase: "committed",
        committed: true,
        hosts: [{ monitor: { id: "M1", name: "主屏", primary: true, x: 0, y: 0, width: 1920, height: 1080, workX: 0, workY: 0, workWidth: 1920, workHeight: 1040, scaleFactor: 1, dpi: 96 }, readiness: { guardian: true, page: true, systemImages: true, pixels: true, input: true, hitMap: true } }],
    };
    const 公共 = { preferences: 偏好, host: 宿主, runtime: { revision: 1, manifests: [], instances: [], failures: [] } };
    if (屏幕 === "music")
    {
        const 实例 = 组件("official.music-control", "音乐控制");
        基础工作区.components = [实例];
        公共.runtime.instances = [注册("official.music-control", "official:music-control")];
        公共.music = 音乐fixture(状态);
        return { ...公共, workspace: 基础工作区, items: { revision: 1, items: [] } };
    }
    if (屏幕 === "weather")
    {
        const 实例 = 组件("official.weather", "天气");
        实例.state = { weatherSource: "qweather", weatherCityId: "101010100" }; // 格子状态键与旧前端契约一致。
        基础工作区.components = [实例];
        公共.runtime.instances = [注册("official.weather", "official:weather")];
        const 天气 = 天气fixture();
        if (状态 === "加载中") 公共.pending = ["get_weather_forecast"];
        else if (状态 === "错误") 公共.failures = ["get_weather_forecast"];
        if (状态 !== "加载中" && 状态 !== "错误") 公共.weather = 天气;
        else 公共.weather = { ...天气, forecast: null };
        return { ...公共, workspace: 基础工作区, items: { revision: 1, items: [] } };
    }
    if (屏幕 === "collect-box")
    {
        const 实例 = 组件("official.collect-box", "收集箱");
        基础工作区.components = [实例];
        公共.runtime.instances = [注册("official.collect-box", "official:collect-box")];
        if (状态 === "折叠") 基础工作区.tileAppearances["component:inst-official.collect-box"] = { title: null, titleMode: "fixed", buttonMode: "hover", collapsed: true, autoExpand: false };
        if (状态 === "读取错误") 公共.failures = ["get_collect_items"];
        else 公共.collect = 收集fixture(状态);
        return { ...公共, workspace: 基础工作区, items: { revision: 1, items: [] } };
    }
    if (屏幕 === "portal")
    {
        基础工作区.folderPortals = [{ id: "portal-fixture", rootPath: "C:\\资料", monitorId: "M1", bounds: { left: 格子原点.x, top: 格子原点.y, width: 尺寸.宽, height: 尺寸.高 }, zIndex: 0, appearance: { title: null, titleMode: "fixed", buttonMode: "hover", collapsed: false, autoExpand: false } }];
        if (状态 === "加载中") 公共.pending = ["get_folder_portal_snapshot"];
        else if (状态 === "错误") 公共.portal = { snapshot: { rootPath: "C:\\资料", currentPath: "C:\\资料", accessible: false, items: [], error: "拒绝访问" } };
        else 公共.portal = 门户fixture(状态);
        return { ...公共, workspace: 基础工作区, items: { revision: 1, items: [] } };
    }
    if (屏幕 === "fence")
    {
        const 围栏 = 围栏fixture(状态 === "折叠" ? "折叠" : "展开");
        围栏.fence.bounds = { left: 格子原点.x, top: 格子原点.y, width: 尺寸.宽, height: 尺寸.高 };
        基础工作区.fences = [围栏.fence];
        if (状态 === "选中") 基础工作区.interaction = { ...基础工作区.interaction, selectedItemIds: 围栏.fence.members.slice(0, 2) };
        return { ...公共, workspace: 基础工作区, items: 围栏.items };
    }
    throw new Error(`未知屏幕：${屏幕}`);
}

// 计算一个变体的页面视口：格子 + 四周留白；DPI 只改设备像素比。
function 视口(尺寸)
{
    return { width: 尺寸.宽 + 页面留白 * 2, height: 尺寸.高 + 页面留白 * 2 };
}

// 等待页面出现目标内容并稳定：轮询选择器，再等字体与连续两帧。
async function 等待页面(cdp, 屏幕, 状态, 截止毫秒)
{
    const 就绪选择器 = {
        music: [状态 === "无会话" ? ".music-control" : ".music-control__actions"],
        portal: [状态 === "错误" ? ".folder-portal__state--error" : 状态 === "有内容" ? ".folder-portal__items li" : ".folder-portal__state"],
        weather: [".weather-tile__current"],
        "collect-box": [状态 === "读取错误" ? ".collect-box__empty[role=\"alert\"]" : ".official-component__collect[data-collect-ready=\"true\"]"],
        fence: [状态 === "折叠" ? ".desktop-tile-header h2" : 状态 === "选中" ? ".desktop-item[data-selected=\"true\"]" : ".fence__items"],
    }[屏幕];
    const 截止 = Date.now() + 截止毫秒;
    while (Date.now() < 截止)
    {
        const 结果 = await cdp.发送("Runtime.evaluate", {
            expression: `(() => {
                const 缺 = ${JSON.stringify(就绪选择器)}.filter((选择器) => !document.querySelector(选择器));
                return { 缺, 有格子: Boolean(document.querySelector('.desktop-tile')) };
            })()`,
            returnByValue: true,
        });
        const 状态值 = 结果.result?.value;
        if (状态值 && 状态值.有格子 && 状态值.缺.length === 0) break;
        await 等待(轮询间隔毫秒);
    }
    await cdp.发送("Runtime.evaluate", { expression: "document.fonts ? document.fonts.ready.then(() => true) : true", awaitPromise: true });
    await cdp.发送("Runtime.evaluate", { expression: "new Promise((完成) => requestAnimationFrame(() => requestAnimationFrame(完成)))", awaitPromise: true });
    await 等待(60);
}

// 截图：按当前 DPI 输出；文件名包含屏幕/尺寸/主题/DPI/状态。
async function 截图(cdp, 文件名)
{
    if (选项.跳过截图) return null;
    const 结果 = await cdp.发送("Page.captureScreenshot", { format: "png", captureBeyondViewport: false });
    await writeFile(join(截图目录, 文件名), Buffer.from(结果.data, "base64"));
    return 文件名;
}

// 采集一个变体：设置尺寸/主题/DPI → 导航 → 等稳定 → 度量 → 截图。
async function 采集变体(cdp, 服务端口, 屏幕, 尺寸, 状态, 主题, dpi)
{
    const 夹具 = 造fixture(屏幕, 状态, 尺寸, 主题);
    const 视 = 视口(尺寸);
    await cdp.发送("Emulation.setDeviceMetricsOverride", { width: 视.width, height: 视.height, deviceScaleFactor: dpi, mobile: false });
    await cdp.发送("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: 主题 }, { name: "prefers-reduced-motion", value: "reduce" }] });
    const 地址 = `http://127.0.0.1:${服务端口}/?desktop-host=1&monitor=0&fixture=${encodeURIComponent(JSON.stringify(夹具))}`;
    await cdp.发送("Page.navigate", { url: 地址 });
    await 等待页面(cdp, 屏幕, 状态, 选项.超时毫秒);
    // 悬停状态：把指针停在标题栏，等工具列透明度迁移完成后再量。
    if (状态 === "悬停")
    {
        await cdp.发送("Input.dispatchMouseEvent", { type: "mouseMoved", x: 格子原点.x + 120, y: 格子原点.y + 14, button: "none", buttons: 0 });
        await 等待(240);
    }
    const 清单元素 = 屏幕表[屏幕].元素.map((条目) => ({ key: 条目.键, selector: 条目.选择器, multi: 条目.多个 === true, 文字: 条目.文字 === true,
        spec: (屏幕 === "fence" && (条目.键 === "frame.header" || 条目.键.startsWith("frame.header."))) || (屏幕 === "collect-box" && 状态 === "折叠"),
    }));
    const 度量 = await cdp.发送("Runtime.evaluate", {
        expression: `window.__FIXTURE_MEASURE__(${JSON.stringify({ elements: 清单元素 })})`,
        returnByValue: true,
    });
    const 数据 = 度量.result?.value;
    if (!数据 || 数据.error)
    {
        throw new Error(`测量失败（${屏幕}/${状态}/${尺寸.标识}/${主题}/${dpi}）：${JSON.stringify(数据)?.slice(0, 300)}`);
    }
    const 文件基名 = `${屏幕}-${尺寸.宽}x${尺寸.高}-${主题}-dpi${String(dpi).replace(".", "_")}-${状态}`;
    const 截图名 = await 截图(cdp, `${文件基名}.png`);
    await writeFile(join(原始目录, `${文件基名}.json`), JSON.stringify({ screen: 屏幕, variant: { 尺寸: 尺寸.标识, 状态, 主题, dpi }, 内容盒: 数据.内容盒, 结构: 数据.结构 }, null, 2));
    return {
        screen: 屏幕,
        variant: { size: 尺寸.标识, width: 尺寸.宽, height: 尺寸.高, theme: 主题, dpi, state: 状态 },
        tile: { width: 尺寸.宽, height: 尺寸.高 },
        contentBox: 数据.内容盒,
        elements: 数据.元素,
        screenshot: 截图名,
        规格: 数据.semantic.length ? { semantic: 数据.semantic, validation: 数据.validation } : null,
    };
}

// 交互骨架：点标题折叠、250ms 拖动落位、滚轮、hover 工具列。只记录可观测结果，不替用户判定观感。
async function 跑交互(cdp, 服务端口)
{
    const 观察 = [];
    const 记录 = (名称, 通过, 细节) => 观察.push({ 名称, 通过, 细节 });
    // 1) 点标题折叠：点折叠按钮后，视口 data-collapsed 变 true。
    {
        const 尺寸 = { 标识: "宽", 宽: 420, 高: 200 };
        const 夹具 = 造fixture("music", "播放中", 尺寸, "dark");
        await cdp.发送("Emulation.setDeviceMetricsOverride", { width: 视口(尺寸).width, height: 视口(尺寸).height, deviceScaleFactor: 1, mobile: false });
        await cdp.发送("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }, { name: "prefers-reduced-motion", value: "reduce" }] });
        await cdp.发送("Page.navigate", { url: `http://127.0.0.1:${服务端口}/?desktop-host=1&monitor=0&fixture=${encodeURIComponent(JSON.stringify(夹具))}` });
        await 等待页面(cdp, "music", "播放中", 选项.超时毫秒);
        const 按钮 = await cdp.发送("Runtime.evaluate", {
            expression: `(() => { const 元素 = document.querySelector('.desktop-tile-header__commands button'); if (!元素) return null; const 框 = 元素.getBoundingClientRect(); return { x: 框.x + 框.width / 2, y: 框.y + 框.height / 2 }; })()`,
            returnByValue: true,
        });
        const 点 = 按钮.result?.value;
        if (!点)
        {
            记录("点标题折叠", false, "找不到折叠按钮");
        }
        else
        {
            // 工具列默认 opacity:0 / pointer-events:none，必须先让标题栏进入 hover，否则点击穿到底层。
            await cdp.发送("Input.dispatchMouseEvent", { type: "mouseMoved", x: 格子原点.x + 200, y: 格子原点.y + 14, button: "none", buttons: 0 });
            await 等待(240);
            const 命中 = await cdp.发送("Runtime.evaluate", {
                expression: `(() => { const 元素 = document.elementFromPoint(${点.x}, ${点.y}); return 元素 ? (元素.getAttribute("aria-label") || 元素.tagName) : null; })()`,
                returnByValue: true,
            });
            await cdp.发送("Input.dispatchMouseEvent", { type: "mousePressed", x: 点.x, y: 点.y, button: "left", buttons: 1, clickCount: 1 });
            await cdp.发送("Input.dispatchMouseEvent", { type: "mouseReleased", x: 点.x, y: 点.y, button: "left", buttons: 0, clickCount: 1 });
            await 等待(320);
            const 折叠 = await cdp.发送("Runtime.evaluate", {
                expression: `(() => ({
                    视口: document.querySelector('.desktop-tile-viewport')?.dataset.collapsed ?? "missing",
                    按钮标签: document.querySelector('.desktop-tile-header__commands button')?.getAttribute('aria-label') ?? null,
                    页面文本: document.body.innerText.replace(/\\s+/g, " ").slice(0, 200),
                }))()`,
                returnByValue: true,
            });
            记录("点标题折叠", 折叠.result?.value?.视口 === "true", { 视口折叠: 折叠.result?.value?.视口, 命中元素: 命中.result?.value, 折叠按钮标签: 折叠.result?.value?.按钮标签, 页面文本: 折叠.result?.value?.页面文本 });
        }
    }
    // 2) 250ms 拖动落位：标题栏按下并移动 160 DIP，分 8 步耗时约 250ms；抬起后位置应变化。
    {
        const 尺寸 = { 标识: "宽", 宽: 420, 高: 200 };
        const 夹具 = 造fixture("music", "播放中", 尺寸, "dark");
        await cdp.发送("Page.navigate", { url: `http://127.0.0.1:${服务端口}/?desktop-host=1&monitor=0&fixture=${encodeURIComponent(JSON.stringify(夹具))}` });
        await 等待页面(cdp, "music", "播放中", 选项.超时毫秒);
        const 起点 = { x: 格子原点.x + 120, y: 格子原点.y + 14 };
        // 记录指针事件是否真正到达页面：拖动失败时用来区分「事件没发出去」与「提交被拒绝」。
        await cdp.发送("Runtime.evaluate", {
            expression: `(() => { window.__指针计数__ = { down: 0, move: 0, up: 0 }; window.addEventListener("pointerdown", () => window.__指针计数__.down++, true); window.addEventListener("pointermove", () => window.__指针计数__.move++, true); window.addEventListener("pointerup", () => window.__指针计数__.up++, true); return true; })()`,
            returnByValue: true,
        });
        const 开始 = Date.now();
        let 拖动中段; // 拖动中段的页面状态，用来区分事件没送到与提交被拒绝。
        await cdp.发送("Input.dispatchMouseEvent", { type: "mouseMoved", x: 起点.x, y: 起点.y, button: "none", buttons: 0 });
        await cdp.发送("Input.dispatchMouseEvent", { type: "mousePressed", x: 起点.x, y: 起点.y, button: "left", buttons: 1, clickCount: 1 });
        for (let 步 = 1; 步 <= 8; 步 += 1)
        {
            await 等待(31);
            await cdp.发送("Input.dispatchMouseEvent", { type: "mouseMoved", x: 起点.x + 步 * 20, y: 起点.y + 步 * 5, button: "left", buttons: 1 });
            if (步 === 4)
            {
                const 中段 = await cdp.发送("Runtime.evaluate", { expression: `(() => { const 格子 = document.querySelector('.desktop-tile'); return { 拖动中: 格子?.dataset.geometryActive ?? null, 透明度: 格子?.style.opacity ?? null }; })()`, returnByValue: true });
                拖动中段 = 中段.result?.value;
            }
        }
        await cdp.发送("Input.dispatchMouseEvent", { type: "mouseReleased", x: 起点.x + 160, y: 起点.y + 40, button: "left", buttons: 0, clickCount: 1 });
        const 释放时刻 = Date.now();
        // 落位延迟：从释放到格子位置真正改变，按 10ms 轮询，最多 1 秒。
        let 落位毫秒 = null;
        for (let 尝试 = 0; 尝试 < 100; 尝试 += 1)
        {
            await 等待(10);
            const 当前 = await cdp.发送("Runtime.evaluate", { expression: `Number.parseFloat(document.querySelector('.desktop-tile')?.style.left ?? "0")`, returnByValue: true });
            if ((当前.result?.value ?? 0) > 格子原点.x + 100)
            {
                落位毫秒 = Date.now() - 释放时刻;
                break;
            }
        }
        await 等待(80);
        const 落位 = await cdp.发送("Runtime.evaluate", {
            expression: `(() => { const 格子 = document.querySelector('.desktop-tile'); if (!格子) return null; return { left: Number.parseFloat(格子.style.left), top: Number.parseFloat(格子.style.top), 指针: window.__指针计数__, 页面文本: document.body.innerText.replace(/\\s+/g, " ").slice(0, 240) }; })()`,
            returnByValue: true,
        });
        const 位置 = 落位.result?.value;
        const 耗时 = Date.now() - 开始;
        记录("250ms 拖动落位", Boolean(位置) && 位置.left > 格子原点.x + 100, { 位置: 位置?.left, 顶部: 位置?.top, 指针事件: 位置?.指针, 拖动中段, 拖动时长毫秒: 250, 释放到落位毫秒: 落位毫秒, 全程毫秒: 耗时, 页面文本: 位置?.页面文本 });
    }
    // 3) 滚轮：围栏展开态滚轮下滚，内容容器 scrollTop 增大。
    {
        const 尺寸 = { 标识: "宽", 宽: 480, 高: 360 };
        const 夹具 = 造fixture("fence", "展开", 尺寸, "dark");
        await cdp.发送("Emulation.setDeviceMetricsOverride", { width: 视口(尺寸).width, height: 视口(尺寸).height, deviceScaleFactor: 1, mobile: false });
        await cdp.发送("Page.navigate", { url: `http://127.0.0.1:${服务端口}/?desktop-host=1&monitor=0&fixture=${encodeURIComponent(JSON.stringify(夹具))}` });
        await 等待页面(cdp, "fence", "展开", 选项.超时毫秒);
        const 前 = await cdp.发送("Runtime.evaluate", { expression: `document.querySelector('.desktop-tile-viewport__content')?.scrollTop ?? -1`, returnByValue: true });
        await cdp.发送("Input.dispatchMouseEvent", { type: "mouseWheel", x: 格子原点.x + 120, y: 格子原点.y + 180, deltaX: 0, deltaY: 240, button: "none", buttons: 0 });
        await 等待(200);
        const 后 = await cdp.发送("Runtime.evaluate", { expression: `document.querySelector('.desktop-tile-viewport__content')?.scrollTop ?? -1`, returnByValue: true });
        记录("滚轮", (后.result?.value ?? 0) > (前.result?.value ?? 0), { 滚动前: 前.result?.value, 滚动后: 后.result?.value });
    }
    // 4) hover 工具列：标题栏悬停后工具列 opacity 从 0 变为 1。
    {
        const 尺寸 = { 标识: "宽", 宽: 420, 高: 200 };
        const 夹具 = 造fixture("music", "播放中", 尺寸, "dark");
        await cdp.发送("Emulation.setDeviceMetricsOverride", { width: 视口(尺寸).width, height: 视口(尺寸).height, deviceScaleFactor: 1, mobile: false });
        await cdp.发送("Page.navigate", { url: `http://127.0.0.1:${服务端口}/?desktop-host=1&monitor=0&fixture=${encodeURIComponent(JSON.stringify(夹具))}` });
        await 等待页面(cdp, "music", "播放中", 选项.超时毫秒);
        const 读取 = () => cdp.发送("Runtime.evaluate", { expression: `getComputedStyle(document.querySelector('.desktop-tile-header__commands')).opacity`, returnByValue: true });
        const 悬停前 = await 读取();
        await cdp.发送("Input.dispatchMouseEvent", { type: "mouseMoved", x: 格子原点.x + 200, y: 格子原点.y + 14, button: "none", buttons: 0 });
        await 等待(220);
        const 悬停后 = await 读取();
        记录("hover 工具列", Number(悬停后.result?.value) > Number(悬停前.result?.value), { 悬停前: 悬停前.result?.value, 悬停后: 悬停后.result?.value });
    }
    return 观察;
}

// 把 CSS 颜色（#RRGGBBAA 或 null）转成便于阅读的写法。
const 色值文本 = (值) => (值 ? `\`${值}\`` : "—");
const 矩形文本 = (矩形) => (矩形 ? `${矩形.x}, ${矩形.y} · ${矩形.width}×${矩形.height}` : "—");
const 数字文本 = (值) => (值 === null || 值 === undefined ? "—" : String(值));

// 变体身份：屏幕 + 尺寸 + 主题 + DPI + 状态；参考夹具与原生导出按它配对。
const 变体标识 = (条目) => `${条目.screen}|${条目.variant.size}|${条目.variant.width}x${条目.variant.height}|${条目.variant.theme}|${条目.variant.dpi}|${条目.variant.state}`;

// 元素身份：键 + 同名多项的下标。
const 元素标识 = (元素) => `${元素.key}#${元素.index ?? 0}`;

// 比较参考夹具与原生几何导出：结构问题（schema/变体/键）与数值超差分列，供人工逐项对齐。
export function 比较几何(参考, 原生, 容差 = null)
{
    const 实际容差 = 容差 ?? 清单.容差;
    const 结构问题 = [];
    const 数值问题 = [];
    const 未绘制 = [];
    if (参考?.schema !== 几何模式) 结构问题.push({ 类型: "schema", 位置: "参考", 说明: `参考 schema=${参考?.schema}` });
    if (原生?.schema !== 几何模式) 结构问题.push({ 类型: "schema", 位置: "原生", 说明: `原生 schema=${原生?.schema}` });
    const 参考表 = new Map((参考?.captures ?? []).map((条目) => [变体标识(条目), 条目]));
    const 原生态表 = new Map((原生?.captures ?? []).map((条目) => [变体标识(条目), 条目]));
    for (const [标识, 条目] of 参考表)
    {
        if (!原生态表.has(标识)) 结构问题.push({ 类型: "缺少原生变体", 变体: 标识, 屏幕: 条目.screen });
    }
    for (const [标识, 原生条目] of 原生态表)
    {
        const 参考条目 = 参考表.get(标识);
        if (!参考条目)
        {
            结构问题.push({ 类型: "缺少参考变体", 变体: 标识, 屏幕: 原生条目.screen });
            continue;
        }
        const 原生元素表 = new Map(原生条目.elements.map((元素) => [元素标识(元素), 元素]));
        // 以参考捕获的元素键为准：参考条目本身已由覆盖校验保证包含清单全部键。
        for (const 参考元素 of 参考条目.elements)
        {
            if (!原生条目.elements.some((元素) => 元素.key === 参考元素.key)) 结构问题.push({ 类型: "缺少元素键", 变体: 标识, 元素: 参考元素.key });
            // 同名多项按下标对齐：原生整条缺席记为未绘制，而不是结构错误。
            if (参考元素.present && !原生元素表.has(元素标识(参考元素))) 未绘制.push({ 类型: "原生未绘制", 变体: 标识, 元素: 参考元素.key, 下标: 参考元素.index ?? 0 });
        }
        for (const [元素键, 原生元素] of 原生元素表)
        {
            const 参考元素 = 参考条目.elements.find((元素) => 元素标识(元素) === 元素键);
            if (!参考元素)
            {
                未绘制.push({ 类型: "原生多画", 变体: 标识, 元素: 原生元素.key, 下标: 原生元素.index ?? 0 });
                continue;
            }
            if (原生元素.present !== 参考元素.present)
            {
                // 在场差异不是结构错误：`present:false` 是「原生还没画这个元素」的合法结论，计入未绘制项。
                未绘制.push({ 类型: 原生元素.present ? "原生多画" : "原生未绘制", 变体: 标识, 元素: 原生元素.key, 参考: 参考元素.present, 原生: 原生元素.present });
                continue;
            }
            if (!原生元素.present) continue;
            for (const 字段 of ["x", "y", "width", "height"])
            {
                const 差 = Math.abs(Number(原生元素.rect?.[字段]) - Number(参考元素.rect?.[字段]));
                if (!Number.isFinite(差)) 数值问题.push({ 类型: "矩形缺失", 变体: 标识, 元素: 原生元素.key, 字段, 参考: 参考元素.rect?.[字段], 原生: 原生元素.rect?.[字段] });
                else if (差 > 实际容差.位置DIP) 数值问题.push({ 类型: "位置超差", 变体: 标识, 元素: 原生元素.key, 字段, 参考: 参考元素.rect?.[字段], 原生: 原生元素.rect?.[字段], 差: Math.round(差 * 100) / 100 });
            }
            const 圆角差 = Math.abs(Number(原生元素.borderRadius ?? 0) - Number(参考元素.borderRadius ?? 0));
            if (圆角差 > 实际容差.圆角DIP) 数值问题.push({ 类型: "圆角超差", 变体: 标识, 元素: 原生元素.key, 参考: 参考元素.borderRadius, 原生: 原生元素.borderRadius, 差: 圆角差 });
            for (const 字段 of ["fontSize", "fontWeight", "color", "backgroundColor", "opacity"])
            {
                if (原生元素[字段] !== 参考元素[字段]) 数值问题.push({ 类型: `${字段}不一致`, 变体: 标识, 元素: 原生元素.key, 参考: 参考元素[字段], 原生: 原生元素[字段] });
            }
        }
    }
    // 按元素键聚合，便于下一单挑最严重的一屏先修。
    const 按元素键 = {};
    for (const 问题 of 数值问题)
    {
        按元素键[问题.元素] ??= { 数值问题: 0, 位置超差: 0, 其他: 0, 未绘制: 0 };
        按元素键[问题.元素].数值问题 += 1;
        if (问题.类型 === "位置超差") 按元素键[问题.元素].位置超差 += 1;
        else 按元素键[问题.元素].其他 += 1;
    }
    for (const 问题 of 未绘制)
    {
        按元素键[问题.元素] ??= { 数值问题: 0, 位置超差: 0, 其他: 0, 未绘制: 0 };
        按元素键[问题.元素].未绘制 += 1;
    }
    return {
        结构问题,
        数值问题,
        未绘制,
        统计: {
            参考变体: 参考表.size,
            原生变体: 原生态表.size,
            结构问题数: 结构问题.length,
            数值问题数: 数值问题.length,
            未绘制数: 未绘制.length,
            按元素键,
        },
    };
}

// 参考夹具自身的 DPI 一致性：同一 size/state/theme 在 100% 与 125% 下的 DIP 几何必须完全相同。
export function 检查参考DPI一致(参考)
{
    const 问题 = [];
    const 基准表 = new Map();
    for (const 条目 of 参考?.captures ?? [])
    {
        if (条目.variant.dpi === 1) 基准表.set(`${条目.screen}|${条目.variant.size}|${条目.variant.theme}|${条目.variant.state}`, 条目);
    }
    for (const 条目 of 参考?.captures ?? [])
    {
        if (条目.variant.dpi !== 1.25) continue;
        const 基准 = 基准表.get(`${条目.screen}|${条目.variant.size}|${条目.variant.theme}|${条目.variant.state}`);
        if (!基准) continue;
        for (const 元素 of 基准.elements)
        {
            const 对应 = 条目.elements.find((候选) => 元素标识(候选) === 元素标识(元素));
            if (!对应) continue;
            for (const 字段 of ["x", "y", "width", "height"])
            {
                if (Math.abs(Number(元素.rect?.[字段]) - Number(对应.rect?.[字段])) > 0.01) 问题.push({ 变体: `${基准.screen}|${基准.variant.size}|${基准.variant.theme}|${基准.variant.state}`, 元素: 元素.key, 字段, dpi100: 元素.rect?.[字段], dpi125: 对应.rect?.[字段] });
            }
        }
    }
    return 问题;
}

// 取某屏某变体的元素表；找不到时返回空表。
function 取变体(采集结果, 屏幕, 尺寸标识, 状态, 主题, dpi)
{
    return 采集结果.find((条目) => 条目.screen === 屏幕 && 条目.variant.size === 尺寸标识 && 条目.variant.state === 状态 && 条目.variant.theme === 主题 && 条目.variant.dpi === dpi);
}

// 按元素键聚合一个变体：同名多元素合并为「首项 + 数量」。
function 聚合元素(变体)
{
    const 表 = new Map();
    for (const 元素 of 变体?.elements ?? [])
    {
        if (!表.has(元素.key)) 表.set(元素.key, []);
        表.get(元素.key).push(元素);
    }
    return 表;
}

// 生成 `docs/design/原生还原契约.md`：自动写入，逐屏逐变体给硬指标与 ±1 DIP 容差。
function 生成契约(采集结果, 交互结果, 覆盖)
{
    const 行 = [];
    行.push("# 原生还原契约");
    行.push("");
    行.push("> 本文件由 `node scripts/旧UI夹具.mjs` 自动生成，请勿手改；改动请改 `scripts/几何元素清单.json` 或夹具本身后重跑。");
    行.push("");
    行.push("## 1. 基准与口径");
    行.push("");
    行.push("- 基准实现：只读对照项目（旧 WebView 前端）在无头 Edge 中按真实组件渲染，桩桥只替换 `window.__DESKTOP_TOOLS_NATIVE__`，不伪造 DOM。");
    行.push("- 坐标：DIP，原点为格子外框左上角，向右向下为正；`width`/`height` 为元素布局盒尺寸。");
    行.push("- DPI：100% 与 125% 只改变光栅比例，不改变 DIP 布局；契约记录 DIP，两者应完全一致。");
    行.push("- 主题：`dark` 与 `light` 分别来自 `desktopAppearance.theme`，桌面层不跟随界面主题。");
    行.push("- 证据级别：浏览器布局证据（L1）。原生宿主与真机观感仍需另行取证，不以本契约代替。");
    行.push("");
    行.push("## 2. 容差");
    行.push("");
    行.push("| 项目 | 容差 | 说明 |");
    行.push("| --- | --- | --- |");
    行.push("| 位置与尺寸 | ±1 DIP | `x`、`y`、`width`、`height` 各自允许 ±1 DIP，超过即判不一致 |");
    行.push("| 圆角 | ±1 DIP | 主题圆角上限 8 DIP（外框）与 12 DIP（偏好）分别处理 |");
    行.push("| 字号 / 字重 | 精确 | 字号取自计算样式 `font-size`，字重归一化为 400/650 等整数 |");
    行.push("| 颜色 | 精确 | 统一写成 `#RRGGBBAA`；完全不透明时 alpha 为 `FF` |");
    行.push("");
    行.push("## 3. 矩阵覆盖");
    行.push("");
    行.push("| 屏幕 | 尺寸 | 状态 | 主题 | DPI | 变体数 |");
    行.push("| --- | --- | --- | --- | --- | --- |");
    for (const [屏幕, 信息] of Object.entries(覆盖))
    {
        行.push(`| ${屏幕表[屏幕].名称}（\`${屏幕}\`） | ${信息.尺寸.join(" / ")} | ${信息.状态.join(" / ")} | ${信息.主题.join(" / ")} | ${信息.DPI.join(" / ")} | ${信息.变体数} |`);
    }
    行.push("");
    行.push("## 4. 逐屏硬指标");
    行.push("");
    for (const 屏幕 of Object.keys(覆盖))
    {
        const 信息 = 覆盖[屏幕];
        const 屏清单 = 屏幕表[屏幕];
        行.push(`### 4.${Object.keys(覆盖).indexOf(屏幕) + 1} ${屏清单.名称}（\`${屏幕}\`）`);
        行.push("");
        行.push(`基准矩阵：${信息.尺寸.length} 种尺寸 × ${信息.状态.length} 种状态 × 2 主题 × 2 DPI = ${信息.变体数} 个变体；截图与原始 DOM 快照在 \`build/reference/\`。`);
        行.push("");
        for (const 尺寸 of 矩阵.屏幕[屏幕].尺寸)
        {
            for (const 状态 of 矩阵.屏幕[屏幕].状态)
            {
                // 同一尺寸/状态在两种主题下各列一列，DPI 不改变 DIP。
                const 深 = 取变体(采集结果, 屏幕, 尺寸.标识, 状态.标识, "dark", 1);
                const 浅 = 取变体(采集结果, 屏幕, 尺寸.标识, 状态.标识, "light", 1);
                const 深表 = 聚合元素(深);
                const 浅表 = 聚合元素(浅);
                if (!深 && !浅) continue;
                行.push(`#### ${尺寸.标识} ${尺寸.宽}×${尺寸.高} · ${状态.标识}`);
                行.push("");
                if (状态.说明) 行.push(`状态说明：${状态.说明}。`);
                行.push("");
                行.push("| 元素 | 键 | 矩形（深色） | 字号 | 字重 | 透明度（深 / 浅） | 文字色（深 / 浅） | 背景（深 / 浅） | 圆角 | 数量 | 容差 |");
                行.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
                for (const 条目 of 屏清单.元素)
                {
                    const 深项 = 深表.get(条目.键);
                    const 浅项 = 浅表.get(条目.键);
                    const 首 = 深项?.[0];
                    if (!首 || !首.present)
                    {
                        行.push(`| ${条目.名称} | \`${条目.键}\` | 旧 UI 无此元素 | — | — | — | — | — | — | 0 | — |`);
                        continue;
                    }
                    行.push(
                        `| ${条目.名称} | \`${条目.键}\` | ${矩形文本(首.rect)} | ${数字文本(首.fontSize)} | ${数字文本(首.fontWeight)} | ${数字文本(首.opacity)} / ${数字文本(浅项?.[0]?.opacity ?? null)} | ${色值文本(首.color)} / ${色值文本(浅项?.[0]?.color ?? null)} | ${色值文本(首.backgroundColor)} / ${色值文本(浅项?.[0]?.backgroundColor ?? null)} | ${数字文本(首.borderRadius)} | ${深项.length} | 位置与尺寸 ±1 DIP；字号/字重/颜色精确 |`,
                    );
                }
                行.push("");
            }
        }
        // 该屏在「窄」尺寸下的差异单独提示，方便还原时先做宽布局再做窄布局。
        const 宽尺寸 = 矩阵.屏幕[屏幕].尺寸[0];
        const 窄尺寸 = 矩阵.屏幕[屏幕].尺寸[1];
        if (宽尺寸 && 窄尺寸)
        {
            const 宽态 = 矩阵.屏幕[屏幕].状态[0].标识;
            const 宽变体 = 取变体(采集结果, 屏幕, 宽尺寸.标识, 宽态, "dark", 1);
            const 窄变体 = 取变体(采集结果, 屏幕, 窄尺寸.标识, 宽态, "dark", 1);
            const 宽表 = 聚合元素(宽变体);
            const 窄表 = 聚合元素(窄变体);
            const 差异 = 屏清单.元素.filter((条目) =>
            {
                const 宽项 = 宽表.get(条目.键)?.[0];
                const 窄项 = 窄表.get(条目.键)?.[0];
                if (!宽项?.present || !窄项?.present) return false;
                return Math.abs(宽项.rect.width - 窄项.rect.width) > 1 || Math.abs(宽项.rect.height - 窄项.rect.height) > 1 || Math.abs(宽项.fontSize ?? 0) !== Math.abs(窄项.fontSize ?? 0);
            });
            行.push(`**宽窄切换**（${宽尺寸.标识} → ${窄尺寸.标识}，状态「${宽态}」）尺寸或字号发生变化的元素：${差异.length ? 差异.map((条目) => `\`${条目.键}\``).join("、") : "无"}。窄布局还原时以该尺寸的表格为准。`);
            行.push("");
        }
    }
    行.push("## 5. 部分状态下缺席的元素");
    行.push("");
    行.push("以下键在共享清单里保留，但在若干变体里旧 UI 没有渲染出该元素（多为空态、错误态或折叠态的正常分支）。括号内是该键缺席的变体数 / 该屏变体总数；还原时按对应变体表格里的「旧 UI 无此元素」处理，不要凭规范补形状。");
    行.push("");
    const 缺席统计 = new Map();
    const 屏变体数 = new Map();
    for (const 条目 of 采集结果)
    {
        屏变体数.set(条目.screen, (屏变体数.get(条目.screen) ?? 0) + 1);
        const 缺键 = new Set(条目.elements.filter((元素) => !元素.present).map((元素) => 元素.key));
        for (const 键 of 缺键)
        {
            const 记录 = 缺席统计.get(键) ?? { 屏幕: 条目.screen, 次数: 0 };
            记录.次数 += 1;
            缺席统计.set(键, 记录);
        }
    }
    const 缺席行 = [...缺席统计.entries()].sort((甲, 乙) => 乙[1].次数 - 甲[1].次数).map(([键, 记录]) => `- \`${键}\`（${记录.次数} / ${屏变体数.get(记录.屏幕)}）`);
    行.push(缺席行.length ? 缺席行.join("\n") : "- 无");
    行.push("");
    if (交互结果?.length)
    {
        行.push("## 6. 交互骨架观测");
        行.push("");
        行.push("| 交互 | 结果 | 细节 |");
        行.push("| --- | --- | --- |");
        for (const 项 of 交互结果) 行.push(`| ${项.名称} | ${项.通过 ? "通过" : "未通过"} | \`${JSON.stringify(项.细节)}\` |`);
        行.push("");
    }
    行.push("## 7. 与原生几何导出的对账");
    行.push("");
    行.push("- 原生入口：`desktop-tools.exe --native-geometry-dump --out=build/geometry/native.json`（不开窗、不接管桌面）。");
    行.push("- 两侧 JSON 同构判定：`schema` 相同（`desktop-tools/geometry@1`）、每个 capture 的 `screen + variant` 一致、每屏元素键集合一致（同名多项按下标对齐）。结构问题必须为 0；`present` 与数值差异属于还原清单。");
    行.push("- 对账命令：`node scripts/旧UI夹具.mjs --只生成契约 --对比 build/geometry/native.json`（秒级，不重抓矩阵）；需要重抓时去掉 `--只生成契约`。差异写到 `build/reference/几何差异.json`。");
    行.push("- 数值判定：`present` 都为真时按上表容差比较；原生 `present:false` 表示该元素尚未绘制，属于待补项而不是通过。");
    行.push("");
    行.push("## 8. 复现");
    行.push("");
    行.push("```powershell");
    行.push("node scripts/旧UI夹具.mjs                 # 全矩阵：几何 + 截图 + 本文件");
    行.push("node scripts/旧UI夹具.mjs --屏幕 music    # 只跑一屏");
    行.push("node scripts/旧UI夹具.mjs --跳过截图      # 只抓几何，速度快");
    行.push("node scripts/旧UI夹具.mjs --交互          # 额外跑交互骨架");
    行.push("node scripts/旧UI夹具.mjs --只生成契约 --对比 build/geometry/native.json  # 不重抓，秒级对账并重写本文件");
    行.push("```");
    行.push("");
    return 行.join("\n");
}

// 与原生几何导出对账：结构问题阻断（schema/变体/键集合），未绘制与数值超差写进差异文件。
async function 对比原生(采集结果)
{
    const 原生 = JSON.parse(await readFile(选项.对比, "utf8"));
    const 对比 = 比较几何({ schema: 几何模式, source: "reference-webview", captures: 采集结果 }, 原生);
    const DPI问题 = 检查参考DPI一致({ captures: 采集结果 });
    const 差异路径 = join(输出根, "几何差异.json");
    await writeFile(
        差异路径,
        JSON.stringify(
            {
                generatedAt: new Date().toISOString(),
                说明: "参考=旧 WebView 夹具；原生=--native-geometry-dump。结构问题必须为 0；未绘制与数值问题是下一单的还原清单。",
                对比,
                DPI问题,
            },
            null,
            2,
        ),
    );
    console.log(`[对比] 结构问题 ${对比.统计.结构问题数}，未绘制 ${对比.统计.未绘制数}，数值问题 ${对比.统计.数值问题数}，参考 DPI 不一致 ${DPI问题.length}`);
    const 排序 = Object.entries(对比.统计.按元素键)
        .sort((甲, 乙) => 乙[1].数值问题 + 乙[1].未绘制 - (甲[1].数值问题 + 甲[1].未绘制))
        .slice(0, 12);
    for (const [元素键, 计数] of 排序) console.log(`  - ${元素键}：数值问题 ${计数.数值问题}（位置超差 ${计数.位置超差}），未绘制 ${计数.未绘制}`);
    if (对比.统计.结构问题数 || DPI问题.length) process.exitCode = 退出码.失败;
    console.log(`[对比] 差异：${差异路径}`);
}

// 主流程：准备 → 构建 → 服务 → 浏览器 → 采集 → 落盘 → 生成契约 → 覆盖校验。
async function 主流程()
{
    await mkdir(输出根, { recursive: true });
    await mkdir(截图目录, { recursive: true });
    await mkdir(原始目录, { recursive: true });
    // 只重生成契约：从既有矩阵与交互结果复算，不启动浏览器、不改采集数据。
    if (选项.只生成契约)
    {
        const 矩阵文件 = join(输出根, "矩阵.json");
        const 采集结果 = JSON.parse(await readFile(矩阵文件, "utf8")).captures;
        const 交互结果 = existsSync(join(输出根, "交互.json")) ? JSON.parse(await readFile(join(输出根, "交互.json"), "utf8")).observations : [];
        const 覆盖 = {};
        for (const 条目 of 采集结果)
        {
            const 屏幕 = 条目.screen;
            覆盖[屏幕] ??= { 尺寸: [], 状态: [], 主题: [], DPI: [], 变体数: 0 };
            if (!覆盖[屏幕].尺寸.includes(条目.variant.size)) 覆盖[屏幕].尺寸.push(条目.variant.size);
            if (!覆盖[屏幕].状态.includes(条目.variant.state)) 覆盖[屏幕].状态.push(条目.variant.state);
            if (!覆盖[屏幕].主题.includes(条目.variant.theme)) 覆盖[屏幕].主题.push(条目.variant.theme);
            if (!覆盖[屏幕].DPI.includes(条目.variant.dpi)) 覆盖[屏幕].DPI.push(条目.variant.dpi);
            覆盖[屏幕].变体数 += 1;
        }
        await writeFile(契约路径, 生成契约(采集结果, 交互结果, 覆盖));
        console.log(`[夹具] 由 ${矩阵文件} 重新生成契约：${契约路径}`);
        if (选项.对比) await 对比原生(采集结果);
        return;
    }
    await 准备对照前端();
    console.log("[夹具] 启动静态服务与无头 Edge…");
    const { 服务, 端口 } = await 起服务(join(对照副本, "dist"));
    const 浏览器 = await 起浏览器();
    let cdp;
    try
    {
        const 列表 = JSON.parse(await 取文本(`http://127.0.0.1:${浏览器.端口}/json/list`));
        const 页面 = 列表.filter((条目) => 条目.type === "page")[0];
        if (!页面) throw new Error("调试端点上没有页面");
        cdp = await 连页面(页面.webSocketDebuggerUrl);
        await cdp.发送("Runtime.enable", {});
        await cdp.发送("Page.enable", {});
        await cdp.发送("Log.enable", {});
        await cdp.发送("Page.addScriptToEvaluateOnNewDocument", { source: 桩桥源码 });
        await cdp.发送("Page.addScriptToEvaluateOnNewDocument", { source: 页面度量函数 });

        const 采集结果 = [];
        const 覆盖 = {};
        for (const 屏幕 of 选中屏幕)
        {
            const 规格变体 = [];
            const 屏幕矩阵 = 矩阵.屏幕[屏幕];
            if (!屏幕矩阵) throw new Error(`清单缺少矩阵：${屏幕}`);
            覆盖[屏幕] = { 尺寸: 屏幕矩阵.尺寸.map((尺寸) => 尺寸.标识), 状态: 屏幕矩阵.状态.map((状态) => 状态.标识), 主题: 主题轴, DPI: DPI轴, 变体数: 0 };
            for (const 尺寸 of 屏幕矩阵.尺寸)
            {
                for (const 状态 of 屏幕矩阵.状态)
                {
                    for (const 主题 of 主题轴)
                    {
                        for (const dpi of DPI轴)
                        {
                            const { 规格, ...条目 } = await 采集变体(cdp, 端口, 屏幕, 尺寸, 状态.标识, 主题, dpi);
                            if (规格) 规格变体.push({ variant: 条目.variant, ...规格 });
                            采集结果.push(条目);
                            覆盖[屏幕].变体数 += 1;
                            if (选项.详细) console.log(`[采集] ${屏幕} ${尺寸.标识} ${状态.标识} ${主题} ${dpi} → ${条目.elements.filter((元素) => 元素.present).length}/${条目.elements.length} 元素`);
                        }
                    }
                }
            }
            if (规格变体.length) {
                const 目录 = join(输出根, "specs");
                await mkdir(目录, { recursive: true });
                await writeFile(join(目录, `${屏幕}.json`), JSON.stringify({ schema: "desktop-tools/specs@1", screen: 屏幕, captures: 规格变体 }, null, 2));
            }
            console.log(`[采集] ${屏幕} 完成（${覆盖[屏幕].变体数} 个变体）`);
        }

        const 交互结果 = 选项.交互 ? await 跑交互(cdp, 端口) : [];

        // 落盘矩阵与交互结果。
        await writeFile(join(输出根, "矩阵.json"), JSON.stringify({ schema: 几何模式, source: "reference-webview", generatedAt: new Date().toISOString(), captures: 采集结果 }, null, 2));
        if (交互结果.length) await writeFile(join(输出根, "交互.json"), JSON.stringify({ generatedAt: new Date().toISOString(), observations: 交互结果 }, null, 2));

        // 覆盖校验：每个变体都必须有全部清单键，且宽/窄两种尺寸都出现过。
        const 失败 = [];
        for (const 条目 of 采集结果)
        {
            const 期望键 = 屏幕表[条目.screen].元素.map((规格) => 规格.键);
            const 实际键 = [...new Set(条目.elements.map((元素) => 元素.key))];
            for (const 键 of 期望键) if (!实际键.includes(键)) 失败.push(`${条目.screen}/${条目.variant.size}/${条目.variant.state}：缺少元素键 ${键}`);
            if (条目.elements.length === 0) 失败.push(`${条目.screen}：没有元素`);
            for (const 元素 of 条目.elements) if (元素.present && (!元素.rect || 元素.rect.width < 0 || 元素.rect.height < 0)) 失败.push(`${条目.screen}/${元素.key}：矩形无效`);
        }
        for (const 屏幕 of 选中屏幕)
        {
            const 尺寸数 = new Set(采集结果.filter((条目) => 条目.screen === 屏幕).map((条目) => 条目.variant.size)).size;
            if (尺寸数 < 2) 失败.push(`${屏幕}：尺寸少于两种`);
            const 主题数 = new Set(采集结果.filter((条目) => 条目.screen === 屏幕).map((条目) => 条目.variant.theme)).size;
            if (主题数 < 2) 失败.push(`${屏幕}：主题少于深浅两种`);
            const DPI数 = new Set(采集结果.filter((条目) => 条目.screen === 屏幕).map((条目) => 条目.variant.dpi)).size;
            if (DPI数 < 2) 失败.push(`${屏幕}：DPI 少于 100%/125% 两档`);
        }

        // 生成契约并落盘；部分屏幕的运行不覆盖全量契约，避免把完整基线缩成子集。
        await mkdir(join(仓库根, "docs", "design"), { recursive: true });
        const 全量 = 选中屏幕.length === Object.keys(屏幕表).length;
        if (全量) await writeFile(契约路径, 生成契约(采集结果, 交互结果, 覆盖));
        else console.log(`[夹具] 只跑了 ${选中屏幕.length}/${Object.keys(屏幕表).length} 屏，保留既有契约不覆盖`);

        // 与原生几何导出对比：结构问题阻断，未绘制与数值超差写入差异文件供逐项对齐。
        if (选项.对比) await 对比原生(采集结果);

        console.log(`[夹具] 变体 ${采集结果.length} 个，截图 ${选项.跳过截图 ? "已跳过" : 采集结果.filter((条目) => 条目.screenshot).length} 张`);
        console.log(`[夹具] 契约：${契约路径}`);
        console.log(`[夹具] 矩阵：${join(输出根, "矩阵.json")}`);
        if (交互结果.length) console.log(`[夹具] 交互：${交互结果.map((项) => `${项.名称}=${项.通过 ? "通过" : "未通过"}`).join("，")}`);
        if (失败.length)
        {
            console.error(`[夹具] 覆盖或几何校验失败 ${失败.length} 项：`);
            for (const 项 of 失败.slice(0, 30)) console.error(`  - ${项}`);
            process.exitCode = 退出码.失败;
        }
        else console.log("[夹具] 覆盖校验通过：每屏 ≥2 种尺寸、深浅两主题、100%/125% DPI，元素键完整。");
    }
    finally
    {
        cdp?.关闭();
        服务.close();
        try
        {
            execFileSync("taskkill", ["/PID", String(浏览器.进程.pid), "/T", "/F"], { stdio: "ignore" });
        }
        catch {}
        await 等待(300);
        await rm(浏览器.目录, { recursive: true, force: true }).catch(() => {});
    }
}

const 当前模块路径 = resolve(fileURLToPath(import.meta.url)); // 本模块绝对路径。
const 直接运行 = process.argv[1] ? resolve(process.argv[1]) === 当前模块路径 : false; // 仅直接执行时跑主流程，测试可安全导入纯函数。

if (直接运行)
{
    try
    {
        await 主流程();
    }
    catch (错误)
    {
        console.error(`[环境] ${错误 instanceof Error ? 错误.message : String(错误)}`);
        process.exit(退出码.环境);
    }
}
