//! TODO: This file should be agnostic to any predefined types/functions.
//! TODO: They should really be injected somewhere else.

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine, TargetTriple,
};
use inkwell::types::{BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValue, BasicValueEnum, FunctionValue, IntValue, PointerValue,
};
use inkwell::{AddressSpace, IntPredicate, OptimizationLevel};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::rc::Rc;

#[derive(Debug)]
pub enum IntExpression {
    Imm { value: u64, sign_extend: bool },
    Param(u32),
    Call(FunctionCall),
    Add(Rc<IntExpression>, Rc<IntExpression>),
    Sub(Rc<IntExpression>, Rc<IntExpression>),
    Mul(Rc<IntExpression>, Rc<IntExpression>),
    Div(Rc<IntExpression>, Rc<IntExpression>),
    Rem(Rc<IntExpression>, Rc<IntExpression>),
    Block(Vec<Statement>, Rc<IntExpression>),
}

#[derive(Debug)]
pub enum PointerExpression {
    Global(String),
}

#[derive(Debug)]
pub enum Expression {
    Unreachable,
    Int(IntExpression),
    Pointer(PointerExpression),
}

#[derive(Debug)]
pub enum Statement {
    Standalone(Expression),
    Return(Expression),
    Block(Vec<Statement>),
    While {
        condition: IntExpression,
        body: Vec<Statement>,
        finally: Vec<Statement>,
    },
    If {
        condition: IntExpression,
        then_br: Vec<Statement>,
        else_br: Vec<Statement>,
        finally: Vec<Statement>,
    },
}

struct ExpressionContext<'a, 'b> {
    context: &'a Context,
    module: &'b Module<'a>,
    builder: &'b Builder<'a>,
    func: Option<FunctionValue<'a>>,
    function_tracker: &'b HashMap<String, FunctionValue<'a>>,
}

impl Expression {
    fn evaluate<'a>(&self, ctx: &ExpressionContext<'a, '_>) -> Option<BasicValueEnum<'a>> {
        match self {
            Expression::Int(expr) => expr.evaluate(ctx).map(BasicValueEnum::from),
            Expression::Pointer(expr) => expr.evaluate(ctx).map(BasicValueEnum::from),

            Expression::Unreachable => {
                ctx.builder.build_unreachable().unwrap();
                None
            }
        }
    }
}

#[derive(Debug)]
pub struct FunctionCall {
    func_name: String,
    params: Vec<Rc<Expression>>,
}

impl IntExpression {
    fn evaluate<'a>(&self, ctx: &ExpressionContext<'a, '_>) -> Option<IntValue<'a>> {
        match self {
            IntExpression::Imm { value, sign_extend } => {
                Some(ctx.context.i64_type().const_int(*value, *sign_extend))
            }

            IntExpression::Param(i) => Some(
                ctx.func
                    .expect("Parameters may only be used in function bodys")
                    .get_nth_param(*i)
                    .expect("Frontend only generates valid parameter indices")
                    .as_basic_value_enum()
                    .into_int_value(),
            ),

            IntExpression::Call(call) => {
                let params: Vec<_> = call
                    .params
                    .iter()
                    .filter_map(|param| param.evaluate(ctx).map(BasicMetadataValueEnum::from))
                    .collect();

                Some(
                    ctx.builder
                        .build_call(ctx.function_tracker[&call.func_name], &params, "call")
                        .expect("Call to function doesn't fail")
                        .try_as_basic_value()
                        .expect_basic("Integer function returns integer")
                        .into_int_value(),
                )
            }

            IntExpression::Add(lhs, rhs) => {
                let lhs = lhs.evaluate(ctx)?;
                let rhs = rhs.evaluate(ctx)?;
                Some(ctx.builder.build_int_add(lhs, rhs, "add").unwrap())
            }

            IntExpression::Sub(lhs, rhs) => {
                let lhs = lhs.evaluate(ctx)?;
                let rhs = rhs.evaluate(ctx)?;
                Some(ctx.builder.build_int_sub(lhs, rhs, "sub").unwrap())
            }

            IntExpression::Mul(lhs, rhs) => {
                let lhs = lhs.evaluate(ctx)?;
                let rhs = rhs.evaluate(ctx)?;
                Some(ctx.builder.build_int_mul(lhs, rhs, "mul").unwrap())
            }

            IntExpression::Div(lhs, rhs) => {
                let lhs = lhs.evaluate(ctx)?;
                let rhs = rhs.evaluate(ctx)?;
                Some(ctx.builder.build_int_unsigned_div(lhs, rhs, "div").unwrap())
            }

            IntExpression::Rem(lhs, rhs) => {
                let lhs = lhs.evaluate(ctx)?;
                let rhs = rhs.evaluate(ctx)?;
                Some(ctx.builder.build_int_signed_rem(lhs, rhs, "rem").unwrap())
            }

            IntExpression::Block(stmts, expr) => {
                for stmt in stmts {
                    stmt.build(ctx);
                }

                expr.evaluate(ctx)
            }
        }
    }
}

