//! Wave 10 visual proof gallery renderer.
//!
//! Renders 5 high-resolution PNG proofs into `/tmp/forma-wave10-gallery/` using
//! FormaUI's real `FrameEngine`, `CpuBackend`, and `forma-rust-dsl` widgets:
//! - `01-ide-syntax-highlight.png` (1200x760)
//! - `02-responsive-mobile-390x844.png` (390x844)
//! - `03-responsive-landscape-844x390.png` (844x390)
//! - `04-responsive-tablet-1024x768.png` (1024x768)
//! - `05-responsive-desktop-1600x900.png` (1600x900)

#![forbid(unsafe_code)]

use std::path::Path;
use std::time::Instant;

use forma_design::dlp::DefaultPack;
use forma_design::{
    ColorScheme, ContainerSizeClass, DesignLanguagePack, FluidScale, SafeAreaInsets,
    ViewportMetrics,
};
use forma_kernel::{
    AdaptiveEnvironment, ColorRole, FormaError, PixelBuffer, ReactiveGraph, Role, Stroke,
};
use forma_layout::Size;
use forma_render::{CpuBackend, encode_png};
use forma_runtime::FrameEngine;
use forma_rust_dsl::prelude::{
    AdaptiveShell, CodeView, ContainerQueryBox, Direction, EdgeInsets, Element, ResponsiveGrid,
    RichSpan, SyntaxLang, Text, TextKind, View, mount, sync_semantics,
};
use forma_rust_dsl::{Align, Justify};
use forma_syntax::{
    DiagnosticRange, DiagnosticSeverity, HighlightLang, IncrementalHighlighter, SyntaxTheme,
    TokenKind, find_matching_bracket_for_lang,
};

const OUT_DIR: &str = "/tmp/forma-wave10-gallery";

const RUST_SAMPLE: &str = r##"/// Incremental span-preserving highlighter demo for Wave 10.
/* outer block comment /* nested inner comment */ still comment */
#[derive(Clone, Debug)]
pub struct SpanSummary<'a> {
    pub label: &'a str,
    pub total_spans: usize,
    pub ratio: f32,
}

impl<'a> SpanSummary<'a> {
    /// Build a formatted report covering up to `0..=64` cached lines.
    pub fn format_report(&self, engine: &FrameEngine) -> Result<Option<String>, String> {
        let mut count: usize = 0;
        let banner = r#"forma-ide:
            raw multi-line template
            preserving every span!"#;
        // Walk visible line budget and accumulate active span count.
        for line_idx in 0..=64 {
            match line_idx {
                0 => println!("{}", banner),
                idx if idx < self.total_spans => count += 1,
                _ => break,
            }
        }
        let scale: f32 = 1.25;
        let detail = format!("{} :: spans={} ({:.2}x)", self.label, count, scale);
        let items: Vec<String> = vec![detail];
        let _active = engine.table_counts();
        return Ok(items.into_iter().next());
    }
}"##;

#[derive(Copy, Clone)]
struct CardSpec {
    tag: &'static str,
    title: &'static str,
    metric: &'static str,
    detail: &'static str,
    accent: [u8; 4],
}

const CARDS: [CardSpec; 8] = [
    CardSpec {
        tag: "KERNEL",
        title: "Frame Loop",
        metric: "60 fps",
        detail: "Deterministic P0-P7 tick",
        accent: [56, 189, 248, 255],
    },
    CardSpec {
        tag: "TEXT",
        title: "Highlighter",
        metric: "O(1) edit",
        detail: "Stateful cross-line lexer",
        accent: [129, 140, 248, 255],
    },
    CardSpec {
        tag: "LAYOUT",
        title: "Grid Flow",
        metric: "±4 dp",
        detail: "4-pass hysteresis solver",
        accent: [52, 211, 153, 255],
    },
    CardSpec {
        tag: "A11Y",
        title: "Semantics",
        metric: "100%",
        detail: "Named roles on controls",
        accent: [251, 191, 36, 255],
    },
    CardSpec {
        tag: "DESIGN",
        title: "DLP Tokens",
        metric: "Dark+",
        detail: "Unified color & type scale",
        accent: [244, 114, 182, 255],
    },
    CardSpec {
        tag: "RENDER",
        title: "CpuBackend",
        metric: "RGBA8",
        detail: "Lossless PNG readback",
        accent: [96, 165, 250, 255],
    },
    CardSpec {
        tag: "RESPONSIVE",
        title: "Breakpoints",
        metric: "5 tiers",
        detail: "Compact to XLarge shell",
        accent: [45, 212, 191, 255],
    },
    CardSpec {
        tag: "QUERY",
        title: "Container",
        metric: "Fluid",
        detail: "Local width adaptation",
        accent: [167, 139, 250, 255],
    },
];

