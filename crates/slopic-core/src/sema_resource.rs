//! The descriptor exception belongs to canonical SDK declarations, not C names.
use super::*;
use crate::ast::{ExternDecl, OWNED_FD_TYPE};

pub(super) fn trusted_extern(program: &Program, declaration: &ExternDecl) -> bool {
    if !program
        .packages
        .get(&declaration.name)
        .is_some_and(|package| package == "std")
    {
        return false;
    }
    crate::ast::descriptor_ffi(
        &declaration.name,
        &declaration.symbol,
        &declaration
            .params
            .iter()
            .map(|param| param.ty.clone())
            .collect::<Vec<_>>(),
        &declaration.return_type,
    )
}

impl Analyzer<'_> {
    pub(super) fn validate_resource_protocol(&mut self, program: &Program) {
        for declaration in &program.enums {
            if declaration.name == OWNED_FD_TYPE {
                self.error_with_code(codes::STANDARD_LIBRARY, declaration.span,
                    "the sealed `std:io:OwnedFd` declaration must be an empty nongeneric struct in the std package");
            }
        }
        let Some(declaration) = program
            .structs
            .iter()
            .find(|item| item.name == OWNED_FD_TYPE)
        else {
            return;
        };
        let owned_by_std = program
            .packages
            .get(OWNED_FD_TYPE)
            .is_some_and(|package| package == "std");
        let hooks_valid = ["std:io:adopt-fd", "std:io:borrow-fd", "std:io:close-fd"]
            .iter()
            .all(|name| {
                program
                    .externs
                    .iter()
                    .any(|hook| hook.name == *name && trusted_extern(program, hook))
            });
        if !owned_by_std
            || !declaration.fields.is_empty()
            || !declaration.type_params.is_empty()
            || !hooks_valid
        {
            self.error_with_code(codes::STANDARD_LIBRARY, declaration.span,
                "sealed `std:io:OwnedFd` requires an empty nongeneric std declaration and all three canonical private descriptor hooks");
        }
    }
}