impl PointerExpression {
    fn evaluate<'a>(&self, ctx: &ExpressionContext<'a, '_>) -> Option<PointerValue<'a>> {
        match self {
            PointerExpression::Global(name) => ctx
                .module
                .get_global(name)
                .unwrap()
                .as_basic_value_enum()
                .into_pointer_value()
                .into(),
        }
    }
}

fn term(builder: &Builder) -> bool {
    builder
        .get_insert_block()
        .unwrap()
        .get_terminator()
        .is_some()
}

impl Statement {
    fn build<'a>(&self, ctx: &ExpressionContext<'a, '_>) {
        if term(&ctx.builder) {
            return;
        }

        match self {
            Statement::Standalone(expr) => {
                expr.evaluate(ctx);
            }

            Statement::Block(stmts) => {
                for stmt in stmts {
                    stmt.build(ctx);
                }
            }

            Statement::Return(expr) => {
                let Some(ret) = expr.evaluate(ctx) else {
                    ctx.builder.build_unreachable().unwrap();
                    return;
                };

                ctx.builder.build_return(Some(&ret)).unwrap();
            }

            Statement::If {
                condition,
                then_br,
                else_br,
                finally,
            } => {
                let func = ctx.func.expect("If can only be used in a function");
                let _then = ctx.context.append_basic_block(func, "if.then");
                let _else = ctx.context.append_basic_block(func, "if.else");
                let _merge = ctx.context.append_basic_block(func, "if.merge");

                let Some(expr) = condition.evaluate(ctx) else {
                    return;
                };
                let comp = ctx
                    .builder
                    .build_int_compare(
                        IntPredicate::NE,
                        expr,
                        ctx.context.i64_type().const_zero(),
                        "if.comp",
                    )
                    .unwrap();

                ctx.builder
                    .build_conditional_branch(comp, _then, _else)
                    .unwrap();

                for (bb, stmts) in [(_then, then_br), (_else, else_br)] {
                    ctx.builder.position_at_end(bb);

                    for stmt in stmts {
                        stmt.build(ctx);
                    }

                    if !term(&ctx.builder) {
                        ctx.builder.build_unconditional_branch(_merge).unwrap();
                    }
                }

                ctx.builder.position_at_end(_merge);

                for stmt in finally {
                    stmt.build(ctx);
                }
            }

            Statement::While {
                condition,
                body,
                finally,
            } => {
                let func = ctx.func.expect("While can only be used in a function");

                let _header = ctx.context.append_basic_block(func, "while.header");
                let _body = ctx.context.append_basic_block(func, "while.body");
                let _finally = ctx.context.append_basic_block(func, "while.finally");

                ctx.builder.build_unconditional_branch(_header).unwrap();
                ctx.builder.position_at_end(_header);

                let Some(condition) = condition.evaluate(ctx) else {
                    return;
                };

                ctx.builder
                    .build_conditional_branch(condition, _body, _finally)
                    .unwrap();

                ctx.builder.position_at_end(_body);

                for stmt in body {
                    stmt.build(ctx);
                }

                ctx.builder.position_at_end(_finally);

                for stmt in finally {
                    stmt.build(ctx);
                }
            }
        }
    }
}

pub struct FunctionDefinition {
    pub decl: FunctionDeclaration,
    pub body: Statement,
}

pub struct FunctionDeclaration {
    pub name: String,
    pub params: Vec<String>,
    pub return_type: String,
}

pub enum Toplevel {
    FunctionDefinition(FunctionDefinition),
    FunctionDeclaration(FunctionDeclaration),
    GlobalDefinition { name: String, value: Vec<u8> },
}

fn fn_type_from_signature<'a>(
    params: &[String],
    return_type: &str,
    type_set: &HashMap<String, BasicTypeEnum<'a>>,
) -> FunctionType<'a> {
    let params: Vec<_> = params.iter().map(|param| type_set[param].into()).collect();

    type_set[return_type].fn_type(&params, false)
}

impl<'a> CompilationContext<'a> {
    pub fn create(context: &'a Context, passes: String) -> Self {
        if !Target::get_first().is_some() {
            Target::initialize_native(&InitializationConfig::default())
                .expect("Failed to initialize native target");
        }

        let builder = context.create_builder();

        let target_triple = TargetMachine::get_default_triple();
        let target = Target::from_triple(&target_triple).unwrap();
        let target_machine = target
            .create_target_machine(
                &target_triple,
                "generic",
                "",
                OptimizationLevel::Default,
                RelocMode::Default,
                CodeModel::Default,
            )
            .unwrap();

        CompilationContext {
            builder,
            modules: vec![],
            passes,
            target_triple,
            target_machine,
        }
    }
}

pub struct CompilationContext<'a> {
    builder: Builder<'a>,
    modules: Vec<Module<'a>>,
    passes: String,
    target_triple: TargetTriple,
    target_machine: TargetMachine,
}

