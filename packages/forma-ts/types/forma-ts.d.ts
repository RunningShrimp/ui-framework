/**
 * FormaUI Forma-TS — 类型契约(`"forma/ui"` 与全局 `FormaTS` 同源)。
 *
 * SSOT 关系:运行时行为真源是 `src/forma.js`(Rust 宿主经 `include_str!` 内嵌);
 * 本文件是它的 TS 视图,二者同步修改。
 */

export as namespace FormaTS;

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

export function signal<T>(initial: T): Signal<T>;
export function memo<T>(fn: () => T): Memo<T>;
export function computed<T>(fn: () => T): Computed<T>;
export function effect(fn: () => void): void;
export function createRoot<T>(fn: (dispose: () => void) => T): T;
export function dispatchActions(): number;

/** 语义颜色角色名(与内核 `ColorRole` 0..=12 一一对应)。 */
export type ColorRoleName =
  | "background"
  | "surface"
  | "elevated"
  | "text"
  | "text_muted"
  | "textMuted"
  | "accent"
  | "on_accent"
  | "onAccent"
  | "danger"
  | "border"
  | "focus_ring"
  | "focusRing"
  | "success"
  | "warning"
  | "info";

/** 节点属性(与 `UiCommand` IR `NodePropPatch` 同构)。 */
export interface VNodeProps {
  /** 键控差量身份(使用 `Map`/`Set`,无原型链键名碰撞)。 */
  key?: string;
  /** 文本节点内容。 */
  text?: string;
  /** 按钮标签(同步更新可见文本与 AX `AccessibleName`)。 */
  label?: string;
  width?: number;
  height?: number;
  /** 四边相同内边距(px)。 */
  padding?: number;
  /** 子项间距(px)。 */
  gap?: number;
  direction?: "row" | "column";
  align?: "stretch" | "start" | "center" | "end";
  justify?: "start" | "center" | "end" | "space_between";
  /** 背景色索引(0..12)、语义 `ColorRoleName` 或 RGBA8 数组。 */
  background?: number | ColorRoleName | [number, number, number, number];
  /** 文字色索引(0..12)、语义 `ColorRoleName` 或 RGBA8 数组。 */
  color?: number | ColorRoleName | [number, number, number, number];
  /** 表面角色(随 `AdaptiveEnvironment` 解析材质档位)。 */
  surface?: "canvas" | "elevated" | "chrome" | "transient" | "scrim";
  /** 语义角色:文本 title/body/caption;视图 list/listitem 等。 */
  role?: string;
  /** 无障碍名(交互节点必填)。 */
  name?: string;
  checked?: boolean;
  selected?: boolean;
  multiselectable?: boolean;
  disabled?: boolean;
  /** 表单初值。 */
  value?: string;
  /** 意图(EI-07:destructive 拦截默认键盘提交)。 */
  intent?: "primary" | "secondary" | "destructive";
  overflow?: "visible" | "hidden";
  shrink?: boolean;
  flexShrink?: number;
  scrollOffset?: number;
  /** 动作回调(`ActionId(u32)` 同步分发,取代 `pollActions()` 文本匹配)。 */
  onTrigger?: () => void;
}

/** 虚拟节点(`h` 的产物)。 */
export interface VNode {
  kind: string;
  props: VNodeProps;
  children: VNode[];
}

export function h(
  kind: string,
  props?: VNodeProps | null,
  ...children: (VNode | null | undefined)[]
): VNode;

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

/** Agent 动作风险档(与 `forma-ax` 治理台账同口径)。 */
export type RiskTier = "read_only" | "reversible" | "destructive";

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

/** 兼容旧版桥回动作结构(`forma.pollActions()`)。 */
export interface PollAction {
  node: number;
  kind: "click";
  name: string;
}

declare global {
  interface FormaHost {
    /** 单通道二进制 `UiCommand` 批量提交(`ArrayBuffer`)。 */
    submitCommands(buffer: ArrayBuffer): number;
    /** 排干并同步调用 `ActionId(u32)` 回调表。 */
    dispatchActions(): number;
    createNode(kind: string, propsJson: string): number;
    appendChild(parent: number, child: number): number;
    removeNode(node: number): number;
    insertBefore(parent: number, child: number, index: number): number;
    setText(node: number, text: string): number;
    setAccessible(node: number, role: string, name: string): number;
    updateNode(node: number, propsJson: string): number;
    tick(): number;
    finish(root: number): number;
    lastError(): string;
    requestApproval(name: string): number;
    confirmApproval(request: number): number;
    pendingApprovals(): number;
    pollActions(): PollAction[];
  }
  var forma: FormaHost;
}

export {};
