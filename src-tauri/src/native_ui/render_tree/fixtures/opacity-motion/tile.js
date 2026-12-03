// 三帧只声明一次：前半段线性变亮，后半段保持，到终点切换。
export default function render() {
    return {
        type: "text",
        text: "三关键帧",
        action: "inspect",
        motion: {
            channel: "opacity",
            durationMs: 1000,
            keyframes: [
                { offset: 0, value: 0.25, curve: "linear" },
                { offset: 0.5, value: 1, curve: "step-end" },
                { offset: 1, value: 0.5 },
            ],
        },
    };
}
