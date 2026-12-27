//! Internal consistency checks for lowered MIR.
//!
//! The verifier exists to catch compiler bugs — a lowering mistake, a pass that
//! rewrites a block into an inconsistent state — before code generation turns
//! them into a miscompile that only shows up as wrong output at runtime.
//!
//! Failures are reported as `SL0700` diagnostics rather than panics. A v0.1.1
//! exit condition is that malformed source never panics the compiler, and a
//! panicking verifier would quietly weaken that guarantee for any input that
//! happened to trip a bug.
//!
//! Verification is not free, so it runs only in debug builds or when
//! `SLOPIUM_VERIFY_MIR=1` is set. See [`enabled`].

use crate::ast::Type;
use crate::cfg::{defs, successors, terminator_uses, uses, Cfg};
use crate::diagnostic::{codes, Diagnostic};
use crate::mir::{BinaryOp, Instruction, LocalId, MirFunction, MirModule, Terminator};

/// Whether MIR verification should run.
///
/// Debug builds always verify. Release builds opt in through
/// `SLOPIUM_VERIFY_MIR=1` so continuous integration can check the compiler it
/// actually ships.
pub fn enabled() -> bool {
    cfg!(debug_assertions)
        || std::env::var_os("SLOPIUM_VERIFY_MIR").is_some_and(|value| value == "1")
}

/// Verifies every function in `module`, returning one diagnostic per failure.
///
/// An empty result means the module passed. Callers should treat any result as
/// fatal: continuing to code generation with invalid MIR is what this is meant
/// to prevent.
pub fn verify_module(file: &str, module: &MirModule) -> Vec<Diagnostic> {
    verify_module_after(file, module, None)
}

fn verify_module_after(file: &str, module: &MirModule, phase: Option<&str>) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    for function in &module.functions {
        verify_function(file, function, phase, &mut errors);
    }
    for test in &module.tests {
        verify_function(file, &test.function, phase, &mut errors);
    }
    for function in module
        .functions
        .iter()
        .chain(module.tests.iter().map(|test| &test.function))
    {
        verify_extern_calls(file, module, function, phase, &mut errors);
        verify_direct_calls(file, module, function, phase, &mut errors);
        verify_indirect_calls(file, function, phase, &mut errors);
        verify_returns(file, function, phase, &mut errors);
        verify_borrow_reads(file, module, function, phase, &mut errors);
        verify_field_stores(file, module, function, phase, &mut errors);
        verify_aggregate_access(file, module, function, phase, &mut errors);
        verify_volatile_accesses(file, function, phase, &mut errors);
    }
    errors
}

/// Checks every call that crosses into C.
///
/// Sema already refuses a declaration outside the vocabulary and an argument
/// that would move (`D-065`), but sema is one pass and this is the invariant
/// the backends actually rely on: `extern_arguments` reads a `String` or a
/// `Slice` through a fixed offset and hands the words to the C ABI, so a
/// mismatched or owned argument type here is a wrong call, not a type error.
fn verify_extern_calls(
    file: &str,
    module: &MirModule,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    for (index, block) in function.blocks.iter().enumerate() {
        for (position, instruction) in block.instructions().enumerate() {
            let Instruction::Call {
                callee,
                arg_types,
                result,
                ..
            } = instruction
            else {
                continue;
            };
            let Some(declaration) = crate::lowering::extern_declaration(module, callee) else {
                continue;
            };
            let where_ = format!("block {index} instruction {position} calls extern `{callee}`");
            if arg_types.len() != declaration.params.len() {
                report(format!(
                    "{where_} with {} arguments but it is declared with {}",
                    arg_types.len(),
                    declaration.params.len()
                ));
                continue;
            }
            for (argument, (actual, declared)) in
                arg_types.iter().zip(&declaration.params).enumerate()
            {
                if actual != declared {
                    report(format!(
                        "{where_} passing `{actual:?}` as argument {argument}, declared \
                         `{declared:?}`"
                    ));
                }
                if !crossable_argument(actual)
                    && !crate::ast::descriptor_ffi(
                        &declaration.name,
                        &declaration.symbol,
                        &declaration.params,
                        &declaration.result,
                    )
                {
                    report(format!(
                        "{where_} passing `{actual:?}` as argument {argument}, which the C \
                         boundary cannot express, or which would move an owned value into C"
                    ));
                }
            }
            if result.is_owned_fd()
                && !crate::ast::descriptor_ffi(
                    &declaration.name,
                    &declaration.symbol,
                    &declaration.params,
                    &declaration.result,
                )
            {
                report(format!(
                    "{where_} manufactures a descriptor outside the private ABI contract"
                ));
            }
            if result != &declaration.result {
                report(format!(
                    "{where_} taking `{result:?}` as the result, declared `{:?}`",
                    declaration.result
                ));
            }
        }
    }
}

/// Checks every call to a Slopium function against the function it names.
///
/// A direct call links, so a wrong *symbol* is caught by the linker. A wrong
/// *type* is not: the caller picks integer against SSE argument registers from
/// `Call.arg_types` through `lowering::value_words`, and the callee's prologue
/// picks them from `locals[param].ty`. If the two disagree by a single `F64`
/// the argument is written to `xmm0` and read from `rdi` — it assembles, links,
/// runs, and answers wrongly. The callee's `MirFunction` is in the module this
/// pass already walks, so the agreement is one lookup rather than a convention.
///
/// A callee that is not in the module is skipped: nothing here can check it.
fn verify_direct_calls(
    file: &str,
    module: &MirModule,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    for (index, block) in function.blocks.iter().enumerate() {
        for (position, instruction) in block.instructions().enumerate() {
            let Instruction::Call {
                dst,
                callee,
                arg_types,
                result,
                ..
            } = instruction
            else {
                continue;
            };
            let where_ = format!("block {index} instruction {position} calls `{callee}`");

            // The result the call produces and the slot it lands in are two
            // records of the same type, and both backends trust the slot.
            if let Some(local) = function.locals.get(*dst) {
                if &local.ty != result {
                    report(format!(
                        "{where_} taking `{result:?}` into _{dst}, which holds `{:?}`",
                        local.ty
                    ));
                }
            }

            if crate::lowering::extern_declaration(module, callee).is_some() {
                // Checked against the declaration by `verify_extern_calls`.
                continue;
            }
            let Some(declaration) = module
                .functions
                .iter()
                .find(|candidate| &candidate.name == callee)
            else {
                continue;
            };
            if arg_types.len() != declaration.params.len() {
                report(format!(
                    "{where_} with {} arguments but it takes {}",
                    arg_types.len(),
                    declaration.params.len()
                ));
                continue;
            }
            for (argument, (actual, param)) in arg_types.iter().zip(&declaration.params).enumerate()
            {
                let Some(declared) = declaration.locals.get(*param) else {
                    continue;
                };
                // An exclusive borrow where a shared one is declared is the
                // weakening `D-120` allows, and it is the same word, so the
                // verifier accepts what `sema` accepted.
                if actual != &declared.ty && !actual.weakens_to(&declared.ty) {
                    report(format!(
                        "{where_} passing `{actual:?}` as argument {argument}, which it takes as \
                         `{:?}`",
                        declared.ty
                    ));
                }
            }
            if result != &declaration.return_type {
                report(format!(
                    "{where_} taking `{result:?}` as the result, which it returns as `{:?}`",
                    declaration.return_type
                ));
            }
        }
    }
}

