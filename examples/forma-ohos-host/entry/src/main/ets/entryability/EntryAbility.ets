import { AbilityConstant, Configuration, ConfigurationConstant, UIAbility, Want } from '@kit.AbilityKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { window } from '@kit.ArkUI';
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

export default class EntryAbility extends UIAbility {
  private mainWindow: window.Window | undefined = undefined;

  onCreate(want: Want, launchParam: AbilityConstant.LaunchParam): void {
    hilog.warn(LOG_DOMAIN, LOG_TAG, 'EntryAbility onCreate reason=%{public}d', launchParam.launchReason);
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
    return AbilityConstant.OnContinueResult.MISMATCH;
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
    });

    windowStage.loadContent('pages/Index', (err) => {
      if (err.code !== 0) {
        hilog.error(LOG_DOMAIN, LOG_TAG, 'loadContent failed code=%{public}d', err.code);
        return;
      }
      hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_PAGE_LOADED');
    });
  }

  onWindowStageDestroy(): void {
    if (this.mainWindow) {
      this.mainWindow.off('avoidAreaChange');
      this.mainWindow.off('windowSizeChange');
      this.mainWindow = undefined;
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