fn err(msg: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation { reason: msg.into() }
}

fn find_line_col(source: &str, needle: &str) -> Result<(usize, usize), FormaError> {
    for (idx, line) in source.lines().enumerate() {
        if let Some(col) = line.find(needle) {
            return Ok((idx, col));
        }
    }
    Err(err(format!("needle not found in sample: {needle}")))
}

fn make_diagnostic(
    source: &str,
    needle: &str,
    severity: DiagnosticSeverity,
) -> Result<DiagnosticRange, FormaError> {
    let (line, start_col) = find_line_col(source, needle)?;
    Ok(DiagnosticRange {
        line,
        start_col,
        end_col: start_col + needle.len(),
        severity,
    })
}

fn render_view(
    width: u32,
    height: u32,
    dark: bool,
    view: View,
) -> Result<(PixelBuffer, f64), FormaError> {
    let w16 = u16::try_from(width).map_err(|_| err(format!("width exceeds u16: {width}")))?;
    let h16 = u16::try_from(height).map_err(|_| err(format!("height exceeds u16: {height}")))?;
    let env = AdaptiveEnvironment {
        color_scheme: if dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        },
        ..AdaptiveEnvironment::default()
    };
    let resolved = DefaultPack.resolve_tokens(&env);
    let mut engine = FrameEngine::new(Size {
        width: width as f32,
        height: height as f32,
    });
    engine.set_backend(Box::new(CpuBackend::new(w16, h16)));
    engine.set_adaptive_environment(env)?;
    engine.set_resolved_tokens(resolved);

    let graph = ReactiveGraph::new();
    let mounted = mount(&mut engine, None, &view)?;
    sync_semantics(&mut engine, &mounted.semantics)?;

    let start = Instant::now();
    let _ = engine.tick(&graph, mounted.root)?;
    let frame = engine.capture_rgba()?;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    Ok((frame, elapsed_ms))
}

fn write_png(dir: &Path, filename: &str, frame: &PixelBuffer) -> Result<usize, FormaError> {
    let bytes = encode_png(frame)?;
    let path = dir.join(filename);
    std::fs::write(&path, &bytes)
        .map_err(|e| err(format!("failed writing {}: {e}", path.display())))?;
    Ok(bytes.len())
}

fn pill(label: impl Into<String>, bg: [u8; 4], fg: [u8; 4]) -> Element {
    let text = label.into();
    Element::new(Role::Generic, text.clone())
        .padding_xy(8.0, 3.0)
        .radii([10.0; 4])
        .fill(bg)
        .align(Align::Center)
        .no_shrink()
        .push(Text::caption(text).color(fg))
}

fn dot(color: [u8; 4], size: f32, name: &str) -> Element {
    Element::new(Role::Generic, name.to_string())
        .width(size)
        .height(size)
        .radii([size * 0.5; 4])
        .fill(color)
        .no_shrink()
}