/// Checks that what a function returns is what it says it returns.
///
/// The other half of the direct-call check: agreeing with the caller is worth
/// nothing if the value in `rax` came from a local of a different shape.
fn verify_returns(
    file: &str,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    for (index, block) in function.blocks.iter().enumerate() {
        let Terminator::Return(value) = &block.terminator else {
            continue;
        };
        match value {
            Some(local) => {
                let Some(returned) = function.locals.get(*local) else {
                    // Out of range is already reported by the operand check.
                    continue;
                };
                if returned.ty != function.return_type {
                    report(format!(
                        "block {index} returns _{local}, which holds `{:?}`, from a function \
                         declared `{:?}`",
                        returned.ty, function.return_type
                    ));
                }
            }
            None => {
                if function.return_type != Type::Unit {
                    report(format!(
                        "block {index} returns nothing from a function declared `{:?}`",
                        function.return_type
                    ));
                }
            }
        }
    }
}

/// Checks every call that goes through a function value.
///
/// A direct call is checked by the linker in the end: a wrong symbol does not
/// link. An indirect call has no such backstop — the callee is a machine word,
/// and a mismatched arity or argument type is a wrong call that assembles,
/// links and runs. This is the layer that says so (`D-092`).
fn verify_indirect_calls(
    file: &str,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    for (index, block) in function.blocks.iter().enumerate() {
        for (position, instruction) in block.instructions().enumerate() {
            let Instruction::CallValue {
                callee,
                arg_types,
                result,
                ..
            } = instruction
            else {
                continue;
            };
            let where_ = format!("block {index} instruction {position} calls through _{callee}");
            if function.locals.get(*callee).is_none() {
                // Out of range is already reported by the operand check.
                continue;
            }
            // Since `D-101` the callee local is the code address read out of
            // the block, and the block goes along as the trailing argument.
            // That argument is the only thing left that knows the shape, so it
            // is what the call is checked against.
            let Some(block) = arg_types.last() else {
                report(format!("{where_} without passing the block it came from"));
                continue;
            };
            let Type::Fn {
                params,
                result: declared,
            } = block.strip_ref()
            else {
                report(format!(
                    "{where_} passing `{block:?}` as the block, which is not a function"
                ));
                continue;
            };
            let arg_types = &arg_types[..arg_types.len() - 1];
            if arg_types.len() != params.len() {
                report(format!(
                    "{where_} with {} arguments but its type takes {}",
                    arg_types.len(),
                    params.len()
                ));
                continue;
            }
            for (argument, (actual, declared)) in arg_types.iter().zip(params).enumerate() {
                if actual != declared && !actual.weakens_to(declared) {
                    report(format!(
                        "{where_} passing `{actual:?}` as argument {argument}, which its type \
                         declares `{declared:?}`"
                    ));
                }
            }
            if result != declared.as_ref() {
                report(format!(
                    "{where_} taking `{result:?}` as the result, which its type declares \
                     `{declared:?}`"
                ));
            }
        }
    }
}

/// Checks that a field write agrees with the layout it writes into (`D-120`).
///
/// This is the half of the invariant a verifier handed one module can decide,
/// and it is the half that prevents a miscompile rather than a missed
/// optimisation (`D-114`): a word stored where a pointer belongs is a heap
/// block the drop glue will follow, and nothing downstream would notice. The
/// aggregate a payload slot belongs to has no single layout — the variant
/// decides it and the instruction does not name one — so the enum case checks
/// what it can, which is that the base is an aggregate at all.
fn verify_field_stores(
    file: &str,
    module: &MirModule,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    let type_of = |local: usize| function.locals.get(local).map(|local| &local.ty);
    for (index, block) in function.blocks.iter().enumerate() {
        for (position, instruction) in block.instructions().enumerate() {
            let where_ = format!("block {index} instruction {position}");
            let (base, field, src, enumeration) = match instruction {
                Instruction::FieldStore { base, index, src } => (base, index, src, false),
                Instruction::EnumFieldStore { base, index, src } => (base, index, src, true),
                _ => continue,
            };
            // An out-of-range local is the operand check's complaint, not this
            // one's.
            let (Some(base_ty), Some(src_ty)) = (type_of(*base), type_of(*src)) else {
                continue;
            };
            let aggregate = base_ty.strip_ref();
            if !crate::lowering::is_pointer_like_in(module, aggregate) {
                report(format!(
                    "{where_} writes a field of _{base}, which holds `{aggregate:?}` rather than \
                     an aggregate"
                ));
                continue;
            }
            if enumeration {
                continue;
            }
            let Type::Named(name) = aggregate else {
                continue;
            };
            let Some(layout) = module.structs.iter().find(|item| &item.name == name) else {
                continue;
            };
            let Some((_, field_ty)) = layout.fields.get(*field) else {
                report(format!(
                    "{where_} writes field {field} of `{name}`, which has {} of them",
                    layout.fields.len()
                ));
                continue;
            };
            if field_ty != src_ty {
                report(format!(
                    "{where_} writes `{src_ty:?}` into a field of `{field_ty:?}`"
                ));
            }
        }
    }
}

