// 开发专用：保存文件后串行重建、复跑快照。窗口运行副本，不锁住 Cargo 产物。
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createReadStream, watch } from 'node:fs';
import { createHash } from 'node:crypto';
import { copyFile, mkdir, mkdtemp, open, readFile, rm, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { 临时目录, 运行环境 } from './with-tmp.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const output = join(root, 'build/ui');

// 每次只跑一轮；构建中发生多次编辑时，最后再补一轮而不丢变更。
export function coalesce(run, onError) {
    let pending = false, running = false;
    return async () => {
        pending = true;
        if (running) return;
        running = true;
        try { while (pending) { pending = false; await run(); } }
        catch (error) { onError(error); }
        finally { running = false; }
    };
}

async function main() {
    await mkdir(output, { recursive: true });
    await mkdir(临时目录(root), { recursive: true });
    const dir = await mkdtemp(join(output, 'workbench-'));
    const status = join(dir, 'status.txt');
    const env = { ...运行环境(root), DESKTOP_WORKBENCH_STATUS_FILE: status, DESKTOP_WORKBENCH_STATE_FILE: join(dir, 'state.json') };
    let window, command, timer, stopping = false, generation = 0, lastStatus, loadedHash;
    const watchers = [];
    // 只退出本次启动的进程。构建失败时保留上次可用窗口和日志。
    const stop = () => { stopping = true; clearTimeout(timer); for (const w of watchers) w.close(); command?.kill(); window?.kill(); };
    const notify = async text => { if (text !== lastStatus) { await writeFile(status, text); if (text) console.error(text); lastStatus = text; } };
    async function exec(bin, args, logName) {
        const path = join(dir, logName);
        const log = await open(path, 'w');
        try {
            command = spawn(bin, args, { cwd: root, env, windowsHide: true, stdio: ['ignore', log.fd, log.fd] });
            const [code] = await once(command, 'exit');
            if (code === 0) return '';
            const data = await readFile(path, 'utf8');
            const lines = data.trim().split(/\r?\n/);
            const details = logName === 'snapshot.log' ? lines.filter(s => /夹具失败|第 \d+ 条指令|绘制失败|通过 \d+ 例/.test(s)) : [];
            return `${(details.length ? details : lines.slice(-5)).join('\n')}\n日志：${path}`;
        } finally { command = undefined; await log.close(); }
    }
    const refresh = coalesce(async () => {
        if (stopping) return;
        const error = await exec('cargo', ['build', '--manifest-path', 'src-tauri/Cargo.toml', '--features', 'ui-workbench', '--bin', 'ui-workbench', '--bin', 'desktop-tools', '--target-dir', 'build/target'], 'build.log');
        if (stopping) return;
        if (error) { await notify(`构建失败，未装载新代码：\n${error}`); return; }
        const diff = await exec(process.execPath, ['scripts/ui-snapshot.mjs'], 'snapshot.log');
        if (stopping) return;
        await notify(diff.replace(/（比较 [\d.]+ ms）/g, ''));
        const source = join(root, 'build/target/debug/ui-workbench.exe');
        const hash = createHash('sha256');
        for await (const chunk of createReadStream(source)) hash.update(chunk);
        const nextHash = hash.digest('hex');
        if (window && loadedHash === nextHash) return; // 仅清单或基线变化时保留窗口和焦点。
        loadedHash = nextHash;
        const exe = join(dir, `ui-workbench-${++generation}.exe`);
        await copyFile(source, exe);
        const previous = window;
        window = undefined;
        if (previous && previous.exitCode === null) { const closed = once(previous, 'exit'); previous.kill(); await closed; }
        if (stopping) return;
        const child = spawn(exe, [], { cwd: root, env, stdio: 'inherit' });
        window = child;
        child.once('error', e => { console.error(e.message); process.exitCode = 1; stop(); });
        child.once('exit', code => { if (child === window) { if (code) process.exitCode = 1; stop(); } });
        if (generation > 1) await rm(join(dir, `ui-workbench-${generation-1}.exe`), { force: true });
    }, error => { console.error(error.message); process.exitCode = 1; stop(); });
    const changed = () => { clearTimeout(timer); timer = setTimeout(refresh, 250); };
    for (const folder of ['src-tauri/src', 'scripts', 'resources']) {
        watchers.push(watch(join(root, folder), { recursive: true }, (_, name) => {
            if (!name || /\.(rs|json|mjs|svg|png)$/i.test(name)) changed();
        }));
    }
    watchers.push(watch(join(root, 'src-tauri/Cargo.toml'), changed));
    for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, stop);
    await refresh();
    console.log(`工作台日志：${dir}`);
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch(e => { console.error(e.message); process.exitCode = 1; });
