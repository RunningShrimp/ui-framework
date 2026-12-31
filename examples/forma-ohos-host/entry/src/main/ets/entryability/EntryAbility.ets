import { AbilityConstant, Configuration, ConfigurationConstant, UIAbility, Want } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { display, window } from '@kit.ArkUI';
import formaHost from 'libforma_ohos_host.so';

const LOG_DOMAIN: number = 0xF026;
const LOG_TAG: string = 'FORMA_OHOS';
const MAX_PC_WINDOWS: number = 32;
const MAX_WINDOW_NAME_LEN: number = 128;
const MAX_WINDOW_TITLE_LEN: number = 256;
const MAX_PC_WINDOW_DIM: number = 8192;

interface PcChildWindowOptions {
  width?: number;
  height?: number;
  x?: number;
  y?: number;
  title?: string;
  decorEnabled?: boolean;
  displayId?: number;
}

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) {
      return true;
    }
  }
  return false;
}

function avoidAreaTypeName(areaType: window.AvoidAreaType): string {
  switch (areaType) {
    case window.AvoidAreaType.TYPE_SYSTEM:
      return 'system';
    case window.AvoidAreaType.TYPE_CUTOUT:
      return 'cutout';
    case window.AvoidAreaType.TYPE_KEYBOARD:
      return 'ime';
    case window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR:
      return 'navigation';
    default:
      return 'system';
  }
}

function isPcDeviceType(raw: string): boolean {
  const normalized = raw.trim().toLowerCase();
  return normalized === '2in1' || normalized === 'pc';
}

function foldStateCode(status: display.FoldStatus): number {
  switch (status) {
    case display.FoldStatus.FOLD_STATUS_EXPANDED:
      return 1;
    case display.FoldStatus.FOLD_STATUS_HALF_FOLDED:
      return 2;
    case display.FoldStatus.FOLD_STATUS_FOLDED:
      return 3;
    default:
      return 0;
  }
}

