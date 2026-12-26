use std::path::Path;

/// 剥除 TypeScript 类型(oxc parser → typescript transform → codegen)。
/// 只允许可擦除 TS 语法(interface/类型标注),demo 源有此约束。
pub(super) fn strip_typescript(filename: &str, source: &str) -> Result<String, String> {
    let allocator = oxc_allocator::Allocator::default();
    let source_type = oxc_span::SourceType::ts();
    let mut parsed = oxc_parser::Parser::new(&allocator, source, source_type).parse();
    if let Some(error) = parsed.errors.first() {
        return Err(format!("parse: {error}"));
    }
    let semantic = oxc_semantic::SemanticBuilder::new().build(&parsed.program);
    let transformed = oxc_transformer::Transformer::new(
        &allocator,
        Path::new(filename),
        &oxc_transformer::TransformOptions::default(),
    )
    .build_with_scoping(semantic.semantic.into_scoping(), &mut parsed.program);
    if let Some(error) = transformed.errors.first() {
        return Err(format!("transform: {error}"));
    }
    Ok(oxc_codegen::Codegen::new().build(&parsed.program).code)
}
