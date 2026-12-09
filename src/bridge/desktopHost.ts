import { parseApplicationCommandError } from "../contracts/application";
import { parseDesktopHostSnapshot, type DesktopHostSnapshot } from "../contracts/desktopHost";
import { invokeRuntime } from "./runtime";

/** 返回原生接管状态与逐屏显示器当前权威快照（设置页运行状态用）。 */
export const getDesktopHostSnapshot = async (): Promise<DesktopHostSnapshot> => {
    // 等待契约校验的正式宿主 command 返回值。
    const response = await invokeRuntime<unknown>("get_desktop_host_snapshot").catch((error: unknown) => {
        throw parseApplicationCommandError(error);
    });
    return parseDesktopHostSnapshot(response);
};
