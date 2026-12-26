use super::*;

/// Index source-local bindings using an already checked package, rather than
/// asking an isolated file to resolve its imported formatting protocol again.
/// The caller supplies both roots and offset; no discovery or I/O happens here.
pub fn index_package_source(
    source: &str,
    ast: &Program,
    program: &TypedProgram,
    base: usize,
) -> (Vec<AnalysisSymbol>, Vec<SymbolOccurrence>) {
    let belongs = |span: Span| span.start >= base && span.end <= base + source.len();
    let mut local = program
        .functions
        .iter()
        .filter(|function| !function.generated && belongs(function.span))
        .cloned()
        .collect::<Vec<_>>();
    for function in &mut local {
        relocate(&mut function.span, base);
        for param in &mut function.params {
            relocate(&mut param.span, base);
        }
        relocate_expr(&mut function.body, base);
    }
    let syntax = parse_lossless(source);
    SymbolIndexBuilder::new(source, &syntax.tokens, ast).build_functions(&local)
}

fn relocate(span: &mut Span, base: usize) {
    span.start = span.start.saturating_sub(base);
    span.end = span.end.saturating_sub(base);
}

fn relocate_expr(expr: &mut TExpr, base: usize) {
    relocate(&mut expr.span, base);
    match &mut expr.kind {
        TExprKind::Let { value, .. }
        | TExprKind::Set { value, .. }
        | TExprKind::Defer(value)
        | TExprKind::Return(value)
        | TExprKind::Convert { value }
        | TExprKind::Try { value, .. }
        | TExprKind::BorrowTemporary { value, .. }
        | TExprKind::Const { value, .. } => relocate_expr(value, base),
        TExprKind::Do(items)
        | TExprKind::Call { args: items, .. }
        | TExprKind::GenericCall { args: items, .. }
        | TExprKind::CallValue { args: items, .. }
        | TExprKind::StructInit { fields: items, .. }
        | TExprKind::EnumInit { fields: items, .. } => {
            for item in items {
                relocate_expr(item, base);
            }
        }
        TExprKind::If {
            condition,
            then_expr,
            else_expr,
        } => {
            relocate_expr(condition, base);
            relocate_expr(then_expr, base);
            relocate_expr(else_expr, base);
        }
        TExprKind::While { condition, body } => {
            relocate_expr(condition, base);
            relocate_expr(body, base);
        }
        TExprKind::Loop { body } => relocate_expr(body, base),
        TExprKind::Break(value) => {
            if let Some(value) = value {
                relocate_expr(value, base);
            }
        }
        TExprKind::Match { value, arms } => {
            relocate_expr(value, base);
            for arm in arms {
                relocate(&mut arm.span, base);
                if let Some(guard) = &mut arm.guard {
                    relocate_expr(guard, base);
                }
                relocate_expr(&mut arm.body, base);
            }
        }
        TExprKind::Lambda { params, body, .. } => {
            for param in params {
                relocate(&mut param.span, base);
            }
            relocate_expr(body, base);
        }
        TExprKind::Unit
        | TExprKind::Bool(_)
        | TExprKind::Int(_)
        | TExprKind::Float(_)
        | TExprKind::String(_)
        | TExprKind::Var(_)
        | TExprKind::Continue
        | TExprKind::Borrow { .. }
        | TExprKind::FnRef { .. }
        | TExprKind::FnPointer { .. }
        | TExprKind::Field { .. } => {}
    }
}
