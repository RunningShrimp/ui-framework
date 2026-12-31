/**
 * Forma-TS hand-maintained `FUIC` v2 / `FUEV` v2 codec type declarations.
 *
 * Imports generated discriminant union types and protocol constants from `./generated_ir`.
 * Wire layout matches `crates/forma-runtime/src/ir.rs`.
 */

import type {
  ActionIntentName,
  AxRoleName,
  AxStateBits,
  AxStateName,
  ColorRoleName,
  FormaIRConstants,
  GridAutoFlowName,
  IconIdName,
  KeyName,
  LayoutAlignName,
  LayoutDirectionName,
  LayoutJustifyName,
  NodeKindName,
  OverlayKindName,
  PartIdName,
  RiskTierName,
  SurfaceRoleName,
  TextRoleName,
} from "./generated_ir";

export type {
  ActionIntentName,
  AxRoleName,
  AxStateBits,
  AxStateName,
  ColorRoleName,
  FormaIRConstants,
  GridAutoFlowName,
  IconIdName,
  KeyName,
  LayoutAlignName,
  LayoutDirectionName,
  LayoutJustifyName,
  NodeKindName,
  OverlayKindName,
  PartIdName,
  RiskTierName,
  SurfaceRoleName,
  TextRoleName,
} from "./generated_ir";

export type Rgba8 = readonly [number, number, number, number];
export type U64Value = number | bigint;

export interface Insets {
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
  readonly left: number;
}

export interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export type Radii4 = readonly [number, number, number, number];

export type SizeSpec =
  | { readonly kind: "Fixed"; readonly value: number }
  | { readonly kind: "Percent"; readonly value: number }
  | { readonly kind: "Auto" };

export type GridTrack =
  | { readonly kind: "Px"; readonly value: number }
  | { readonly kind: "Percent"; readonly value: number }
  | { readonly kind: "Fr"; readonly value: number }
  | { readonly kind: "Auto" }
  | { readonly kind: "MinContent" }
  | { readonly kind: "MaxContent" };

export type ColorSpec =
  | { readonly kind: "Literal"; readonly rgba: Rgba8 }
  | { readonly kind: "Role"; readonly role: number; readonly fallback?: Rgba8 | null };

export type EnvOverride =
  | { readonly kind: "ColorScheme"; readonly value: number }
  | { readonly kind: "ContrastMode"; readonly value: number }
  | { readonly kind: "Density"; readonly value: number }
  | { readonly kind: "StylePackageId"; readonly value: string }
  | { readonly kind: "TextScale"; readonly value: number }
  | { readonly kind: "Locale"; readonly value: string }
  | { readonly kind: "Custom"; readonly key: string; readonly value: string };

export type PathCommand =
  | { readonly cmd: "MoveTo"; readonly x: number; readonly y: number }
  | { readonly cmd: "LineTo"; readonly x: number; readonly y: number }
  | { readonly cmd: "QuadTo"; readonly cx: number; readonly cy: number; readonly x: number; readonly y: number }
  | {
      readonly cmd: "CubicTo";
      readonly c1x: number;
      readonly c1y: number;
      readonly c2x: number;
      readonly c2y: number;
      readonly x: number;
      readonly y: number;
    }
  | { readonly cmd: "Close" };

export type Paint =
  | { readonly kind: "Solid"; readonly rgba: Rgba8 }
  | {
      readonly kind: "LinearGradient";
      readonly start: readonly [number, number];
      readonly end: readonly [number, number];
      readonly stops: ReadonlyArray<readonly [number, Rgba8]>;
    }
  | {
      readonly kind: "RadialGradient";
      readonly center: readonly [number, number];
      readonly radius: number;
      readonly stops: ReadonlyArray<readonly [number, Rgba8]>;
    };