impl<'a> CompilationContext<'a> {
    pub fn create_module(&mut self, context: &'a Context, name: String, mir: Vec<Toplevel>) {
        let module = context.create_module(&name);
        let mut type_map = HashMap::new();

        type_map.insert(
            "int".to_string(),
            BasicTypeEnum::IntType(context.i64_type()),
        );

        type_map.insert(
            "ptr".to_string(),
            BasicTypeEnum::PointerType(context.ptr_type(AddressSpace::default())),
        );

        module.set_triple(&self.target_triple);
        module.set_data_layout(&self.target_machine.get_target_data().get_data_layout());

        let mut function_tracker = HashMap::new();

        // Declare
        for toplevel in &mir {
            match toplevel {
                Toplevel::FunctionDefinition(FunctionDefinition { decl, .. })
                | Toplevel::FunctionDeclaration(decl) => {
                    let ty = fn_type_from_signature(&decl.params, &decl.return_type, &type_map);
                    let func = module.add_function(&decl.name, ty, None);
                    function_tracker.insert(decl.name.clone(), func);
                }
                Toplevel::GlobalDefinition { name, value } => {
                    module.add_global(context.i8_type().array_type(value.len() as _), None, name);
                }
            }
        }

        // Define
        for toplevel in &mir {
            match toplevel {
                Toplevel::FunctionDefinition(def) => {
                    let func = function_tracker[&def.decl.name];
                    let entry = context.append_basic_block(func, "entry");
                    self.builder.position_at_end(entry);

                    let ctx = ExpressionContext {
                        context: &context,
                        module: &module,
                        builder: &self.builder,
                        func: Some(func),
                        function_tracker: &function_tracker,
                    };

                    def.body.build(&ctx);
                }
                Toplevel::GlobalDefinition { name, value } => {
                    let initializer = context.i8_type().const_array(
                        &value
                            .iter()
                            .map(|num| context.i8_type().const_int(*num as _, false))
                            .collect::<Vec<_>>(),
                    );

                    let global = module.get_global(name).unwrap();
                    global.set_initializer(&initializer);
                    global.set_constant(true);
                }
                _ => {}
            }
        }

        module.verify().unwrap();

        module
            .run_passes(
                &self.passes,
                &self.target_machine,
                PassBuilderOptions::create(),
            )
            .unwrap();

        self.modules.push(module);
    }

    pub fn link_all(&self) -> Option<Module<'a>> {
        self.modules.iter().fold(None, |acc, module| match acc {
            None => Some(module.clone()),
            Some(acc) => {
                acc.link_in_module(module.clone()).unwrap();
                Some(acc)
            }
        })
    }

    pub fn make_executable(
        &self,
        module: Module,
        program_name: String,
        clang_params: &[&dyn AsRef<OsStr>],
    ) -> ExitStatus {
        let object_file = format!("{program_name}.o");

        self.target_machine
            .write_to_file(&module, FileType::Object, Path::new(&object_file))
            .unwrap();

        Command::new("clang")
            .args(clang_params)
            .arg(&object_file)
            .arg("-o")
            .arg(&program_name)
            .status()
            .unwrap()
    }
}

#[cfg(test)]
mod test {
    use crate::{
        CompilationContext, Expression, FunctionCall, FunctionDeclaration, FunctionDefinition,
        IntExpression, PointerExpression, Statement, Toplevel,
    };
    use inkwell::context::Context;
    use std::os::windows::process::ExitStatusExt;
    use std::process::{Command, ExitStatus};

    #[test]
    pub fn main_test() {
        let context = Context::create();
        let mut compilation = CompilationContext::create(&context, "default<O2>".into());

        compilation.create_module(
            &context,
            "main".into(),
            vec![
                Toplevel::FunctionDeclaration(FunctionDeclaration {
                    name: "printf".to_string(),
                    params: vec!["ptr".to_string()],
                    return_type: "int".to_string(),
                }),
                Toplevel::GlobalDefinition {
                    name: "format_string".to_string(),
                    value: "Hello, World!\n\0".as_bytes().into(),
                },
                Toplevel::FunctionDefinition(FunctionDefinition {
                    decl: FunctionDeclaration {
                        name: "main".to_string(),
                        params: vec![],
                        return_type: "int".to_string(),
                    },
                    body: Statement::Return(Expression::Int(IntExpression::Call(FunctionCall {
                        func_name: "printf".to_string(),
                        params: vec![
                            Expression::Pointer(PointerExpression::Global("format_string".into()))
                                .into(),
                        ],
                    }))),
                }),
            ],
        );

        let main = compilation.link_all().unwrap();
        let success = compilation
            .make_executable(main, "main.exe".into(), &[])
            .success();

        assert!(success);

        let output = Command::new("./main.exe").output().unwrap();

        assert_eq!(output.status, ExitStatus::from_raw(14));
        assert!(output.stderr.is_empty());

        let ex = b"Hello, World!";
        assert!(output.stdout.windows(ex.len()).any(|x| x == ex));
    }
}
