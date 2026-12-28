/**
 * FormaUI Forma-TS — 类型契约(`"forma/ui"` 与全局 `FormaTS` 同源)。
 *
 * SSOT 关系:枚举与 wire 协议类型全部从 `./generated_ir` 导入/再导出(零手写重复枚举);
 * 运行时行为真源是 `src/forma.js`(Rust 宿主经 `include_str!` 内嵌)。
 */

import type {
  ActionIntentName,
  AxRoleName,
  AxStateBits,
  AxStateName,
  ColorRoleName,
  ColorSpecV2,
  EnvOverrideV2,
  FormaIRNamespace,
  FuicV2Batch,
  IconIdName,
  InsetsV2,
  KeyName,
  LayoutAlignName,
  LayoutDirectionName,
  LayoutJustifyName,
  ModifierOpV2,
  NodeKindV2Name,
  OverlayKindName,
  PartIdName,
  Radii4,
  Rgba8,
  RiskTierName,
  SceneItemV2,
  SizeSpecV2,
  SurfaceRoleName,
  TextRoleName,
  U64Value,
  UiEventV2,
} from "./generated_ir";

export type {
  ActionIntentName,
  AxRoleName,
  AxStateBits,
  AxStateName,
  ColorRoleName,
  ColorSpecV2,
  EnvOverrideV2,
  FormaIRNamespace,
  FuicV2Batch,
  IconIdName,
  InsetsV2,
  KeyName,
  LayoutAlignName,
  LayoutDirectionName,
  LayoutJustifyName,
  ModifierOpV2,
  NodeKindV2Name,
  OverlayKindName,
  PartIdName,
  Radii4,
  Rgba8,
  RiskTierName,
  SceneItemV2,
  SizeSpecV2,
  SurfaceRoleName,
  TextRoleName,
  U64Value,
  UiEventV2,
} from "./generated_ir";

export as namespace FormaTS;

/** 可选信号命名(用于 `snapshotSignals` / `restoreSignals`)。 */
export interface SignalOptions {
  key?: string;
  name?: string;
  scope_id?: string | number;
  scope?: string | number;
}

/** 响应式信号(绑定 `forma-kernel::ReactiveGraph`,暴露 `.value` 与 `get()`/`set()` 别名)。 */
export interface Signal<T> {
  value: T;
  get(): T;
  set(next: T): void;
}

/** 惰性缓存计算值(绑定 `forma-kernel::ReactiveGraph`)。 */
export interface Memo<T> {
  readonly value: T;
  get(): T;
}

/** `Memo<T>` 别名。 */
export type Computed<T> = Memo<T>;

export type SnapshotTypeTag = "null" | "boolean" | "number" | "string" | "array" | "object";

export interface SignalSnapshotEntry {
  scope_id: string | number;
  key: string;
  value_json: string;
  type_tag: SnapshotTypeTag;
}

export interface SignalSnapshot {
  schema_version: 1;
  entries: SignalSnapshotEntry[];
}

export function signal<T>(initial: T, options?: string | SignalOptions): Signal<T>;
export function memo<T>(fn: () => T): Memo<T>;
export function computed<T>(fn: () => T): Computed<T>;
export function effect(fn: () => void | (() => void)): void;
export function createRoot<T>(fn: (dispose: () => void) => T): T;
export function dispatchEvents(): number;
export function dispatchActions(): number;
export function attachWebHost(wasmHost: WebFuicHost): FormaHost;
export function snapshotSignals(): SignalSnapshot;
export function restoreSignals(snapshot: SignalSnapshot): number;

/** `wasm-bindgen` 暴露的 `FuicWebHost` 绑定接口(`submit_fuic` / `drain_events` / `tick_fuic_web_host`)。 */
export interface WebFuicHost {
  submit_fuic(bytes: Uint8Array): number;
  drain_events?(): Uint8Array | ArrayBuffer;
  tick_fuic_web_host?(): number | void;
  check_write_guard?(): number | void;
}

/** 宽松名称联合(同时接受 PascalCase / snake_case / camelCase 字符串或原始数值鉴别值)。 */
export type EnumInput<T extends string> = T | Lowercase<T> | Uncapitalize<T> | string | number;

/** 颜色输入:角色索引(0..=12)、语义 `ColorRoleName`、RGBA8 数组或 `ColorSpecV2`。 */
export type ColorInput = number | ColorRoleName | Rgba8 | ColorSpecV2;

/** 阴影属性规格。 */
export interface ShadowSpec {
  color?: Rgba8;
  blur?: number;
  spread?: number;
  offset?: readonly [number, number];
}

/** 边框属性规格。 */
export interface BorderSpec {
  width: number;
  color: ColorInput;
}