fn build_ide_view() -> Result<View, FormaError> {
    let active_line = find_line_col(RUST_SAMPLE, "let detail = format!")?.0;
    let cursor_pos = find_line_col(RUST_SAMPLE, "-> Result<Option<String>, String> {")?;
    let brace_col = cursor_pos.1 + "-> Result<Option<String>, String> ".len();

    let diagnostics = vec![
        make_diagnostic(RUST_SAMPLE, "return Ok(items", DiagnosticSeverity::Warning)?,
        make_diagnostic(
            RUST_SAMPLE,
            "engine.table_counts()",
            DiagnosticSeverity::Info,
        )?,
        make_diagnostic(RUST_SAMPLE, "self.total_spans", DiagnosticSeverity::Error)?,
    ];

    let bg_chrome = [24, 24, 28, 255];
    let bg_sidebar = [31, 31, 36, 255];
    let bg_tab_active = [30, 30, 30, 255];
    let bg_status = [0, 122, 204, 255];
    let border_col = [52, 56, 66, 255];
    let fg_main = [228, 232, 240, 255];
    let fg_muted = [148, 156, 172, 255];

    let header = Element::new(Role::Generic, "IDE Header")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .height(42.0)
        .padding_xy(14.0, 6.0)
        .fill(bg_chrome)
        .border(Stroke {
            width: 1.0,
            color: border_col,
        })
        .no_shrink()
        .push(
            Element::row(10.0)
                .align(Align::Center)
                .push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .push(dot([255, 95, 86, 255], 10.0, "Close"))
                        .push(dot([255, 189, 46, 255], 10.0, "Minimize"))
                        .push(dot([39, 201, 63, 255], 10.0, "Zoom")),
                )
                .push(
                    Element::new(Role::Tab, "lib.rs")
                        .padding_xy(12.0, 5.0)
                        .radii([6.0, 6.0, 0.0, 0.0])
                        .fill(bg_tab_active)
                        .border(Stroke {
                            width: 1.0,
                            color: [86, 156, 214, 255],
                        })
                        .push(Text::caption("lib.rs").color(fg_main)),
                )
                .push(
                    Element::new(Role::Tab, "highlight.rs")
                        .padding_xy(10.0, 5.0)
                        .push(Text::caption("highlight.rs").color(fg_muted)),
                )
                .push(Text::caption("Rust · UTF-8 · Dark+").color(fg_muted)),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(pill("1 Error", [82, 28, 32, 255], [248, 113, 113, 255]))
                .push(pill("1 Warn", [74, 56, 18, 255], [250, 204, 21, 255]))
                .push(pill("1 Info", [24, 52, 82, 255], [96, 165, 250, 255])),
        );

    let files = [
        ("Cargo.toml", false),
        ("lib.rs", true),
        ("highlight.rs", false),
        ("highlight_langs.rs", false),
        ("highlight_lex.rs", false),
        ("outline.rs", false),
        ("engine.rs", false),
    ];
    let mut explorer = Element::new(Role::Navigation, "Explorer")
        .direction(Direction::Column)
        .width(210.0)
        .padding(12.0)
        .with_gap(6.0)
        .fill(bg_sidebar)
        .border(Stroke {
            width: 1.0,
            color: border_col,
        })
        .no_shrink()
        .push(Text::caption("EXPLORER").color(fg_muted))
        .push(Text::new("forma-text/src").color(fg_main));

    for (name, active) in files {
        let mut item = Element::new(Role::Generic, name)
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .padding_xy(8.0, 5.0)
            .radii([4.0; 4]);
        if active {
            item = item.fill([45, 55, 72, 255]);
        }
        item = item.push(Text::caption(name).color(if active { fg_main } else { fg_muted }));
        if active {
            item = item.push(dot([244, 71, 71, 255], 6.0, "Active diagnostic"));
        }
        explorer = explorer.push(item);
    }

    explorer = explorer.push(
        Element::new(Role::Generic, "Search Box")
            .direction(Direction::Column)
            .padding(10.0)
            .with_gap(4.0)
            .radii([6.0; 4])
            .fill([22, 24, 29, 255])
            .border(Stroke {
                width: 1.0,
                color: [234, 179, 8, 120],
            })
            .push(Text::caption("FIND IN FILE").color([250, 204, 21, 255]))
            .push(Text::new("\"span\"").color(fg_main))
            .push(Text::caption("Highlighted across view").color(fg_muted)),
    );

    let lines: Vec<String> = RUST_SAMPLE.lines().map(ToOwned::to_owned).collect();
    let mut highlighter = IncrementalHighlighter::new(HighlightLang::Rust);
    highlighter.set_document(HighlightLang::Rust, lines.clone());
    let bracket =
        find_matching_bracket_for_lang(HighlightLang::Rust, &lines, cursor_pos.0, brace_col);
    let caption_size = TextKind::Caption.style().0;
    let highlighted_lines: Vec<Vec<RichSpan>> = (0..lines.len())
        .map(|idx| {
            highlighter
                .line_spans(
                    idx,
                    caption_size,
                    SyntaxTheme::DarkPlus,
                    &diagnostics,
                    "span",
                    bracket,
                )
                .into_iter()
                .map(|s| RichSpan {
                    start: s.start,
                    end: s.end,
                    weight: s.weight,
                    size: s.size,
                    color: s.color,
                    italic: s.italic,
                    underline: s.underline,
                    background: s.background,
                })
                .collect()
        })
        .collect();
    let line_diagnostics = diagnostics
        .iter()
        .map(|d| {
            let role = match d.severity {
                DiagnosticSeverity::Error => ColorRole::Danger,
                DiagnosticSeverity::Warning => ColorRole::Warning,
                DiagnosticSeverity::Info => ColorRole::Info,
            };
            (d.line, role)
        })
        .collect();

    let code_view = CodeView::new("IDE Rust Editor", RUST_SAMPLE)
        .language(SyntaxLang::Rust)
        .line_numbers(true)
        .active_line(Some(active_line))
        .highlighted_lines(highlighted_lines)
        .line_diagnostics(line_diagnostics)
        .background(SyntaxTheme::DarkPlus.editor_bg())
        .active_line_bg(SyntaxTheme::DarkPlus.active_line_bg())
        .gutter_color(SyntaxTheme::DarkPlus.gutter_fg())
        .text_color(SyntaxTheme::DarkPlus.style_for(TokenKind::Plain).color);

    let editor_pane = Element::new(Role::Generic, "Editor Pane")
        .direction(Direction::Column)
        .flex_grow(1.0)
        .padding(12.0)
        .with_gap(8.0)
        .fill([18, 18, 22, 255])
        .push(
            Element::row(10.0)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .push(Text::caption("crates / forma-text / src / lib.rs").color(fg_muted))
                .push(
                    Text::caption("Bracket match: { }   ·   Query: \"span\"")
                        .color([134, 186, 232, 255]),
                ),
        )
        .push(code_view);

    let status_bar = Element::new(Role::Generic, "Status Bar")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .height(28.0)
        .padding_xy(14.0, 4.0)
        .fill(bg_status)
        .no_shrink()
        .push(
            Element::row(12.0)
                .align(Align::Center)
                .push(Text::caption("main*").color([255, 255, 255, 255]))
                .push(Text::caption("1E  1W  1I").color([255, 255, 255, 255])),
        )
        .push(
            Text::caption(format!(
                "Ln {}, Col {}   ·   Spaces: 4   ·   UTF-8   ·   Rust   ·   Dark+",
                cursor_pos.0 + 1,
                brace_col + 1
            ))
            .color([255, 255, 255, 255]),
        );

    let root = Element::new(Role::Generic, "Forma IDE Workspace")
        .direction(Direction::Column)
        .width(1200.0)
        .height(760.0)
        .fill(bg_chrome)
        .push(header)
        .push(
            Element::row(0.0)
                .flex_grow(1.0)
                .push(explorer)
                .push(editor_pane),
        )
        .push(status_bar);

    Ok(View::Element(root))
}