/// Checks every aggregate index and every `Drop` against the layout the module
/// records.
///
/// These are the operands that become an address without anything having agreed
/// they could. `FieldLoad`, `FieldAddr`, `EnumFieldLoad` and `EnumFieldAddr`
/// each become `index * 8` in both backends with no bound, `StructNew` and
/// `EnumNew` are handed a field list nothing sizes, and `Drop`'s `ty` picks the
/// runtime release helper through `lowering::drop_function` with nothing
/// comparing it to the local it is dropping — so a mismatch there frees a
/// `String` with the list dropper. Nothing but `mir::lower` produces MIR today,
/// which makes all of this a guarded convention; `D-031`'s standard is that the
/// compiler defends its invariants rather than assuming them, and every check
/// here is a lookup in a pass that already holds the layouts.
///
/// What it cannot check is which *variant* an enum value holds: `EnumFieldLoad`
/// carries an index and no tag, because which variant is there is a run-time
/// question that `match` answers. So a payload index is checked against the
/// widest variant — which is the bound that keeps the access inside the block —
/// and a payload type against the set of types some variant has at that index.
/// `EnumNew` is the exception and is checked exactly, because it names its tag.
fn verify_aggregate_access(
    file: &str,
    module: &MirModule,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    let type_of = |local: LocalId| function.locals.get(local).map(|local| &local.ty);
    // The layout a local's own type names, when it names one this module holds.
    // A closure's capture block is deliberately typed `i64` so that a body does
    // not drop what it was handed, and a closure value carries its `Fn` type, so
    // neither says which struct it is and neither is checked here.
    let structure = |local: LocalId| {
        let Type::Named(name) = type_of(local)?.strip_ref() else {
            return None;
        };
        module.structs.iter().find(|item| item.name == *name)
    };
    let enumeration = |local: LocalId| {
        let Type::Named(name) = type_of(local)?.strip_ref() else {
            return None;
        };
        module.enums.iter().find(|item| item.name == *name)
    };

    for (block_index, block) in function.blocks.iter().enumerate() {
        for (position, instruction) in block.instructions().enumerate() {
            let where_ = format!("block {block_index} instruction {position}");
            match instruction {
                Instruction::FieldLoad { dst, base, index }
                | Instruction::FieldAddr { dst, base, index } => {
                    let Some(layout) = structure(*base) else {
                        continue;
                    };
                    let Some((_, field_ty)) = layout.fields.get(*index) else {
                        report(format!(
                            "{where_} reads field {index} of `{}`, which has {} of them",
                            layout.name,
                            layout.fields.len()
                        ));
                        continue;
                    };
                    // Only the load answers with a type of its own; the
                    // address of a field is a pointer, which
                    // `verify_borrow_reads` is the judge of.
                    //
                    // Read through a borrow, a pointer-shaped field comes back
                    // as a borrow of itself — borrowing one copies the word, so
                    // the load *is* the borrow (`D-099`). So the destination
                    // holds the field's type or a borrow of it, and what this
                    // catches is a load that answers with neither.
                    let loaded = matches!(instruction, Instruction::FieldLoad { .. })
                        .then(|| type_of(*dst))
                        .flatten();
                    if let Some(loaded) = loaded {
                        if loaded != field_ty && loaded.strip_ref() != field_ty {
                            report(format!(
                                "{where_} reads field {index} of `{}`, which holds \
                                 `{field_ty:?}`, into a local holding `{loaded:?}`",
                                layout.name
                            ));
                        }
                    }
                }
                Instruction::EnumFieldLoad { base, index, .. }
                | Instruction::EnumFieldAddr { base, index, .. }
                | Instruction::EnumFieldStore { base, index, .. } => {
                    let Some(layout) = enumeration(*base) else {
                        continue;
                    };
                    let widest = layout
                        .variants
                        .iter()
                        .map(|variant| variant.fields.len())
                        .max()
                        .unwrap_or(0);
                    if *index >= widest {
                        report(format!(
                            "{where_} reaches payload {index} of `{}`, whose widest variant has \
                             {widest} of them",
                            layout.name
                        ));
                    }
                }
                Instruction::Call {
                    callee, arg_types, ..
                } if callee == "clone"
                    && crate::lowering::extern_declaration(module, callee).is_none() =>
                {
                    if arg_types.first().is_some_and(|ty| {
                        !crate::lowering::structurally_clonable(module, ty.strip_ref())
                    }) {
                        report(format!("{where_} clones a non-clonable resource"));
                    }
                }
                Instruction::Free { local } if type_of(*local).is_some_and(Type::is_owned_fd) => {
                    report(format!(
                        "{where_} frees a sealed descriptor word as a heap record"
                    ));
                }
                Instruction::StructNew { name, fields, .. } => {
                    if Type::Named(name.clone()).is_owned_fd() {
                        report(format!(
                            "{where_} constructs a sealed descriptor as a heap record"
                        ));
                        continue;
                    }
                    let Some(layout) = module.structs.iter().find(|item| &item.name == name) else {
                        report(format!(
                            "{where_} builds `{name}`, which the module does not hold"
                        ));
                        continue;
                    };
                    if fields.len() != layout.fields.len() {
                        report(format!(
                            "{where_} builds `{name}` from {} fields; it has {}",
                            fields.len(),
                            layout.fields.len()
                        ));
                        continue;
                    }
                    for (field, (field_name, field_ty)) in fields.iter().zip(&layout.fields) {
                        if type_of(*field) != Some(field_ty) {
                            report(format!(
                                "{where_} builds `{name}` with `{:?}` in `{field_name}`, which \
                                 holds `{field_ty:?}`",
                                type_of(*field)
                            ));
                        }
                    }
                }
                Instruction::EnumNew {
                    enum_name,
                    tag,
                    fields,
                    ..
                } => {
                    let Some(layout) = module.enums.iter().find(|item| &item.name == enum_name)
                    else {
                        report(format!(
                            "{where_} builds `{enum_name}`, which the module does not hold"
                        ));
                        continue;
                    };
                    let Some(variant) = layout.variants.iter().find(|item| item.tag == *tag) else {
                        report(format!(
                            "{where_} builds `{enum_name}` with tag {tag}, which names no variant"
                        ));
                        continue;
                    };
                    if fields.len() != variant.fields.len() {
                        report(format!(
                            "{where_} builds `{enum_name}:{}` from {} fields; it has {}",
                            variant.name,
                            fields.len(),
                            variant.fields.len()
                        ));
                        continue;
                    }
                    for (field, (field_name, field_ty)) in fields.iter().zip(&variant.fields) {
                        if type_of(*field) != Some(field_ty) {
                            report(format!(
                                "{where_} builds `{enum_name}:{}` with `{:?}` in `{field_name}`, \
                                 which holds `{field_ty:?}`",
                                variant.name,
                                type_of(*field)
                            ));
                        }
                    }
                }
                // The type is what selects the release helper, so disagreeing
                // with the local releases one shape as another.
                Instruction::Drop { local, ty } if type_of(*local) != Some(ty) => {
                    report(format!(
                        "{where_} drops _{local} as `{ty:?}`, and it holds `{:?}`",
                        type_of(*local)
                    ));
                }
                _ => {}
            }
        }
    }
}

/// Checks every read and every address taken through a borrow.
///
/// The split these three instructions rest on is invisible in the MIR itself: a
/// borrow of a pointer-shaped value is that pointer, and a borrow of anything
/// else is the address of a slot, so `EnumFieldLoad` and `EnumFieldAddr` are the
/// right answer for different field types and each is garbage in the other's
/// place. Getting it wrong reads a pointer as an integer or an integer as a
/// pointer, which is exactly the miscompile `D-100` was written about — and the
/// version of it that shipped was one lowering asking a *generic* type a
/// question only the concrete one can answer.
fn verify_borrow_reads(
    file: &str,
    module: &MirModule,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    let type_of = |local: usize| function.locals.get(local).map(|local| &local.ty);
    for (index, block) in function.blocks.iter().enumerate() {
        for (position, instruction) in block.instructions().enumerate() {
            let where_ = format!("block {index} instruction {position}");
            match instruction {
                Instruction::Load { dst, src } => {
                    // Out-of-range locals are already reported by the operand
                    // check, so a missing type is not this pass's complaint.
                    let (Some(dst_ty), Some(src_ty)) = (type_of(*dst), type_of(*src)) else {
                        continue;
                    };
                    let Type::Ref { inner, .. } = src_ty else {
                        report(format!(
                            "{where_} reads through _{src}, which holds `{src_ty:?}` rather than \
                             a borrow"
                        ));
                        continue;
                    };
                    if crate::lowering::is_pointer_like_in(module, inner) {
                        report(format!(
                            "{where_} reads through a borrow of `{inner:?}`, which is a pointer \
                             already and has nothing behind it to load"
                        ));
                    }
                    if dst_ty != inner.as_ref() {
                        report(format!(
                            "{where_} reads `{inner:?}` into a local of `{dst_ty:?}`"
                        ));
                    }
                }
                Instruction::FieldAddr { dst, .. } | Instruction::EnumFieldAddr { dst, .. } => {
                    let Some(dst_ty) = type_of(*dst) else {
                        continue;
                    };
                    match dst_ty {
                        Type::Ref { inner, .. }
                            if !crate::lowering::is_pointer_like_in(module, inner) => {}
                        Type::Ref { inner, .. } => report(format!(
                            "{where_} takes the address of a `{inner:?}` field, whose borrow is \
                             the word in the slot and not the slot"
                        )),
                        _ => report(format!(
                            "{where_} takes an address into a local of `{dst_ty:?}` rather than a \
                             borrow"
                        )),
                    }
                }
                _ => {}
            }
        }
    }
}

