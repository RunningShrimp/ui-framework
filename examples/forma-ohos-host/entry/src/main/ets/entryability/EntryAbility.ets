import { AbilityConstant, Configuration, ConfigurationConstant, UIAbility, Want } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { display, window } from '@kit.ArkUI';
import formaHost from 'libforma_ohos_host.so';

const LOG_DOMAIN: number = 0xF026;
const LOG_TAG: string = 'FORMA_OHOS';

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

  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    this.isPcFormFactor = isPcDeviceType(deviceInfo.deviceType);
    formaHost.setFormFactor(this.isPcFormFactor);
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

  onConfigurationUpdate(newConfig: Configuration): void {
    const isDark = newConfig.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    formaHost.setDarkMode(isDark);
    hilog.warn(LOG_DOMAIN, LOG_TAG, 'ConfigurationUpdate dark=%{public}s', String(isDark));
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    const isDark = this.context.config.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    formaHost.setDarkMode(isDark);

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
    this.contentLoaded = false;
    this.pcDecorConfigured = false;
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
