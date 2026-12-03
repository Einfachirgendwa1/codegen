//! Defines functions to generate Expressions that do standard LLVM operations such as addition and multiplication.
//! This does not link any library or generate any modules.

use crate::{Expression, ExpressionContext, Statement};
use inkwell::IntPredicate;
use inkwell::values::{BasicValueEnum, IntValue};

impl Expression {
    fn expect_int<'ctx>(&self, ctx: &ExpressionContext<'ctx, '_>) -> Option<IntValue<'ctx>> {
        self.evaluate(ctx).map(|basic| basic.into_int_value())
    }

    pub fn then(&mut self, then: Statement) {}

    pub fn int_add(self, other: Expression) -> Expression {
        Expression::Raw(Box::new(move |ctx: &ExpressionContext| {
            int_add(ctx, &self, &other)
        }))
    }

    pub fn int_sub(self, other: Expression) -> Expression {
        Expression::Raw(Box::new(move |ctx: &ExpressionContext| {
            int_sub(ctx, &self, &other)
        }))
    }

    pub fn signed_less_than(self, other: Expression) -> Expression {
        Expression::Raw(Box::new(move |ctx: &ExpressionContext| {
            comp(ctx, IntPredicate::SLT, &self, &other)
        }))
    }

    pub fn signed_greater_than(self, other: Expression) -> Expression {
        Expression::Raw(Box::new(move |ctx: &ExpressionContext| {
            comp(ctx, IntPredicate::SGT, &self, &other)
        }))
    }

    pub fn equal_to(self, other: Expression) -> Expression {
        Expression::Raw(Box::new(move |ctx: &ExpressionContext| {
            comp(ctx, IntPredicate::EQ, &self, &other)
        }))
    }

    pub fn offset_pointer(self, ty: String, amount: Expression) -> Expression {
        Expression::Raw(Box::new(move |ctx: &ExpressionContext| {
            offset_pointer(ctx, &self, &ty, &amount)
        }))
    }
}

fn int_add<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    a: &Expression,
    b: &Expression,
) -> Option<BasicValueEnum<'ctx>> {
    Some(
        ctx.builder
            .build_int_add(a.expect_int(ctx)?, b.expect_int(ctx)?, "add")
            .unwrap()
            .into(),
    )
}

fn int_sub<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    a: &Expression,
    b: &Expression,
) -> Option<BasicValueEnum<'ctx>> {
    Some(
        ctx.builder
            .build_int_sub(a.expect_int(ctx)?, b.expect_int(ctx)?, "sub")
            .unwrap()
            .into(),
    )
}

fn comp<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    op: IntPredicate,
    a: &Expression,
    b: &Expression,
) -> Option<BasicValueEnum<'ctx>> {
    Some(
        ctx.builder
            .build_int_compare(op, a.expect_int(ctx)?, b.expect_int(ctx)?, "comparison")
            .unwrap()
            .into(),
    )
}

fn offset_pointer<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    expr: &Expression,
    ty: &str,
    amount: &Expression,
) -> Option<BasicValueEnum<'ctx>> {
    unsafe {
        let _type = ctx.type_map[ty];
        Some(
            ctx.builder
                .build_gep(
                    _type,
                    expr.evaluate(ctx).unwrap().into_pointer_value(),
                    &[amount.expect_int(ctx)?],
                    "gep",
                )
                .unwrap()
                .into(),
        )
    }
}
