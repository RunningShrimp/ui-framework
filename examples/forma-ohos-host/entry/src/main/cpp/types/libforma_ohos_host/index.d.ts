export const onAvoidArea: (rectJson: string) => boolean;
export const onFoldPosture: (isFoldable: boolean, state: number, x: number, y: number, width: number, height: number) => boolean;
export const onWindowResize: (width: number, height: number) => boolean;
export const setDarkMode: (dark: boolean) => boolean;
export const setFormFactor: (isPc: boolean) => boolean;
export const exportContinuity: () => ArrayBuffer | undefined;
export const restoreContinuity: (bytes: ArrayBuffer) => boolean;
export const getStatus: () => string;