export type SceneItem =
  | { readonly kind: "Rect"; readonly rect: Rect; readonly rgba: Rgba8; readonly clip?: Rect | null }
  | {
      readonly kind: "Path";
      readonly commands: ReadonlyArray<PathCommand>;
      readonly rgba: Rgba8;
      readonly clip?: Rect | null;
    }
  | {
      readonly kind: "RoundedRect";
      readonly rect: Rect;
      readonly radii: Radii4;
      readonly fill: Paint;
      readonly border?: { readonly width: number; readonly color: Rgba8 } | null;
      readonly clip?: Rect | null;
    }
  | {
      readonly kind: "BoxShadow";
      readonly rect: Rect;
      readonly radii: Radii4;
      readonly color: Rgba8;
      readonly blur: number;
      readonly spread: number;
      readonly offset: readonly [number, number];
      readonly clip?: Rect | null;
    }
  | {
      readonly kind: "BackdropBlur";
      readonly rect: Rect;
      readonly radii: Radii4;
      readonly sigma: number;
      readonly tint: Rgba8;
      readonly clip?: Rect | null;
    }
  | {
      readonly kind: "Image";
      readonly rect: Rect;
      readonly width: number;
      readonly height: number;
      readonly rgba: Uint8Array | ReadonlyArray<number>;
      readonly contentId: U64Value;
      readonly fit: number;
      readonly radii: Radii4;
      readonly clip?: Rect | null;
    }
  | {
      readonly kind: "PushLayer";
      readonly clip?: { readonly rect: Rect; readonly radii: Radii4 } | null;
      readonly opacity: number;
      readonly transform: readonly [number, number, number, number, number, number];
    }
  | { readonly kind: "PopLayer" };

export type ModifierOp =
  | { readonly op: "Width"; readonly value: SizeSpec }
  | { readonly op: "Height"; readonly value: SizeSpec }
  | { readonly op: "MinSize"; readonly width: SizeSpec; readonly height: SizeSpec }
  | { readonly op: "MaxSize"; readonly width: SizeSpec; readonly height: SizeSpec }
  | { readonly op: "AspectRatio"; readonly value: number }
  | { readonly op: "Padding"; readonly value: Insets }
  | { readonly op: "Margin"; readonly value: Insets }
  | { readonly op: "Gap"; readonly value: number }
  | { readonly op: "Direction"; readonly value: number }
  | {
      readonly op: "Flex";
      readonly grow?: number | null;
      readonly shrink?: number | null;
      readonly basis?: SizeSpec | null;
      readonly wrap?: boolean | null;
    }
  | {
      readonly op: "Align";
      readonly items?: number | null;
      readonly justify?: number | null;
      readonly alignSelf?: number | null;
    }
  | { readonly op: "Scroll"; readonly axis: number; readonly offset?: number | null }
  | { readonly op: "ZIndex"; readonly value: number }
  | { readonly op: "ContentClamp"; readonly maxCh: number }
  | {
      readonly op: "Grid";
      readonly columns: ReadonlyArray<GridTrack>;
      readonly rows: ReadonlyArray<GridTrack>;
      readonly autoFlow: number;
    }
  | { readonly op: "Background"; readonly value: ColorSpec }
  | { readonly op: "Foreground"; readonly value: ColorSpec }
  | { readonly op: "Surface"; readonly value: number }
  | { readonly op: "Border"; readonly width: number; readonly color: ColorSpec }
  | { readonly op: "CornerRadius"; readonly kind: "Explicit"; readonly radii: Radii4 }
  | { readonly op: "CornerRadius"; readonly kind: "Concentric"; readonly minRadius: number }
  | {
      readonly op: "Shadow";
      readonly color: Rgba8;
      readonly blur: number;
      readonly spread: number;
      readonly offset: readonly [number, number];
    }
  | { readonly op: "Opacity"; readonly value: number }
  | { readonly op: "Clip"; readonly value: number }
  | { readonly op: "WhenState"; readonly state: number; readonly ops: ReadonlyArray<ModifierOp> }
  | { readonly op: "Command"; readonly id: U64Value }
  | { readonly op: "BindCallback"; readonly event: number; readonly id: number }
  | {
      readonly op: "Drag";
      readonly axis: number;
      readonly thresholdDp: number;
      readonly command?: U64Value | null;
      readonly callback?: number | null;
    }
  | { readonly op: "Gesture"; readonly kind: "Tap" | "DoubleTap" | "LongPress" | "Pinch" | "Pan"; readonly callback: number }
  | {
      readonly op: "Gesture";
      readonly kind: "Drag";
      readonly axis: number;
      readonly thresholdDp: number;
      readonly callback: number;
    }
  | {
      readonly op: "Gesture";
      readonly kind: "EdgeSwipe";
      readonly edge: number;
      readonly zoneDp: number;
      readonly callback: number;
    }
  | {
      readonly op: "Shortcut";
      readonly primary: boolean;
      readonly shift: boolean;
      readonly alt: boolean;
      readonly key: number;
      readonly command: U64Value;
    }
  | { readonly op: "ActionIntent"; readonly value: number }
  | { readonly op: "AgentAction"; readonly name: string; readonly description: string; readonly risk: number }
  | { readonly op: "Cursor"; readonly value: number }
  | { readonly op: "HitSlop"; readonly value: Insets }
  | {
      readonly op: "Transition";
      readonly kind: "Spring";
      readonly propertyMask: number;
      readonly dampingMilli: number;
      readonly stiffness: number;
    }
  | {
      readonly op: "Transition";
      readonly kind: "LinearMs";
      readonly propertyMask: number;
      readonly durationMs: number;
    }
  | { readonly op: "AxRole"; readonly value: number }
  | { readonly op: "AxName"; readonly value: string }
  | { readonly op: "AxStates"; readonly set: AxStateBits; readonly clear: AxStateBits }
  | { readonly op: "AxLive"; readonly value: number }
  | { readonly op: "FocusOrder"; readonly value: number }
  | { readonly op: "Focusable"; readonly value: boolean }
  | { readonly op: "FocusTrap"; readonly value: boolean }
  | { readonly op: "EnvOverride"; readonly value: EnvOverride }
  | { readonly op: "CustomPaint"; readonly kind: "Static"; readonly items: ReadonlyArray<SceneItem> }
  | { readonly op: "CustomPaint"; readonly kind: "DynamicRef"; readonly callback: number };

