import { hilog } from '@kit.PerformanceAnalysisKit';

const LOG_DOMAIN: number = 0xF026;
const LOG_TAG: string = 'FORMA_OHOS';

@Entry
@Component
struct Index {
  build() {
    Column() {
      XComponent({
        id: 'forma_surface',
        type: XComponentType.SURFACE,
        libraryname: 'forma_ohos_host'
      })
        .width('100%')
        .height('100%')
        .onLoad(() => {
          hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_XCOMPONENT_ONLOAD');
        })
        .onDestroy(() => {
          hilog.warn(LOG_DOMAIN, LOG_TAG, 'FORMA_OHOS_XCOMPONENT_ONDESTROY');
        })
    }
    .width('100%')
    .height('100%')
    .expandSafeArea([SafeAreaType.SYSTEM], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM])
  }
}