export default class EntryAbility extends UIAbility {
  private mainWindow: window.Window | undefined = undefined;
  private isPcFormFactor: boolean = false;
  private contentLoaded: boolean = false;
  private pcDecorConfigured: boolean = false;
  private foldListenerRegistered: boolean = false;
  private childWindows: Map<string, window.Window> = new Map();
  private pendingChildWindows: Set<string> = new Set();
  private windowStageEpoch: number = 0;

  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    this.isPcFormFactor = isPcDeviceType(deviceInfo.deviceType);
    const isDark = this.context?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    this.syncAppearance(isDark);
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'FORMA_OHOS_FORM_FACTOR pc=%{public}d',
      this.isPcFormFactor ? 1 : 0
    );
    hilog.warn(
      LOG_DOMAIN,
      LOG_TAG,
      'EntryAbility onCreate reason=%{public}d deviceType=%{public}s pc=%{public}s',
      launchParam.launchReason,
      deviceInfo.deviceType,
      String(this.isPcFormFactor)
    );
    if (launchParam.launchReason === AbilityConstant.LaunchReason.CONTINUATION && want.parameters) {
      const fhmcPayload = want.parameters['fhmc'] as ArrayBuffer | undefined;
      if (fhmcPayload instanceof ArrayBuffer && fhmcPayload.byteLength > 0) {
        const ok = formaHost.restoreContinuity(fhmcPayload);
        hilog.warn(LOG_DOMAIN, LOG_TAG, 'FHMC restore ok=%{public}s', String(ok));
      }
    }
  }

  onContinue(wantParam: Record<string, Object>): AbilityConstant.OnContinueResult {
    const packet = formaHost.exportContinuity();
    if (packet && packet.byteLength > 0) {
      wantParam['fhmc'] = packet;
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FHMC export bytes=%{public}d', packet.byteLength);
      return AbilityConstant.OnContinueResult.AGREE;
    }
    return AbilityConstant.OnContinueResult.REJECT;
  }

  // DevEco SDK @ohos.app.ability.Configuration exposes colorMode only (no contrastMode or
  // reducedMotion getters/observers), so contrastMode=0 (Standard) and reducedMotion=false
  // are passed honestly until OHOS exposes OS getters.
  private syncAppearance(dark: boolean): void {
    formaHost.setAppearance(this.isPcFormFactor, dark, 0, false);
  }

  onConfigurationUpdate(newConfig: Configuration): void {
    const isDark = newConfig.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    this.syncAppearance(isDark);
    hilog.warn(LOG_DOMAIN, LOG_TAG, 'ConfigurationUpdate dark=%{public}s', String(isDark));
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    const isDark = this.context.config.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    this.syncAppearance(isDark);

    windowStage.getMainWindow((err, win) => {
      if (err.code !== 0 || !win) {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'getMainWindow failed code=%{public}d', err.code);
        return;
      }
      this.mainWindow = win;
      this.pushAvoidArea(win, window.AvoidAreaType.TYPE_SYSTEM);
      this.pushAvoidArea(win, window.AvoidAreaType.TYPE_CUTOUT);
      this.pushAvoidArea(win, window.AvoidAreaType.TYPE_KEYBOARD);
      this.pushAvoidArea(win, window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR);

      win.on('avoidAreaChange', (data) => {
        this.sendAvoidArea(data.type, data.area);
      });
      win.on('windowSizeChange', (size) => {
        formaHost.onWindowResize(size.width, size.height);
        hilog.warn(LOG_DOMAIN, LOG_TAG, 'windowSizeChange %{public}dx%{public}d', size.width, size.height);
      });
      this.setupFoldPostureListener();
      this.applyPcWindowChrome();
    });

    windowStage.loadContent('pages/Index', (err) => {
      if (err.code !== 0) {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'loadContent failed code=%{public}d', err.code);
        return;
      }
      this.contentLoaded = true;
      this.applyPcWindowChrome();
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PAGE_LOADED');
    });
  }

  onWindowStageDestroy(): void {
    this.windowStageEpoch += 1;
    this.contentLoaded = false;
    this.pcDecorConfigured = false;
    const children = Array.from(this.childWindows.entries());
    this.childWindows.clear();
    this.pendingChildWindows.clear();
    for (const entry of children) {
      const childName = entry[0];
      const child = entry[1];
      child.destroyWindow().catch((err: Object) => {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow failed name=%{public}s err=%{public}s', childName, String(err));
      });
    }
    if (this.foldListenerRegistered) {
      try {
        display.off('foldStatusChange');
      } catch (err) {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'display.off foldStatusChange failed: %{public}s', String(err));
      }
      this.foldListenerRegistered = false;
    }
    if (this.mainWindow) {
      this.mainWindow.off('avoidAreaChange');
      this.mainWindow.off('windowSizeChange');
      this.mainWindow = undefined;
    }
  }

  async createPcWindow(name: string, options?: PcChildWindowOptions): Promise<window.Window | undefined> {
    if (!this.isPcFormFactor) {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_REJECTED formFactor=mobile name=%{public}s', name);
      return undefined;
    }
    const trimmed = name.trim();
    if (trimmed.length === 0 || trimmed !== name || trimmed.length > MAX_WINDOW_NAME_LEN || hasControlChar(trimmed)) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid name=%{public}s', name);
      return undefined;
    }
    const width = options?.width;
    const height = options?.height;
    const hasWidth = width !== undefined;
    const hasHeight = height !== undefined;
    if (hasWidth !== hasHeight) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow requires both width and height name=%{public}s', trimmed);
      return undefined;
    }
    if (width !== undefined && height !== undefined) {
      if (!Number.isFinite(width) || !Number.isFinite(height) ||
          width <= 0 || height <= 0 || width > MAX_PC_WINDOW_DIM || height > MAX_PC_WINDOW_DIM) {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid size name=%{public}s', trimmed);
        return undefined;
      }
    }
    const x = options?.x;
    const y = options?.y;
    const hasX = x !== undefined;
    const hasY = y !== undefined;
    if (hasX !== hasY) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow requires both x and y name=%{public}s', trimmed);
      return undefined;
    }
    if (x !== undefined && y !== undefined && (!Number.isFinite(x) || !Number.isFinite(y))) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid position name=%{public}s', trimmed);
      return undefined;
    }
    const title = options?.title;
    if (title !== undefined && (title.length > MAX_WINDOW_TITLE_LEN || hasControlChar(title))) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid title name=%{public}s', trimmed);
      return undefined;
    }
    const displayId = options?.displayId;
    if (displayId !== undefined && (!Number.isFinite(displayId) || displayId < 0)) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow invalid displayId name=%{public}s', trimmed);
      return undefined;
    }
    if (this.childWindows.has(trimmed) || this.pendingChildWindows.has(trimmed)) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow duplicate name=%{public}s', trimmed);
      return undefined;
    }
    if (this.childWindows.size + this.pendingChildWindows.size >= MAX_PC_WINDOWS) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow cap reached max=%{public}d', MAX_PC_WINDOWS);
      return undefined;
    }
    if (!this.mainWindow) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow missing mainWindow name=%{public}s', trimmed);
      return undefined;
    }
    const epoch = this.windowStageEpoch;
    let parentId: number | undefined = undefined;
    try {
      parentId = this.mainWindow.getWindowProperties().id;
    } catch (err) {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'getWindowProperties failed name=%{public}s err=%{public}s', trimmed, String(err));
    }
    // Note: title is ignored by OHOS when decorEnabled is false (@ohos.window.d.ts:1466-1472).
    // Both window.createWindow overloads list SYSTEM_FLOAT_WINDOW in SDK docs (d.ts:1921-1925,1954-1958);
    // TYPE_DIALOG without that permission is tracked as PENDING-HARDWARE-OHOS.
    const config: window.Configuration = {
      name: trimmed,
      windowType: window.WindowType.TYPE_DIALOG,
      ctx: this.context,
      decorEnabled: options?.decorEnabled ?? false
    };
    if (parentId !== undefined) {
      config.parentId = parentId;
    }
    if (displayId !== undefined) {
      config.displayId = displayId;
    }
    if (title !== undefined) {
      config.title = title;
    }

    this.pendingChildWindows.add(trimmed);
    try {
      const child = await window.createWindow(config);
      if (!this.mainWindow || this.windowStageEpoch !== epoch) {
        try {
          await child.destroyWindow();
        } catch (destroyErr) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow after teardown failed name=%{public}s err=%{public}s', trimmed, String(destroyErr));
        }
        return undefined;
      }
      try {
        // PENDING-HARDWARE-OHOS: forma_xcomponent_napi.cpp:156 holds a single global HostState g_state;
        // secondary window XComponent surface routing is deferred beyond Wave 43 Task 4.
        await child.setUIContent('pages/Index');
        if (width !== undefined && height !== undefined) {
          await child.resize(width, height);
        }
        if (x !== undefined && y !== undefined) {
          await child.moveWindowTo(x, y);
        }
        await child.showWindow();
      } catch (setupErr) {
        try {
          await child.destroyWindow();
        } catch (destroyErr) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow after setup failure name=%{public}s err=%{public}s', trimmed, String(destroyErr));
        }
        throw setupErr as Error;
      }
      if (!this.mainWindow || this.windowStageEpoch !== epoch) {
        try {
          await child.destroyWindow();
        } catch (destroyErr) {
          hilog.error(LOG_DOMAIN, LOG_TAG, 'destroyWindow before register failed name=%{public}s err=%{public}s', trimmed, String(destroyErr));
        }
        return undefined;
      }
      this.childWindows.set(trimmed, child);
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_CREATED name=%{public}s count=%{public}d', trimmed, this.childWindows.size);
      return child;
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'createPcWindow failed name=%{public}s err=%{public}s', trimmed, String(err));
      return undefined;
    } finally {
      if (this.windowStageEpoch === epoch) {
        this.pendingChildWindows.delete(trimmed);
      }
    }
  }

  async closePcWindow(name: string): Promise<boolean> {
    if (!this.isPcFormFactor) {
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_REJECTED formFactor=mobile name=%{public}s', name);
      return false;
    }
    const child = this.childWindows.get(name);
    if (!child) {
      return false;
    }
    try {
      await child.destroyWindow();
      if (this.childWindows.get(name) === child) {
        this.childWindows.delete(name);
      }
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PC_WINDOW_CLOSED name=%{public}s count=%{public}d', name, this.childWindows.size);
      return true;
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'closePcWindow failed name=%{public}s err=%{public}s', name, String(err));
      return false;
    }
  }

  private applyPcWindowChrome(): void {
    if (!this.isPcFormFactor || !this.mainWindow || !this.contentLoaded || this.pcDecorConfigured) {
      return;
    }
    this.pcDecorConfigured = true;
    try {
      this.mainWindow.setWindowDecorVisible(false);
      this.mainWindow.setWindowTitleButtonVisible(true, true, true);
      // Note: WindowLimits defaults to px (`@ohos.window.d.ts:1540`; `pixelUnit` is API 22+).
      this.mainWindow.setWindowLimits({
        minWidth: 640,
        minHeight: 480
      }).catch((err: Object) => {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'setWindowLimits failed: %{public}s', String(err));
      });
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'PC window chrome setup failed: %{public}s', String(err));
    }
  }

  private pushAvoidArea(win: window.Window, areaType: window.AvoidAreaType): void {
    try {
      const area = win.getWindowAvoidArea(areaType);
      this.sendAvoidArea(areaType, area);
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'getWindowAvoidArea failed: %{public}s', String(err));
    }
  }

  private setupFoldPostureListener(): void {
    try {
      if (!display.isFoldable()) {
        return;
      }
      this.pushFoldPosture(display.getFoldStatus());
      display.on('foldStatusChange', (status: display.FoldStatus) => {
        this.pushFoldPosture(status);
      });
      this.foldListenerRegistered = true;
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'foldStatusChange setup failed: %{public}s', String(err));
    }
  }

  private pushFoldPosture(status: display.FoldStatus): void {
    try {
      let x = 0;
      let y = 0;
      let width = 0;
      let height = 0;
      const region = display.getCurrentFoldCreaseRegion();
      if (region && region.creaseRects && region.creaseRects.length > 0) {
        const first = region.creaseRects[0];
        x = first.left;
        y = first.top;
        width = first.width;
        height = first.height;
      }
      formaHost.onFoldPosture(true, foldStateCode(status), x, y, width, height);
    } catch (err) {
      hilog.error(LOG_DOMAIN, LOG_TAG, 'pushFoldPosture failed: %{public}s', String(err));
    }
  }

  private sendAvoidArea(areaType: window.AvoidAreaType, area: window.AvoidArea): void {
    const payload = JSON.stringify({
      type: avoidAreaTypeName(areaType),
      top: area.topRect.height,
      right: area.rightRect.width,
      bottom: area.bottomRect.height,
      left: area.leftRect.width
    });
    formaHost.onAvoidArea(payload);
  }
}
