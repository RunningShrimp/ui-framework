/**
 * FormaUI Forma-TS — 类型契约。
 *
 * SSOT 关系:运行时行为真源是 `src/forma.js`(Rust 宿主经 include_str! 内嵌);
 * 本文件是它的 TS 视图,二者同步修改。`forma` 与 `FormaTS` 两个全局由引擎宿主
 * 注入(QuickJS),消费方不 import。
 */

export as namespace FormaTS;

/** 响应式信号(显式零魔法,core-engine §7.2)。 */
export interface Signal<T> {
  get(): T;
  set(next: T): void;
}

/** 惰性缓存计算值。 */
export interface Computed<T> {
  get(): T;
}

export function signal<T>(initial: T): Signal<T>;
export function computed<T>(fn: () => T): Computed<T>;
export function effect(fn: () => void): void;

/** 节点属性(M6 口径:与 forma-runtime-ts Props 解码表同构)。 */
export interface VNodeProps {
  /** 键控差量身份(M5);只参与 diff,不进入宿主 props。 */
  key?: string;
  /** 文本节点内容。 */
  text?: string;
  /** 按钮标签。 */
  label?: string;
  width?: number;
  height?: number;
  /** 四边相同内边距(px)。 */
  padding?: number;
  /** 子项间距(px)。 */
  gap?: number;
  direction?: "row" | "column";
  align?: string;
  justify?: string;
  /** 背景色索引(0..7,宿主调色板)。 */
  background?: number;
  /** 文字色索引(0..7)。 */
  color?: number;
  /** 语义角色:文本 title/body/caption;视图 list/listitem 等(AX 同构)。 */
  role?: string;
  /** 无障碍名(交互节点必填,core-engine 红线)。 */
  name?: string;
  checked?: boolean;
  selected?: boolean;
  multiselectable?: boolean;
  disabled?: boolean;
  /** 表单初值。 */
  value?: string;
  /** 意图(EI-07:destructive 参与键盘拦截)。 */
  intent?: "primary" | "destructive";
  overflow?: "visible" | "hidden";
  shrink?: boolean;
}

/** 虚拟节点(h 的产物)。 */
export interface VNode {
  kind: string;
  props: VNodeProps;
  children: VNode[];
}

export function h(
  kind: string,
  props?: VNodeProps | null,
  ...children: VNode[]
): VNode;

/** mount 的产物:根句柄 + 增量 patch 入口。 */
export interface MountedView {
  root: number;
  patch(next: VNode): number;
}

export function mount(vnode: VNode, parent?: number): MountedView;

/** 声明式视图定义:状态工厂 + 渲染函数(render 内读取的信号自动订阅)。 */
export interface ViewDefinition<S> {
  state?: () => S;
  render(vm: ViewModel<S>): VNode;
}

/** defineView 返回的控制器:mount 后信号变更经 effect 增量 patch。 */
export interface ViewController<S> {
  vm: ViewModel<S>;
  state: { [K in keyof S]: Signal<S[K]> };
  set(key: string, value: unknown): void;
  mount(parent?: number): number;
  update(): void;
}

/** 视图模型:状态信号集 + 兜底 set。 */
export interface ViewModel<S> {
  state: { [K in keyof S]: Signal<S[K]> };
  set(key: string, value: unknown): void;
}

export function defineView<S>(def: ViewDefinition<S>): ViewController<S>;

/** Agent 动作风险档(与 forma-ax 治理台账同口径)。 */
export type RiskTier = "read_only" | "reversible" | "destructive";

export interface AgentActionSpec {
  name: string;
  description?: string;
  risk?: RiskTier;
  run(payload: unknown): unknown;
}

export interface AgentActionHandle {
  meta: { name: string; description: string; risk: RiskTier };
  /** 用户通道:destructive 也直接执行(人类在场)。 */
  invokeFromUser(payload?: unknown): unknown;
  /** Agent 通道:destructive 先挂 HITL 台账,抛 approval_required。 */
  invokeFromAgent(payload?: unknown): unknown;
  /** 人工确认通道:核销台账后执行。 */
  approve(requestId: number): unknown;
}

export function agentAction(spec: AgentActionSpec): AgentActionHandle;

/** M7:桥回的用户动作(`forma.pollActions()` 排干;node 为 JS 句柄)。 */
export interface PollAction {
  node: number;
  kind: "click";
  name: string;
}

declare global {
  /** 宿主注入的底层 API 表(参考实现 crates/forma-runtime-ts)。 */
  interface FormaHost {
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
    /** M7:排干引擎桥回的用户动作(指针命中/键盘激活统一为 click)。 */
    pollActions(): PollAction[];
  }
  var forma: FormaHost;
}

export {};