fn feature_card(spec: CardSpec, compact: bool) -> Element {
    let pad = if compact { 8.0 } else { 12.0 };
    let gap = if compact { 3.0 } else { 6.0 };
    let mut card = Element::new(Role::Generic, format!("Card {}", spec.title))
        .direction(Direction::Column)
        .padding(pad)
        .with_gap(gap)
        .radii([10.0; 4])
        .fill([30, 34, 42, 255])
        .border(Stroke {
            width: 1.0,
            color: [54, 61, 74, 255],
        })
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .push(dot(spec.accent, 8.0, spec.tag))
                        .push(Text::caption(spec.tag).color(spec.accent)),
                )
                .push(pill(spec.metric, [44, 50, 62, 255], [226, 232, 240, 255])),
        )
        .push(Text::new(spec.title).color([241, 245, 249, 255]));
    if !compact {
        card = card.push(Text::caption(spec.detail).color([148, 163, 184, 255]));
    }
    card
}

fn query_badge(name: &str, width_dp: f32) -> ContainerQueryBox {
    ContainerQueryBox::new(name, width_dp, |class, cw| {
        let accent = match class {
            ContainerSizeClass::Xs | ContainerSizeClass::Sm => [251, 191, 36, 255],
            ContainerSizeClass::Md => [52, 211, 153, 255],
            ContainerSizeClass::Lg | ContainerSizeClass::Xl => [96, 165, 250, 255],
        };
        Element::new(Role::Generic, format!("{name} Content"))
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .padding_xy(10.0, 6.0)
            .radii([8.0; 4])
            .fill([28, 32, 40, 255])
            .border(Stroke {
                width: 1.0,
                color: [56, 64, 78, 255],
            })
            .push(
                Text::caption(format!("ContainerQueryBox · {cw:.0} dp"))
                    .color([203, 213, 225, 255]),
            )
            .push(pill(format!("{class:?}"), [42, 48, 60, 255], accent))
    })
}