/** 不可变 `Modifier` 值构造器(覆盖全部 8 类 `ModifierOpV2`)。 */
export declare class Modifier {
  static new(): Modifier;
  readonly ops: ModifierOpV2[];
  toOps(): ModifierOpV2[];
  merge(other: Modifier | ModifierOpV2[]): Modifier;
  append(other: Modifier | ModifierOpV2[]): Modifier;

  // 1. 布局
  width(v: number | "auto" | `${number}%` | SizeSpecV2): Modifier;
  widthPercent(p: number): Modifier;
  widthAuto(): Modifier;
  height(v: number | "auto" | `${number}%` | SizeSpecV2): Modifier;
  heightPercent(p: number): Modifier;
  heightAuto(): Modifier;
  size(w: number | "auto" | `${number}%` | SizeSpecV2, h: number | "auto" | `${number}%` | SizeSpecV2): Modifier;
  minSize(w: number | "auto" | `${number}%` | SizeSpecV2, h: number | "auto" | `${number}%` | SizeSpecV2): Modifier;
  maxSize(w: number | "auto" | `${number}%` | SizeSpecV2, h: number | "auto" | `${number}%` | SizeSpecV2): Modifier;
  aspectRatio(r: number): Modifier;
  padding(v: number | Partial<InsetsV2>): Modifier;
  margin(v: number | Partial<InsetsV2>): Modifier;
  gap(v: number): Modifier;
  direction(dir: EnumInput<LayoutDirectionName>): Modifier;
  flex(opts: { grow?: number | null; shrink?: number | null; basis?: number | SizeSpecV2 | null; wrap?: boolean | null }): Modifier;
  flexGrow(g: number): Modifier;
  flexShrink(s: number): Modifier;
  align(opts: {
    items?: EnumInput<LayoutAlignName> | null;
    justify?: EnumInput<LayoutJustifyName> | null;
    alignSelf?: EnumInput<LayoutAlignName> | null;
  }): Modifier;
  scroll(axis?: string | number, offset?: number | null): Modifier;
  zIndex(z: number): Modifier;
  contentClamp(maxCh: number): Modifier;

  // 2. 视觉
  background(color: ColorInput): Modifier;
  foreground(color: ColorInput): Modifier;
  surface(role: EnumInput<SurfaceRoleName>): Modifier;
  border(width: number, color: ColorInput): Modifier;
  cornerRadius(r: number | Radii4): Modifier;
  concentricRadius(minRadius: number): Modifier;
  shadow(spec: ShadowSpec): Modifier;
  opacity(v: number): Modifier;
  clip(shape: boolean | string | number): Modifier;

  // 3. 状态选择器
  whenState(state: string | number, modOrFn: Modifier | ModifierOpV2[] | ((m: Modifier) => Modifier)): Modifier;

  // 4. 输入 / 命令 / 快捷键 / 拖拽 / 手势 / AgentAction
  command(id: U64Value, handler?: (ev: UiEventV2) => void): Modifier;
  bindCallback(event: string | number, id: number): Modifier;
  on(event: string | number, fnOrId: number | ((ev: UiEventV2) => void)): Modifier;
  onClick(fnOrId: number | ((ev: UiEventV2) => void)): Modifier;
  drag(spec: {
    axis?: string | number;
    thresholdDp?: number;
    command?: U64Value | null;
    callback?: number | ((ev: UiEventV2) => void) | null;
  }): Modifier;
  gesture(spec: GestureSpec): Modifier;
  shortcut(spec: {
    primary?: boolean;
    shift?: boolean;
    alt?: boolean;
    key: EnumInput<KeyName>;
    command: U64Value;
    handler?: (ev: UiEventV2) => void;
  }): Modifier;
  actionIntent(intent: EnumInput<ActionIntentName>): Modifier;
  agentAction(name: string, description?: string, risk?: EnumInput<RiskTierName>): Modifier;
  cursor(kind: string | number): Modifier;
  hitSlop(v: number | Partial<InsetsV2>): Modifier;

  // 5. 过渡动效
  transition(spec: TransitionSpec): Modifier;

  // 6. 无障碍与焦点
  axRole(role: EnumInput<AxRoleName>): Modifier;
  axName(name: string): Modifier;
  axStates(setBits: AxStateBits, clearBits?: AxStateBits): Modifier;
  axLive(mode: string | number): Modifier;
  focusOrder(order: number): Modifier;
  focusable(val: boolean): Modifier;
  focusTrap(val: boolean): Modifier;

  // 7. 环境覆盖
  envOverride(ov: EnvOverrideV2): Modifier;

  // 8. 自定义绘制
  customPaint(itemsOrCallback: SceneItemV2[] | number | { kind: "Static"; items: SceneItemV2[] } | { kind: "DynamicRef"; callback: number }): Modifier;
}