/// Checks that a volatile access agrees with the types around it (`D-067`).
///
/// This is the half of `D-067`'s invariant a single module *can* decide, and
/// it is the half that prevents a miscompile rather than a missed optimization
/// (`D-114`). The width in `ty` is what selects the machine access: an access
/// one size too wide does not fault, it reads or writes the bytes of the
/// neighbouring device register, which is the least debuggable outcome this
/// feature can produce.
///
/// "Never eliminated, never reordered" is not here, and cannot be: those are
/// statements about a module before and after a pass, and this function is
/// handed one module. `opt::check_volatile` is where they live.
fn verify_volatile_accesses(
    file: &str,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    let type_of = |local: usize| function.locals.get(local).map(|local| &local.ty);
    for (index, block) in function.blocks.iter().enumerate() {
        for (position, instruction) in block.instructions().enumerate() {
            let where_ = format!("block {index} instruction {position}");
            let (addr, ty, value, verb) = match instruction {
                Instruction::VolatileLoad { dst, addr, ty } => (addr, ty, dst, "reads"),
                Instruction::VolatileStore { addr, src, ty } => (addr, ty, src, "writes"),
                _ => continue,
            };
            if crate::lowering::access_size(ty).is_none() {
                report(format!(
                    "{where_} {verb} `{ty:?}` through a pointer, which has no machine width"
                ));
                continue;
            }
            // Out-of-range locals are already reported by the operand check, so
            // a missing type is not this pass's complaint.
            let (Some(addr_ty), Some(value_ty)) = (type_of(*addr), type_of(*value)) else {
                continue;
            };
            let Type::Ptr(pointee) = addr_ty else {
                report(format!(
                    "{where_} {verb} through _{addr}, which holds `{addr_ty:?}` rather than a raw \
                     pointer"
                ));
                continue;
            };
            if pointee.as_ref() != ty {
                report(format!(
                    "{where_} {verb} `{ty:?}` through a pointer to `{pointee:?}`"
                ));
            }
            if value_ty != ty {
                report(format!(
                    "{where_} {verb} `{ty:?}` from a local of `{value_ty:?}`"
                ));
            }
        }
    }
}

/// The argument types an extern call may carry: the `D-065` vocabulary as
/// `D-124` widened it, which is every type that is either `Copy` or already a
/// borrow.
///
/// `sema` decides this about a declaration and this decides it about a call, so
/// the two agree by saying the same thing twice about different things: a
/// declaration is source and a call is MIR, and a pass that invented an
/// argument would not be caught by the first.
fn crossable_argument(ty: &Type) -> bool {
    match ty {
        Type::F64 | Type::Bool => true,
        _ if ty.is_integer() => true,
        // A raw pointer is `Copy` and borrows nothing, so it satisfies the
        // rule this vocabulary is stated in (`D-067`).
        Type::Ptr(_) => true,
        Type::Ref { mutable, inner } => match inner.as_ref() {
            Type::String | Type::Slice(_) => !*mutable,
            // What C fills, borrowed exclusively (`D-124`).
            Type::List(_) | Type::Array { .. } => *mutable,
            // A C out-parameter, whose slot is a whole machine word.
            scalar => {
                *mutable && matches!(scalar, Type::I64 | Type::U64 | Type::F64 | Type::Ptr(_))
            }
        },
        // A bare function's address. The block a `Fn` value would be never
        // reaches here: `FnPointer` lowers to the symbol alone.
        Type::Fn { .. } => true,
        _ => false,
    }
}

fn verify_function(
    file: &str,
    function: &MirFunction,
    phase: Option<&str>,
    errors: &mut Vec<Diagnostic>,
) {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut report = |message: String| {
        errors.push(Diagnostic::error(
            codes::INTERNAL,
            file,
            function.span,
            format!(
                "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                 this is a compiler bug",
                function.name
            ),
        ));
    };

    let blocks = function.blocks.len();
    let locals = function.locals.len();

    if blocks == 0 {
        report("the function has no blocks".into());
        return;
    }
    if function.entry >= blocks {
        report(format!(
            "entry block {} is out of range ({blocks} blocks)",
            function.entry
        ));
        return;
    }
    if function.entry != 0 {
        // Code generation emits blocks in index order and falls through into
        // the first one after storing parameters; it never jumps to the entry.
        // A pass that renumbers blocks must keep the entry at index zero.
        report(format!(
            "entry is block {}; code generation requires block 0",
            function.entry
        ));
    }

    // Parameters must be the leading locals, in order, and flagged as such.
    // Code generation relies on this when it stores incoming argument
    // registers into slots.
    for (index, param) in function.params.iter().enumerate() {
        if *param >= locals {
            report(format!(
                "parameter {index} refers to local {param}, out of range ({locals} locals)"
            ));
            continue;
        }
        if *param != index {
            report(format!(
                "parameter {index} is local {param}; parameters must be the leading locals"
            ));
        }
        if !function.locals[*param].is_param {
            report(format!("local {param} is a parameter but is not flagged"));
        }
    }

    for (index, block) in function.blocks.iter().enumerate() {
        for target in successors(&block.terminator) {
            if target >= blocks {
                report(format!(
                    "block {index} branches to block {target}, out of range ({blocks} blocks)"
                ));
            }
        }
        verify_block_operands(index, block, locals, &mut report);
    }

    let cfg = Cfg::new(function);
    verify_definedness(function, &cfg, &mut report);
}

fn verify_block_operands(
    index: usize,
    block: &crate::mir::BasicBlock,
    locals: usize,
    report: &mut impl FnMut(String),
) {
    let mut read = Vec::new();
    for (position, instruction) in block.instructions().enumerate() {
        read.clear();
        uses(instruction, &mut read);
        for local in read.iter().copied().chain(defs(instruction)) {
            if local >= locals {
                report(format!(
                    "block {index} instruction {position} refers to local {local}, \
                     out of range ({locals} locals)"
                ));
            }
        }
        verify_instruction_shape(index, position, instruction, report);
    }
    for local in terminator_uses(&block.terminator) {
        if local >= locals {
            report(format!(
                "block {index} terminator refers to local {local}, \
                 out of range ({locals} locals)"
            ));
        }
    }
}

fn verify_instruction_shape(
    index: usize,
    position: usize,
    instruction: &Instruction,
    report: &mut impl FnMut(String),
) {
    match instruction {
        Instruction::Call {
            callee,
            args,
            arg_types,
            ..
        } => {
            if args.len() != arg_types.len() {
                report(format!(
                    "block {index} instruction {position} calls `{callee}` with {} arguments \
                     but {} argument types",
                    args.len(),
                    arg_types.len()
                ));
            }
        }
        Instruction::CallValue {
            callee,
            args,
            arg_types,
            ..
        } => {
            if args.len() != arg_types.len() {
                report(format!(
                    "block {index} instruction {position} calls through _{callee} with {} \
                     arguments but {} argument types",
                    args.len(),
                    arg_types.len()
                ));
            }
        }
        Instruction::Binary { op, ty, .. } => {
            // `ty` is the operand type, not the result: a comparison produces a
            // bool but still compares two operands. Codegen selects integer or
            // float instructions from it, so a wrong one is a silent
            // miscompile, and since `D-089` a comparison operand is a scalar
            // too. `Equal` and `NotEqual` additionally accept `bool`, which
            // pattern lowering and `(not b)` emit and `<`/`>` never see.
            //
            // The bitwise and shift operations are narrower than the rest: an
            // `f64` has no bits to and together, and lowering one here would
            // reach an integer instruction with a double in the register.
            let numeric = ty.is_integer() || *ty == Type::F64;
            let allowed = match op {
                BinaryOp::Equal | BinaryOp::NotEqual => numeric || *ty == Type::Bool,
                _ if op.bitwise() || op.shifts() || *op == BinaryOp::Rem => ty.is_integer(),
                _ => numeric,
            };
            if !allowed {
                let complaint = if op.compares() {
                    "compares non-scalar"
                } else if op.bitwise() || op.shifts() {
                    "performs a bit operation on non-integer"
                } else {
                    "performs arithmetic on non-numeric"
                };
                report(format!(
                    "block {index} instruction {position} {complaint} type `{ty:?}`"
                ));
            }
        }
        _ => {}
    }
}