fn metric_row(label: &str, value: String) -> Element {
    Element::row(8.0)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .padding_xy(8.0, 5.0)
        .radii([6.0; 4])
        .fill([30, 34, 42, 255])
        .push(Text::caption(label).color([148, 163, 184, 255]))
        .push(Text::caption(value).color([241, 245, 249, 255]))
}

fn build_responsive_view(
    name: &str,
    metrics: ViewportMetrics,
    card_count: usize,
    columns_override: Option<usize>,
    compact_cards: bool,
    with_detail_pane: bool,
) -> View {
    let nav_items = vec![
        "Home".to_string(),
        "Layout".to_string(),
        "Tokens".to_string(),
        "Setup".to_string(),
    ];
    let sidebar_w = match metrics.navigation_mode() {
        forma_design::NavigationMode::Rail => 64.0,
        forma_design::NavigationMode::Sidebar => {
            metrics.snap_dp(FluidScale::new(200.0, 260.0, 840.0, 1920.0).eval(metrics.width_dp))
        }
        _ => 0.0,
    };
    let detail_w = if with_detail_pane {
        metrics.snap_dp(FluidScale::new(280.0, 360.0, 840.0, 1920.0).eval(metrics.width_dp))
    } else {
        0.0
    };
    let main_w = (metrics.effective_width_dp() - sidebar_w - detail_w).max(0.0);
    let pad_x = if compact_cards { 10.0 } else { 14.0 };
    let inner_w = (main_w - pad_x * 2.0).max(0.0);

    let header = Element::new(Role::Generic, format!("{name} Header"))
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .padding_xy(pad_x, if compact_cards { 6.0 } else { 10.0 })
        .fill([22, 25, 31, 255])
        .border(Stroke {
            width: 1.0,
            color: [48, 54, 66, 255],
        })
        .no_shrink()
        .push(
            Element::column(2.0)
                .push(Text::title("FormaUI").color([248, 250, 252, 255]))
                .push(
                    Text::caption(format!(
                        "{:?} · {:?} · {:.0}×{:.0} dp @{:.0}×",
                        metrics.size_class(),
                        metrics.navigation_mode(),
                        metrics.width_dp,
                        metrics.height_dp,
                        metrics.scale_factor
                    ))
                    .color([148, 163, 184, 255]),
                ),
        )
        .push(pill(
            format!(
                "{} cols",
                columns_override.unwrap_or_else(|| metrics.recommended_columns())
            ),
            [36, 48, 68, 255],
            [125, 211, 252, 255],
        ));

    let mut grid = ResponsiveGrid::new(format!("{name} Grid"), metrics)
        .gap(if compact_cards { 8.0 } else { 12.0 })
        .items(
            CARDS
                .iter()
                .take(card_count)
                .map(|c| feature_card(*c, compact_cards)),
        );
    if let Some(cols) = columns_override {
        grid = grid.columns(cols);
    }

    let body = Element::new(Role::Generic, format!("{name} Body Content"))
        .direction(Direction::Column)
        .flex_grow(1.0)
        .padding_insets(EdgeInsets::symmetric(
            pad_x,
            if compact_cards { 8.0 } else { 12.0 },
        ))
        .with_gap(if compact_cards { 8.0 } else { 12.0 })
        .push(query_badge(&format!("{name} Query"), inner_w))
        .push(grid);

    let mut shell = AdaptiveShell::new(name, metrics)
        .nav_items(nav_items)
        .active_index(1)
        .header(header)
        .body(body)
        .action_prefix("nav");

    if with_detail_pane {
        let (px_w, px_h) = metrics.physical_size_px();
        let detail = ContainerQueryBox::new("Desktop Detail Query", detail_w, |class, cw| {
            Element::new(Role::Generic, "Detail Inspector")
                .direction(Direction::Column)
                .padding(14.0)
                .with_gap(8.0)
                .push(Text::title("Metrics").color([248, 250, 252, 255]))
                .push(
                    Text::caption("ContainerQueryBox inspector readout")
                        .color([148, 163, 184, 255]),
                )
                .push(metric_row("Container", format!("{class:?} ({cw:.0} dp)")))
                .push(metric_row(
                    "SizeClass",
                    format!("{:?}", metrics.size_class()),
                ))
                .push(metric_row(
                    "HeightClass",
                    format!("{:?}", metrics.height_class()),
                ))
                .push(metric_row(
                    "Orientation",
                    format!("{:?}", metrics.orientation()),
                ))
                .push(metric_row(
                    "Aspect",
                    format!("{:?}", metrics.aspect_category()),
                ))
                .push(metric_row(
                    "NavMode",
                    format!("{:?}", metrics.navigation_mode()),
                ))
                .push(metric_row(
                    "Effective",
                    format!(
                        "{:.0}×{:.0} dp",
                        metrics.effective_width_dp(),
                        metrics.effective_height_dp()
                    ),
                ))
                .push(metric_row("Physical", format!("{px_w}×{px_h} px")))
                .push(metric_row(
                    "Grid Cols",
                    format!("{}", metrics.recommended_columns()),
                ))
                .push(metric_row(
                    "Gutter",
                    format!("{:.1} dp", metrics.recommended_gutter_dp()),
                ))
                .push(metric_row(
                    "Margin",
                    format!("{:.1} dp", metrics.recommended_margin_dp()),
                ))
        });
        shell = shell.detail_pane(detail);
    }

    View::Element(
        shell
            .to_element()
            .width(metrics.width_dp)
            .height(metrics.height_dp),
    )
}

