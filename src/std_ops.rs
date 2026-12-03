//! Defines functions to generate Expressions that do standard LLVM operations such as addition and multiplication.
//! This does not link any library or generate any modules.

use crate::{Expression, ExpressionContext, LazyExpression};
use inkwell::IntPredicate;
use inkwell::values::{BasicValue, BasicValueEnum, IntValue};

fn expect_int<'ctx>(
    eval: &mut LazyExpression<'ctx>,
    ctx: &ExpressionContext<'ctx, '_>,
) -> Option<IntValue<'ctx>> {
    eval.evaluate(ctx).map(|basic| basic.into_int_value())
}

impl<'ctx> LazyExpression<'ctx> {
    fn raw(
        mut self,
        mut f: impl FnMut(&mut Self, &ExpressionContext<'ctx, '_>) -> Option<BasicValueEnum<'ctx>>
        + 'ctx,
    ) -> Self {
        Expression::Raw(Box::new(move |ctx| f(&mut self, ctx))).into()
    }

    pub fn boxed(self) -> Box<Self> {
        Box::new(self)
    }

    pub fn int_add(self, mut other: Self) -> Self {
        self.raw(move |this, ctx| int_add(ctx, this, &mut other))
    }

    pub fn int_sub(self, mut other: Self) -> Self {
        self.raw(move |this, ctx| int_sub(ctx, this, &mut other))
    }

    pub fn comp(self, op: IntPredicate, mut other: Self) -> Self {
        self.raw(move |this, ctx| comp(ctx, op, this, &mut other))
    }

    pub fn offset_pointer(self, ty: String, mut other: Self) -> Self {
        self.raw(move |this, ctx| offset_pointer(ctx, this, &ty, &mut other))
    }

    pub fn ret(mut self) -> LazyExpression<'ctx> {
        Expression::Raw(Box::new(move |ctx| {
            ctx.builder
                .build_return(Some(&self.evaluate(ctx)?))
                .unwrap();

            None
        }))
        .into()
    }
}

fn int_add<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    a: &mut LazyExpression<'ctx>,
    b: &mut LazyExpression<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    Some(
        ctx.builder
            .build_int_add(expect_int(a, ctx)?, expect_int(b, ctx)?, "add")
            .unwrap()
            .into(),
    )
}

fn int_sub<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    a: &'_ mut LazyExpression<'ctx>,
    b: &'_ mut LazyExpression<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    Some(
        ctx.builder
            .build_int_sub(expect_int(a, ctx)?, expect_int(b, ctx)?, "sub")
            .unwrap()
            .into(),
    )
}

fn comp<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    op: IntPredicate,
    a: &mut LazyExpression<'ctx>,
    b: &mut LazyExpression<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    Some(
        ctx.builder
            .build_int_compare(op, expect_int(a, ctx)?, expect_int(b, ctx)?, "comparison")
            .unwrap()
            .into(),
    )
}

fn offset_pointer<'ctx>(
    ctx: &ExpressionContext<'ctx, '_>,
    expr: &mut LazyExpression<'ctx>,
    ty: &str,
    amount: &mut LazyExpression<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    unsafe {
        let _type = ctx.type_map[ty];
        Some(
            ctx.builder
                .build_gep(
                    _type,
                    expr.evaluate(ctx).unwrap().into_pointer_value(),
                    &[expect_int(amount, ctx)?],
                    "gep",
                )
                .unwrap()
                .into(),
        )
    }
}

pub fn imm<'ctx>(value: u64) -> LazyExpression<'ctx> {
    Expression::Raw(Box::new(move |ctx| {
        Some(ctx.context.i64_type().const_int(value, false).into())
    }))
    .into()
}

pub fn call(function: String, mut args: Vec<Box<LazyExpression>>) -> LazyExpression {
    let expr: LazyExpression = Expression::Raw(Box::new(move |ctx| {
        let mut basic_args = Vec::new();

        for arg in &mut args {
            basic_args.push(arg.evaluate(ctx)?.into());
        }

        let callee = ctx.function_tracker[&function];

        Some(
            ctx.builder
                .build_call(callee, basic_args.as_slice(), "call")
                .unwrap()
                .try_as_basic_value()
                .unwrap_basic(),
        )
    }))
    .into();

    expr.into()
}

pub fn global<'ctx>(global_name: impl AsRef<str> + 'static) -> LazyExpression<'ctx> {
    let expr: LazyExpression = Expression::Raw(Box::new(move |ctx| {
        ctx.module
            .get_global(global_name.as_ref())
            .unwrap()
            .as_pointer_value()
            .as_basic_value_enum()
            .into()
    }))
    .into();

    expr.into()
}

pub fn block(mut body: Vec<Box<LazyExpression>>) -> LazyExpression {
    let last = body.remove(body.len() - 1);
    Expression::Block(body, last).into()
}

pub fn param<'ctx>(n: u32) -> LazyExpression<'ctx> {
    Expression::Raw(Box::new(move |ctx| {
        ctx.func
            .expect("Parameters may only be used in function bodys")
            .get_nth_param(n)
            .expect("Frontend only generates valid parameter indices")
            .as_basic_value_enum()
            .into()
    }))
    .into()
}