/// Checks that every local read has at least one definition that can reach it.
///
/// This is a forward *may*-def dataflow (union across predecessors), not
/// must-def (intersection). The stricter check is deliberately not used: match
/// lowering terminates the trailing comparison block with `Goto(merge)` even
/// when the match is exhaustive, so the CFG contains a path to the merge that
/// never assigns the result temporary. Sema proves that path is dynamically
/// unreachable, but the CFG does not say so, and `boolean-score` in
/// `tests/projects/pass/aggregates-patterns` trips must-def for exactly this
/// reason.
///
/// [`verify_definite_initialization`] implements the strict version. Wiring it
/// in requires terminating that fallthrough block with
/// [`crate::mir::Terminator::Unreachable`], which changes emitted code and so belongs to a
/// later milestone.
fn verify_definedness(function: &MirFunction, cfg: &Cfg, report: &mut impl FnMut(String)) {
    check_initialization(function, cfg, Merge::Any, report);
}

/// The strict counterpart of [`verify_definedness`]: every read must be
/// preceded by a definition on *every* path, not merely some path.
///
/// Not wired into the compiler. Current match lowering violates it — see
/// [`verify_definedness`] — so it exists to be unit-tested against hand-built
/// MIR and to become the default once the match fallthrough is sealed with
/// [`crate::mir::Terminator::Unreachable`].
pub fn verify_definite_initialization(function: &MirFunction) -> Vec<String> {
    let cfg = Cfg::new(function);
    let mut errors = Vec::new();
    check_initialization(function, &cfg, Merge::All, &mut |message| {
        errors.push(message)
    });
    errors
}

/// How predecessor states combine at a join.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Merge {
    /// Union: a local counts as defined if any predecessor defines it.
    Any,
    /// Intersection: a local counts as defined only if all predecessors do.
    All,
}

fn check_initialization(
    function: &MirFunction,
    cfg: &Cfg,
    merge: Merge,
    report: &mut impl FnMut(String),
) {
    let blocks = function.blocks.len();
    let locals = function.locals.len();

    let mut entry_defined: Vec<Option<Vec<bool>>> = vec![None; blocks];
    let mut initial = vec![false; locals];
    for param in &function.params {
        if *param < locals {
            initial[*param] = true;
        }
    }
    entry_defined[function.entry] = Some(initial);

    let order = cfg.reverse_postorder().to_vec();
    // Both directions terminate: `Any` only ever adds members and `All` only
    // ever removes them, and the lattice is finite.
    let mut changed = true;
    while changed {
        changed = false;
        for &block in &order {
            let Some(mut defined) = entry_defined[block].clone() else {
                continue;
            };
            for instruction in function.blocks[block].instructions() {
                if let Some(local) = defs(instruction) {
                    if local < locals {
                        defined[local] = true;
                    }
                }
            }
            for target in successors(&function.blocks[block].terminator) {
                if target >= blocks {
                    continue;
                }
                match &mut entry_defined[target] {
                    Some(existing) => {
                        for (slot, incoming) in existing.iter_mut().zip(defined.iter()) {
                            let updated = match merge {
                                Merge::Any => *slot || *incoming,
                                Merge::All => *slot && *incoming,
                            };
                            if updated != *slot {
                                *slot = updated;
                                changed = true;
                            }
                        }
                    }
                    slot @ None => {
                        *slot = Some(defined.clone());
                        changed = true;
                    }
                }
            }
        }
    }

    let explanation = match merge {
        Merge::Any => "which is never defined",
        Merge::All => "before it is defined on every path",
    };
    let mut read = Vec::new();
    for &block in &order {
        let Some(mut defined) = entry_defined[block].clone() else {
            continue;
        };
        for (position, instruction) in function.blocks[block].instructions().enumerate() {
            read.clear();
            uses(instruction, &mut read);
            for local in read.iter().copied() {
                if local < locals && !defined[local] {
                    report(format!(
                        "block {block} instruction {position} reads local {local} {explanation}"
                    ));
                }
            }
            if let Some(local) = defs(instruction) {
                if local < locals {
                    defined[local] = true;
                }
            }
        }
        for local in terminator_uses(&function.blocks[block].terminator) {
            if local < locals && !defined[local] {
                report(format!(
                    "block {block} terminator reads local {local} {explanation}"
                ));
            }
        }
    }
}