fn main() -> Result<(), FormaError> {
    let out_dir = Path::new(OUT_DIR);
    std::fs::create_dir_all(out_dir)
        .map_err(|e| err(format!("failed creating {}: {e}", out_dir.display())))?;

    let specs: Vec<(&str, u32, u32, bool, View)> = vec![
        (
            "01-ide-syntax-highlight.png",
            1200,
            760,
            true,
            build_ide_view()?,
        ),
        (
            "02-responsive-mobile-390x844.png",
            390,
            844,
            true,
            build_responsive_view(
                "Mobile",
                ViewportMetrics::new(390.0, 844.0, 2.0).with_safe_area(SafeAreaInsets {
                    top: 24.0,
                    bottom: 20.0,
                    left: 0.0,
                    right: 0.0,
                }),
                6,
                None,
                false,
                false,
            ),
        ),
        (
            "03-responsive-landscape-844x390.png",
            844,
            390,
            true,
            build_responsive_view(
                "Landscape",
                ViewportMetrics::new(844.0, 390.0, 2.0),
                6,
                Some(2),
                true,
                false,
            ),
        ),
        (
            "04-responsive-tablet-1024x768.png",
            1024,
            768,
            true,
            build_responsive_view(
                "Tablet",
                ViewportMetrics::new(1024.0, 768.0, 2.0),
                6,
                None,
                false,
                false,
            ),
        ),
        (
            "05-responsive-desktop-1600x900.png",
            1600,
            900,
            true,
            build_responsive_view(
                "Desktop",
                ViewportMetrics::new(1600.0, 900.0, 1.0),
                8,
                None,
                false,
                true,
            ),
        ),
    ];

    for (name, w, h, dark, view) in specs {
        let (frame, ms) = render_view(w, h, dark, view)?;
        let bytes = write_png(out_dir, name, &frame)?;
        println!(
            "{}  {}x{}  {} bytes  {:.2} ms",
            out_dir.join(name).display(),
            frame.width,
            frame.height,
            bytes,
            ms
        );
    }

    Ok(())
}