export interface GestureSpec {
  kind: "Tap" | "DoubleTap" | "LongPress" | "Drag" | "EdgeSwipe" | "Pinch" | "Pan" | string;
  axis?: string | number;
  thresholdDp?: number;
  edge?: string | number;
  zoneDp?: number;
  callback?: number | ((ev: UiEventV2) => void);
}

export type TransitionSpec =
  | { kind: "Spring" | "spring"; propertyMask?: number; dampingMilli?: number; stiffness?: number }
  | { kind: "LinearMs" | "linear" | "linearMs"; propertyMask?: number; durationMs?: number };

export function gesture(spec: GestureSpec): Modifier;
export function transition(spec: TransitionSpec): Modifier;
export function customPaint(
  itemsOrCallback: SceneItemV2[] | number | { kind: "Static"; items: SceneItemV2[] } | { kind: "DynamicRef"; callback: number }
): Modifier;

/** 节点属性(编码至 `FUIC` v2 `ModifierOpV2` 与 `SetText`)。 */
export interface VNodeProps {
  /** 键控差量身份(使用 `Map`/`Set`,无原型链键名碰撞)。 */
  key?: string;
  /** 文本节点内容。 */
  text?: string;
  /** 文本角色鉴别(`TextRoleName`)。 */
  textRole?: EnumInput<TextRoleName>;
  /** 多行文本标记。 */
  multiline?: boolean;
  /** 按钮标签(同步更新可见文本与 AX `AccessibleName`)。 */
  label?: string;
  width?: number | "auto" | `${number}%` | SizeSpecV2;
  height?: number | "auto" | `${number}%` | SizeSpecV2;
  minHeight?: number | "auto" | `${number}%` | SizeSpecV2;
  /** 内边距(px 或四边对象)。 */
  padding?: number | Partial<InsetsV2>;
  /** 外边距(px 或四边对象)。 */
  margin?: number | Partial<InsetsV2>;
  /** 子项间距(px)。 */
  gap?: number;
  direction?: "row" | "column" | LayoutDirectionName;
  align?: "stretch" | "start" | "center" | "end" | LayoutAlignName;
  justify?: "start" | "center" | "end" | "space_between" | "space_around" | LayoutJustifyName;
  /** 背景色角色索引(0..=12)、语义 `ColorRoleName` 或 RGBA8 数组。 */
  background?: ColorInput;
  /** 文字色角色索引(0..=12)、语义 `ColorRoleName` 或 RGBA8 数组。 */
  color?: ColorInput;
  /** 表面角色(随 `AdaptiveEnvironment` 解析材质档位)。 */
  surface?: "canvas" | "elevated" | "chrome" | "transient" | "scrim" | SurfaceRoleName;
  border?: BorderSpec;
  cornerRadius?: number | Radii4;
  shadow?: ShadowSpec;
  opacity?: number;
  clip?: boolean | string | number;
  /** 语义角色:文本节点为 `TextRoleName`;视图节点为全部 27 个 `AxRoleName`。 */
  role?: AxRoleName | Lowercase<AxRoleName> | TextRoleName | Lowercase<TextRoleName> | string;
  /** 无障碍名(交互节点必填)。 */
  name?: string;
  /** 14-bit `AxStates` 位掩码(`0x0000..=0x3FFF`)。 */
  axStates?: AxStateBits;
  checked?: boolean;
  selected?: boolean;
  multiselectable?: boolean;
  disabled?: boolean;
  /** 表单初值。 */
  value?: string;
  /** 意图(EI-07:destructive 拦截默认键盘提交)。 */
  intent?: "primary" | "secondary" | "destructive" | ActionIntentName;
  overflow?: "visible" | "hidden";
  shrink?: boolean;
  flexGrow?: number;
  flexShrink?: number;
  scrollAxis?: string | number;
  scrollOffset?: number;
  overlayKind?: EnumInput<OverlayKindName>;
  anchor?: number | null;
  dismissOnOutside?: boolean;
  modalScrim?: boolean;
  modifier?: Modifier;
  /** 动作回调(`FUEV` v2 `Callback(id)` 同步分发)。 */
  onTrigger?: (ev?: UiEventV2) => void;
  onDrag?: (ev: UiEventV2) => void;
  onOverlayClose?: (ev: UiEventV2) => void;
}

/** 虚拟节点(`h` 的产物)。 */
export interface VNode {
  kind: Lowercase<NodeKindV2Name> | NodeKindV2Name | string;
  props: VNodeProps;
  children: VNode[];
}

export type VNodeChild = VNode | null | undefined | VNodeChild[];