/// Checks the one invariant a pass cannot survive being wrong about.
///
/// [`check`] answers only when [`enabled`], and a release build is exactly
/// where it does not — while the release optimizer indexes `function.blocks`
/// by a terminator's target and renumbers blocks through a table indexed the
/// same way. An out-of-range target there is a panic rather than a wrong
/// answer, and a panic is the one failure mode `D-031` does not allow the
/// compiler, so this much of [`verify_function`] runs in every profile.
///
/// It is deliberately only the block targets. Everything else the verifier
/// says is a claim about types and definedness, and being wrong about one of
/// those produces a bad program rather than a crashed compiler — which is what
/// [`check`] is for.
pub fn check_block_targets(
    file: &str,
    module: &MirModule,
    phase: Option<&str>,
) -> Result<(), Vec<Diagnostic>> {
    let after = phase.map_or(String::new(), |phase| format!(" after {phase}"));
    let mut errors = Vec::new();
    for function in module
        .functions
        .iter()
        .chain(module.tests.iter().map(|test| &test.function))
    {
        let blocks = function.blocks.len();
        let mut report = |message: String| {
            errors.push(Diagnostic::error(
                codes::INTERNAL,
                file,
                function.span,
                format!(
                    "internal compiler error: MIR verification failed{after} in `{}`: {message}; \
                     this is a compiler bug",
                    function.name
                ),
            ));
        };
        if function.entry >= blocks {
            report(format!(
                "entry block {} is out of range ({blocks} blocks)",
                function.entry
            ));
        }
        for (index, block) in function.blocks.iter().enumerate() {
            for target in successors(&block.terminator) {
                if target >= blocks {
                    report(format!(
                        "block {index} branches to block {target}, out of range ({blocks} blocks)"
                    ));
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// The pipeline gate: verifies `module` when [`enabled`], naming the pass that
/// produced it so a failure points at the right stage.
///
/// Returns `Err` with every failure rather than only the first, because one
/// lowering mistake usually shows up as several broken invariants and seeing
/// them together identifies the cause faster.
pub fn check(file: &str, module: &MirModule, phase: &str) -> Result<(), Vec<Diagnostic>> {
    if !enabled() {
        return Ok(());
    }
    let errors = verify_module_after(file, module, Some(phase));
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::{verify_definite_initialization, verify_module};
    use crate::ast::Type;
    use crate::mir::{
        BasicBlock, BinaryOp, Instruction, MirFunction, MirLocal, MirModule, Terminator,
    };
    use crate::{compile_to_mir, CompileOptions};

    fn module_with(function: MirFunction) -> MirModule {
        MirModule {
            functions: vec![function],
            externs: Vec::new(),
            tests: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
        }
    }

    fn probe(blocks: Vec<BasicBlock>, locals: usize) -> MirFunction {
        MirFunction {
            name: "probe".into(),
            emit: true,
            inline_hint: false,
            params: Vec::new(),
            return_type: Type::I64,
            locals: (0..locals)
                .map(|_| MirLocal {
                    ty: Type::I64,
                    name: None,
                    is_param: false,
                })
                .collect(),
            blocks,
            entry: 0,
            span: Default::default(),
        }
    }

    #[test]
    fn real_programs_verify() {
        let source = r#"
            (struct Pair ((left String) (right String)))
            (enum Shape Empty (Sized ((size i64))))
            (fn note ((value i64)) -> unit ())
            (fn helper ((a i64)) -> i64
              (let b (+ a 2))
              (if (< a b) b a))
            (fn measure ((shape Shape)) -> i64
              (match shape
                ((Shape:Sized size) size)
                ((Shape:Empty) 0)))
            (fn main () -> i32
              (let pair (Pair :left "left" :right "right"))
              (let copied (clone pair))
              (let mut total 0)
              (while (< total 3) (set total (+ total 1)))
              (note total)
              (note (helper 3))
              (note (measure (Shape:Sized 7)))
              0)
        "#;
        let mir = compile_to_mir("test.slp", source, &CompileOptions::default()).unwrap();
        assert_eq!(verify_module("test.slp", &mir), Vec::new());
    }

    /// A program with one of every aggregate shape, for the tests below to
    /// corrupt. None of the mistakes they make is expressible in Slopium, which
    /// is the whole reason the verifier is what catches them.
    fn aggregates() -> MirModule {
        let source = r#"
            (struct Holder ((name String) (size i64)))
            (enum Shape Empty (Sized ((size i64))))
            (fn note ((value i64)) -> unit ())
            (fn main () -> i32
              (let holder (Holder :name "held" :size 3))
              (note (. holder size))
              (let shape (Shape:Sized 7))
              (note (match shape ((Shape:Sized size) size) ((Shape:Empty) 0)))
              0)
        "#;
        compile_to_mir("test.slp", source, &CompileOptions::default()).unwrap()
    }

    /// Walks every instruction of every function, so a test can corrupt the
    /// first one of a shape without knowing which block it landed in.
    fn corrupt(module: &mut MirModule, mut edit: impl FnMut(&mut Instruction) -> bool) {
        for function in &mut module.functions {
            for block in &mut function.blocks {
                for statement in &mut block.statements {
                    if edit(&mut statement.instruction) {
                        return;
                    }
                }
            }
        }
        panic!("no instruction of that shape to corrupt");
    }

    fn complaint(module: &MirModule, wanted: &str) {
        let errors = verify_module("test.slp", module);
        assert!(
            errors.iter().any(|error| error.message.contains(wanted)),
            "expected a complaint containing {wanted:?}, got {errors:?}"
        );
    }

    #[test]
    fn a_field_index_past_the_end_of_its_struct_is_reported() {
        let mut mir = aggregates();
        assert_eq!(verify_module("test.slp", &mir), Vec::new());
        corrupt(&mut mir, |instruction| match instruction {
            Instruction::FieldLoad { index, .. } => {
                *index = 9;
                true
            }
            _ => false,
        });
        complaint(&mir, "which has 2 of them");
    }

    #[test]
    fn an_enum_payload_past_the_widest_variant_is_reported() {
        let mut mir = aggregates();
        corrupt(&mut mir, |instruction| match instruction {
            Instruction::EnumFieldLoad { index, .. } => {
                *index = 4;
                true
            }
            _ => false,
        });
        complaint(&mir, "whose widest variant has 1 of them");
    }

    #[test]
    fn building_a_struct_from_the_wrong_fields_is_reported() {
        let mut mir = aggregates();
        corrupt(&mut mir, |instruction| match instruction {
            Instruction::StructNew { fields, .. } => {
                fields.pop();
                true
            }
            _ => false,
        });
        complaint(&mir, "fields; it has 2");
    }

    #[test]
    fn building_an_enum_with_a_tag_that_names_no_variant_is_reported() {
        let mut mir = aggregates();
        corrupt(&mut mir, |instruction| match instruction {
            Instruction::EnumNew { tag, .. } => {
                *tag = 7;
                true
            }
            _ => false,
        });
        complaint(&mir, "tag 7, which names no variant");
    }

    #[test]
    fn dropping_a_local_as_the_wrong_type_is_reported() {
        // The one that costs memory rather than a wrong answer: `ty` is what
        // picks the release helper, so a `String` dropped as a `List` is freed
        // by the wrong one.
        let mut mir = aggregates();
        corrupt(&mut mir, |instruction| match instruction {
            Instruction::Drop { ty, .. } => {
                *ty = if *ty == Type::String {
                    Type::List(Box::new(Type::I64))
                } else {
                    Type::String
                };
                true
            }
            _ => false,
        });
        complaint(&mir, "and it holds");
    }

    #[test]
    fn an_extern_call_must_agree_with_its_declaration() {
        let source = r#"
            (extern "hal_add" (hal-add (a i64) (b i64)) -> i64)
            (fn note ((value i64)) -> unit ())
            (fn main () -> i32 (note (hal-add 20 22)) 0)
        "#;
        let mut mir = compile_to_mir("test.slp", source, &CompileOptions::default()).unwrap();
        assert_eq!(verify_module("test.slp", &mir), Vec::new());

        // An owned `String` is outside the vocabulary and would move into C,
        // which is exactly what the backends must never be handed (`D-065`).
        mir.externs[0].params[1] = Type::String;
        let errors = verify_module("test.slp", &mir);
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("declared")),
            "a mismatched extern argument must be reported: {errors:?}"
        );
    }

    /// No source program can express this: `mir::lower` reads both sides of a
    /// call from the same typed tree. It is checked at the MIR level because
    /// the disagreement it catches is silent — an `F64` argument written to
    /// `xmm0` and read from `rdi` assembles, links and runs.
    #[test]
    fn a_call_must_agree_with_the_function_it_names() {
        let source = r#"
            (fn helper ((a i64)) -> i64 a)
            (fn main () -> i32 (helper 20) 0)
        "#;
        let mut mir = compile_to_mir("test.slp", source, &CompileOptions::default()).unwrap();
        assert_eq!(verify_module("test.slp", &mir), Vec::new());

        for function in &mut mir.functions {
            for block in &mut function.blocks {
                for statement in &mut block.statements {
                    if let Instruction::Call {
                        callee, arg_types, ..
                    } = &mut statement.instruction
                    {
                        if callee == "helper" {
                            arg_types[0] = Type::F64;
                        }
                    }
                }
            }
        }
        let errors = verify_module("test.slp", &mir);
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("as argument 0, which it takes as")),
            "a mismatched call argument must be reported: {errors:?}"
        );
    }

    #[test]
    fn a_return_must_agree_with_the_signature() {
        let mut function = probe(
            vec![BasicBlock::synthetic(
                vec![Instruction::ConstBool {
                    dst: 0,
                    value: true,
                }],
                Terminator::Return(Some(0)),
            )],
            1,
        );
        function.locals[0].ty = Type::Bool;
        let errors = verify_module("test.slp", &module_with(function));
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("from a function declared")),
            "{errors:?}"
        );
    }

    /// The verifier's real risk is a false positive on valid code, so check it
    /// against every shipped fixture rather than only hand-written snippets.
    /// This is what caught a must-init check rejecting `boolean-score`.
    #[test]
    fn the_shipped_fixture_corpus_verifies() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects");
        let Ok(categories) = std::fs::read_dir(&root) else {
            // Absent from packaged source snapshots; nothing to check there.
            return;
        };
        let mut checked = 0;
        let mut failures = Vec::new();
        for category in categories.flatten() {
            let Ok(projects) = std::fs::read_dir(category.path()) else {
                continue;
            };
            for project in projects.flatten() {
                let entry = project.path().join("src/main.slp");
                let Ok(source) = std::fs::read_to_string(&entry) else {
                    continue;
                };
                let name = entry.display().to_string();
                for optimize in [false, true] {
                    let options = CompileOptions {
                        optimize,
                        ..CompileOptions::default()
                    };
                    // Fixtures that need dependencies or are meant to fail
                    // simply do not lower here; skip them.
                    let Ok(mir) = compile_to_mir(&name, &source, &options) else {
                        continue;
                    };
                    checked += 1;
                    for error in verify_module(&name, &mir) {
                        failures.push(format!("{name} (optimize={optimize}): {}", error.message));
                    }
                }
            }
        }
        assert!(checked > 0, "no fixture lowered; the corpus path is wrong");
        assert!(
            failures.is_empty(),
            "the verifier rejected shipped fixtures:\n{}",
            failures.join("\n")
        );
    }

    #[test]
    fn optimized_programs_verify() {
        let source = "(fn main () -> i32 (+ 20 22))";
        let mir = compile_to_mir(
            "test.slp",
            source,
            &CompileOptions {
                optimize: true,
                ..CompileOptions::default()
            },
        )
        .unwrap();
        assert_eq!(verify_module("test.slp", &mir), Vec::new());
    }

    #[test]
    fn rejects_a_successor_out_of_range() {
        let mir = module_with(probe(
            vec![BasicBlock::synthetic(Vec::new(), Terminator::Goto(7))],
            1,
        ));
        let errors = verify_module("test.slp", &mir);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, "SL0700");
        assert!(
            errors[0].message.contains("out of range"),
            "{:?}",
            errors[0]
        );
    }

    #[test]
    fn rejects_a_local_out_of_range() {
        let mir = module_with(probe(
            vec![BasicBlock::synthetic(
                vec![Instruction::Assign { dst: 0, src: 9 }],
                Terminator::Return(None),
            )],
            1,
        ));
        let errors = verify_module("test.slp", &mir);
        assert!(
            errors.iter().any(|error| error.message.contains("local 9")),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_a_read_before_definition() {
        let mir = module_with(probe(
            vec![BasicBlock::synthetic(
                vec![Instruction::Assign { dst: 0, src: 1 }],
                Terminator::Return(Some(0)),
            )],
            2,
        ));
        let errors = verify_module("test.slp", &mir);
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("never defined")),
            "{errors:?}"
        );
    }

    /// bb0 branches; only the then-branch defines _1, but the merge returns it.
    fn defined_on_one_branch_only() -> MirFunction {
        probe(
            vec![
                BasicBlock::synthetic(
                    vec![Instruction::ConstBool {
                        dst: 0,
                        value: true,
                    }],
                    Terminator::Branch {
                        condition: 0,
                        then_block: 1,
                        else_block: 2,
                    },
                ),
                BasicBlock::synthetic(
                    vec![Instruction::ConstInt { dst: 1, value: 1 }],
                    Terminator::Goto(3),
                ),
                BasicBlock::synthetic(Vec::new(), Terminator::Goto(3)),
                BasicBlock::synthetic(Vec::new(), Terminator::Return(Some(1))),
            ],
            2,
        )
    }

    #[test]
    fn a_local_defined_on_one_branch_passes_may_init() {
        // The compiler's own match lowering produces exactly this shape, so the
        // wired-in check must accept it. See `verify_definedness`.
        let errors = verify_module("test.slp", &module_with(defined_on_one_branch_only()));
        assert_eq!(errors, Vec::new());
    }

    #[test]
    fn a_local_defined_on_one_branch_fails_definite_initialization() {
        let errors = verify_definite_initialization(&defined_on_one_branch_only());
        assert!(
            errors
                .iter()
                .any(|error| error.contains("before it is defined on every path")),
            "the strict check must still catch it: {errors:?}"
        );
    }

    #[test]
    fn real_match_lowering_fails_definite_initialization_today() {
        // Documents why `verify_definite_initialization` is not wired in: an
        // exhaustive `match` leaves a CFG path to the merge that never assigns
        // the result. Sema proves it dynamically unreachable; the CFG does not.
        // When match lowering seals that block, this test should start failing
        // and the strict check can become the default.
        let source = r#"
            (fn boolean-score ((value bool)) -> i64
              (match value
                (true 1)
                (false 0)))
            (fn main () -> i32 0)
        "#;
        let mir = compile_to_mir("test.slp", source, &CompileOptions::default()).unwrap();
        let scored = mir
            .functions
            .iter()
            .find(|function| function.name.contains("boolean-score"))
            .expect("the function was lowered");
        assert!(
            !verify_definite_initialization(scored).is_empty(),
            "if this passes, seal the match fallthrough and wire the strict check in"
        );
        assert_eq!(
            verify_module("test.slp", &mir),
            Vec::new(),
            "the wired-in may-init check must still accept it"
        );
    }

    #[test]
    fn rejects_a_call_arity_mismatch() {
        let mir = module_with(probe(
            vec![BasicBlock::synthetic(
                vec![
                    Instruction::ConstInt { dst: 0, value: 1 },
                    Instruction::Call {
                        dst: 1,
                        callee: "helper".into(),
                        args: vec![0],
                        arg_types: vec![Type::I64, Type::I64],
                        result: Type::I64,
                    },
                ],
                Terminator::Return(Some(1)),
            )],
            2,
        ));
        let errors = verify_module("test.slp", &mir);
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("argument types")),
            "{errors:?}"
        );
    }

    #[test]
    fn rejects_a_mismatched_parameter_list() {
        let mut function = probe(
            vec![BasicBlock::synthetic(Vec::new(), Terminator::Return(None))],
            2,
        );
        function.params = vec![1];
        let errors = verify_module("test.slp", &module_with(function));
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("leading locals")),
            "{errors:?}"
        );
    }

    #[test]
    fn accepts_arithmetic_and_rejects_it_on_a_non_numeric_type() {
        let good = module_with(probe(
            vec![BasicBlock::synthetic(
                vec![
                    Instruction::ConstInt { dst: 0, value: 1 },
                    Instruction::Binary {
                        dst: 1,
                        op: BinaryOp::Add,
                        lhs: 0,
                        rhs: 0,
                        ty: Type::I64,
                    },
                ],
                Terminator::Return(Some(1)),
            )],
            2,
        ));
        assert_eq!(verify_module("test.slp", &good), Vec::new());

        let bad = module_with(probe(
            vec![BasicBlock::synthetic(
                vec![
                    Instruction::StringNew {
                        dst: 0,
                        value: "x".into(),
                    },
                    Instruction::Binary {
                        dst: 1,
                        op: BinaryOp::Add,
                        lhs: 0,
                        rhs: 0,
                        ty: Type::String,
                    },
                ],
                Terminator::Return(Some(1)),
            )],
            2,
        ));
        assert!(verify_module("test.slp", &bad)
            .iter()
            .any(|error| error.message.contains("non-numeric")),);
    }

    /// A function holding one volatile access, with every type stated
    /// separately so that a test can disagree with exactly one of them.
    fn volatile_probe(pointee: Type, access: Type, value: Type) -> MirFunction {
        let mut function = probe(
            vec![BasicBlock::synthetic(
                vec![
                    Instruction::ConstInt { dst: 0, value: 0 },
                    Instruction::VolatileLoad {
                        dst: 1,
                        addr: 0,
                        ty: access,
                    },
                ],
                Terminator::Return(None),
            )],
            2,
        );
        // `probe` returns an `i64` and this one returns nothing, which the
        // return check would otherwise report on its own.
        function.return_type = Type::Unit;
        function.locals[0].ty = Type::Ptr(Box::new(pointee));
        function.locals[1].ty = value;
        function
    }

    /// The check that stops a device register's neighbour from being read:
    /// the width in the instruction has to be the width the pointer points at.
    #[test]
    fn a_volatile_access_must_agree_with_what_the_pointer_points_at() {
        let good = module_with(volatile_probe(Type::U16, Type::U16, Type::U16));
        assert!(
            verify_module("test.slp", &good).is_empty(),
            "{:?}",
            verify_module("test.slp", &good)
        );

        let wrong_width = module_with(volatile_probe(Type::U8, Type::U16, Type::U16));
        assert!(
            verify_module("test.slp", &wrong_width)
                .iter()
                .any(|error| error.message.contains("through a pointer to")),
            "a `u16` access through a `(Ptr u8)` was accepted"
        );

        let wrong_destination = module_with(volatile_probe(Type::U16, Type::U16, Type::I64));
        assert!(
            verify_module("test.slp", &wrong_destination)
                .iter()
                .any(|error| error.message.contains("from a local of")),
            "a `u16` read into an `i64` local was accepted"
        );
    }

    #[test]
    fn a_volatile_access_must_carry_a_type_with_a_machine_width() {
        let mir = module_with(volatile_probe(Type::U8, Type::String, Type::String));
        assert!(
            verify_module("test.slp", &mir)
                .iter()
                .any(|error| error.message.contains("no machine width")),
            "a `String` volatile access was accepted"
        );
    }

    #[test]
    fn a_volatile_access_must_go_through_a_raw_pointer() {
        let mut function = volatile_probe(Type::U8, Type::U8, Type::U8);
        // The address is an ordinary integer rather than a pointer, which is
        // what a lowering bug would produce.
        function.locals[0].ty = Type::I64;
        let mir = module_with(function);
        assert!(
            verify_module("test.slp", &mir)
                .iter()
                .any(|error| error.message.contains("rather than a raw pointer")),
            "a volatile access through an `i64` was accepted"
        );
    }

    /// The borrow checks classify a fieldless enum as the scalar word it is,
    /// while an enum carrying a payload, a struct and a string stay strictly
    /// pointer-like (`D-140`). Neither side may be relaxed to make the other
    /// pass.
    #[test]
    fn borrow_checks_treat_fieldless_enums_as_scalars_and_the_rest_as_pointers() {
        use crate::mir::{MirEnum, MirStruct, MirVariant};

        let form = Type::Named("Form".into());
        let shape = Type::Named("Shape".into());
        let target = Type::Named("Target".into());
        let borrow = |inner: Type| Type::Ref {
            mutable: false,
            inner: Box::new(inner),
        };
        let module_for = |locals: Vec<Type>, instruction: Instruction| {
            let locals = locals
                .into_iter()
                .map(|ty| MirLocal {
                    ty,
                    name: None,
                    is_param: false,
                })
                .collect::<Vec<_>>();
            let mut instructions = locals
                .iter()
                .enumerate()
                .map(|(dst, _)| Instruction::ConstInt { dst, value: 0 })
                .collect::<Vec<_>>();
            instructions.push(instruction);
            MirModule {
                functions: vec![MirFunction {
                    name: "probe".into(),
                    emit: true,
                    inline_hint: false,
                    params: Vec::new(),
                    return_type: Type::Unit,
                    locals,
                    blocks: vec![BasicBlock::synthetic(
                        instructions,
                        Terminator::Return(None),
                    )],
                    entry: 0,
                    span: Default::default(),
                }],
                externs: Vec::new(),
                tests: Vec::new(),
                structs: vec![MirStruct {
                    name: "Target".into(),
                    fields: vec![("form".into(), form.clone())],
                    emit: true,
                }],
                enums: vec![
                    MirEnum {
                        name: "Form".into(),
                        variants: vec![
                            MirVariant {
                                name: "A".into(),
                                tag: 0,
                                fields: Vec::new(),
                            },
                            MirVariant {
                                name: "B".into(),
                                tag: 1,
                                fields: Vec::new(),
                            },
                        ],
                        emit: true,
                        fieldless: true,
                    },
                    MirEnum {
                        name: "Shape".into(),
                        variants: vec![
                            MirVariant {
                                name: "Empty".into(),
                                tag: 0,
                                fields: Vec::new(),
                            },
                            MirVariant {
                                name: "Sized".into(),
                                tag: 1,
                                fields: vec![("size".into(), Type::I64)],
                            },
                        ],
                        emit: true,
                        fieldless: false,
                    },
                ],
            }
        };

        let good = module_for(
            vec![borrow(form.clone()), form.clone()],
            Instruction::Load { dst: 1, src: 0 },
        );
        assert_eq!(verify_module("test.slp", &good), Vec::new());

        let bad = module_for(
            vec![borrow(shape.clone()), shape.clone()],
            Instruction::Load { dst: 1, src: 0 },
        );
        assert!(
            verify_module("test.slp", &bad)
                .iter()
                .any(|error| error.message.contains("reads through a borrow")),
            "a load through a payload enum borrow was accepted"
        );

        for instruction in [
            Instruction::FieldAddr {
                dst: 1,
                base: 0,
                index: 0,
            },
            Instruction::EnumFieldAddr {
                dst: 1,
                base: 0,
                index: 0,
            },
        ] {
            let good = module_for(vec![Type::I64, borrow(form.clone())], instruction.clone());
            assert_eq!(verify_module("test.slp", &good), Vec::new());
            let bad = module_for(vec![Type::I64, borrow(shape.clone())], instruction);
            assert!(
                verify_module("test.slp", &bad)
                    .iter()
                    .any(|error| error.message.contains("takes the address")),
                "an address through a payload enum borrow was accepted"
            );
        }

        let bad = module_for(
            vec![borrow(form.clone()), form.clone()],
            Instruction::FieldStore {
                base: 0,
                index: 0,
                src: 1,
            },
        );
        assert!(
            verify_module("test.slp", &bad)
                .iter()
                .any(|error| error.message.contains("rather than an aggregate")),
            "a field write into a fieldless enum was accepted"
        );
        let good = module_for(
            vec![borrow(target), form.clone()],
            Instruction::FieldStore {
                base: 0,
                index: 0,
                src: 1,
            },
        );
        assert_eq!(verify_module("test.slp", &good), Vec::new());
        let good = module_for(
            vec![borrow(shape), form.clone()],
            Instruction::EnumFieldStore {
                base: 0,
                index: 0,
                src: 1,
            },
        );
        assert_eq!(verify_module("test.slp", &good), Vec::new());
    }
}