export type UiEvent =
  | { readonly tag: "Command"; readonly command: U64Value }
  | { readonly tag: "Callback"; readonly callback: number }
  | { readonly tag: "Drag"; readonly node: number; readonly phase: number; readonly dx: number; readonly dy: number }
  | { readonly tag: "OverlayClosed"; readonly node: number }
  | { readonly tag: "KeyShortcut"; readonly command: U64Value };

export declare class FuicBatch {
  constructor();
  createNode(id: number, kind: number, key?: string | null): this;
  setModifiers(id: number, mode: number, ops: ReadonlyArray<ModifierOp>): this;
  setText(id: number, text: string, roleDiscriminant: number, multiline: boolean): this;
  insertChild(parent: number, child: number, index?: number | null): this;
  removeSubtree(id: number): this;
  overlayOpen(
    id: number,
    kind: number,
    anchor: number | null | undefined,
    dismissOnOutside: boolean,
    modalScrim: boolean
  ): this;
  overlayClose(id: number): this;
  dragBegin(id: number, pointerX: number, pointerY: number): this;
  dragUpdate(id: number, dx: number, dy: number): this;
  dragEnd(id: number): this;
  dragCancel(id: number): this;
  setEnv(id: number, overrides: ReadonlyArray<EnvOverride>): this;
  bindCommand(id: number, command: U64Value, event: number): this;
  commit(rootId: number): this;
  finish(): ArrayBuffer;
}

export declare function decodeEvents(buffer: ArrayBuffer): UiEvent[];

export interface FormaIRNamespace extends FormaIRConstants {
  readonly FuicBatch: new () => FuicBatch;
  readonly decodeEvents: (buffer: ArrayBuffer) => UiEvent[];
}

export declare const FormaIR: FormaIRNamespace;
export default FormaIR;