export function h(kind: string, props?: VNodeProps | null, ...children: VNodeChild[]): VNode;
export function column(props?: VNodeProps | null, ...children: VNodeChild[]): VNode;
export function row(props?: VNodeProps | null, ...children: VNodeChild[]): VNode;
export function stack(props?: VNodeProps | null, ...children: VNodeChild[]): VNode;
export function scroll(props?: VNodeProps | null, ...children: VNodeChild[]): VNode;
export function text(content: string | number | boolean, props?: VNodeProps | null): VNode;
export function text(props: VNodeProps): VNode;
export function title(content: string | number | boolean, props?: VNodeProps | null): VNode;
export function caption(content: string | number | boolean, props?: VNodeProps | null): VNode;
export function button(label: string, propsOrOnTrigger?: VNodeProps | ((ev?: UiEventV2) => void)): VNode;
export function button(props: VNodeProps): VNode;
export function input(props?: VNodeProps | null): VNode;
export function checkbox(props?: VNodeProps | null): VNode;
export function radio(props?: VNodeProps | null): VNode;

/** `mount` 的产物:根句柄 + 增量 `patch` + 原子 `unmount`。 */
export interface MountedView {
  root: number;
  patch(next: VNode): number;
  unmount(): void;
}

export function mount(vnode: VNode, parent?: number): MountedView;

/** 声明式视图定义:状态工厂 + 渲染函数(首帧与后续更新均单次执行 `render`)。 */
export interface ViewDefinition<S> {
  state?: () => S;
  render(vm: ViewModel<S>): VNode;
}

/** `defineView` / `app` 返回的控制器。 */
export interface ViewController<S> {
  vm: ViewModel<S>;
  state: { [K in keyof S]: Signal<S[K]> };
  set(key: string, value: unknown): void;
  /** 成功返回 `>= 0` 根句柄,失败返回 `-1`。 */
  mount(parent?: number): number;
  update(): void;
  unmount(): void;
}

/** 视图模型:状态信号集 + 兜底 `set`。 */
export interface ViewModel<S> {
  state: { [K in keyof S]: Signal<S[K]> };
  set(key: string, value: unknown): void;
}

export function defineView<S>(def: ViewDefinition<S>): ViewController<S>;
export function app<S>(def: ViewDefinition<S>): ViewController<S>;

/** 瘦身 `SPEC-V2-04` 表单镜像。 */
export interface FormFieldDescriptor {
  name: string;
  kind: string;
  label: string;
  required: boolean;
  defaultValue?: unknown;
  placeholder: string;
  options: unknown[];
  rules: unknown[];
  style: unknown;
}

export interface FormSchema {
  id: string;
  title: string;
  submitLabel: string;
  intent: string | number;
  fields: FormFieldDescriptor[];
}

export interface FormController {
  schema: FormSchema;
  fields: FormFieldDescriptor[];
  submitting: Signal<boolean>;
  get(name: string): unknown;
  set(name: string, value: unknown): void;
  touch(name: string): void;
  error(name: string): string | null;
  setError(name: string, message: string | null): void;
  clearErrors(): void;
  values(): Record<string, unknown>;
  reset(): void;
}

export function field(name: string, spec?: Partial<FormFieldDescriptor>): FormFieldDescriptor;
export function formSchema(id: string, fields: FormFieldDescriptor[]): FormSchema;
export function formSchema(spec: Partial<FormSchema>): FormSchema;
export function useForm(schema: FormSchema, initialValues?: Record<string, unknown>): FormController;
export function AutoForm(formOrSchema: FormController | FormSchema, props?: VNodeProps & { onSubmit?: (values: Record<string, unknown>) => void }): VNode;

/** Agent 动作风险档(与 `generated_ir` `RiskTierName` 同源)。 */
export type RiskTier = "read_only" | "reversible" | "destructive" | RiskTierName;

export interface AgentActionSpec {
  name: string;
  description?: string;
  risk?: RiskTier;
  run(payload: unknown): unknown;
}

export interface AgentActionHandle {
  meta: { name: string; description: string; risk: RiskTier };
  invokeFromUser(payload?: unknown): unknown;
  invokeFromAgent(payload?: unknown): unknown;
  approve(requestId: number): unknown;
}

export function agentAction(spec: AgentActionSpec): AgentActionHandle;

declare global {
  interface FormaHost {
    /** 单通道二进制 `FUIC` v2 批量提交(`ArrayBuffer`)。 */
    submitBatch(buffer: ArrayBuffer): number;
    /** 排干二进制 `FUEV` v2 事件帧(`ArrayBuffer`)。 */
    drainEvents(): ArrayBuffer;
    /** 解码并同步分发 `FUEV` v2 事件帧。 */
    dispatchEvents(): number;
    /** `dispatchEvents` 别名。 */
    dispatchActions(): number;
    /** 校验当前帧相位写守卫(P3–P7 拒绝写入并写入 `lastError()`)。 */
    checkWriteGuard?(): number;
    tick(): number;
    lastError(): string;
    requestApproval(name: string): number;
    confirmApproval(request: number): number;
    pendingApprovals(): number;
  }
  var forma: FormaHost;
  var FormaIR: FormaIRNamespace;
}

export {};
