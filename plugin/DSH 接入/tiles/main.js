// DSH 接入的原生渲染树入口：只声明树，不碰 DOM、网络或浏览器 API。
//
// 数据来源按 ADR-0054：只读能力由宿主作为输入快照注入（loopback 拉取尚未接线），
// 因此当前渲染的是明确的「等待注入」态，而不是编造余额或待决数量。
export default function render(input) {
    const snapshot = input.snapshot ?? null;
    const status = snapshot?.status ?? "原生渲染路径：等待状态注入";
    return {
        type: "column",
        gap: 6,
        padding: 10,
        background: "--fence-surface",
        radius: 10,
        children: [
            {
                type: "row",
                gap: 6,
                children: [
                    { type: "status_dot", tone: snapshot ? "--fence-active" : "--fence-muted" },
                    { type: "text", text: "DSH 接入", tone: "--fence-text" },
                    { type: "spacer" },
                    { type: "text", text: input.instanceId, size: "caption", tone: "--fence-muted" }
                ]
            },
            { type: "text", text: status, size: "caption", tone: "--fence-muted", truncateLines: 2 }
        ]
    };
}
