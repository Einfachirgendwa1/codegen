use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine,
};
use inkwell::types::{BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValue, BasicValueEnum, FunctionValue, IntValue, PointerValue,
};
use inkwell::{AddressSpace, IntPredicate, OptimizationLevel};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

#[derive(Debug)]
enum IntExpression {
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
enum PointerExpression {
    Global(String),
}

#[derive(Debug)]
enum Expression {
    Unreachable,
    Int(IntExpression),
    Pointer(PointerExpression),
}

#[derive(Debug)]
enum Statement {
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
struct FunctionCall {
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

struct FunctionDefinition {
    decl: FunctionDeclaration,
    body: Statement,
}

struct FunctionDeclaration {
    name: String,
    params: Vec<String>,
    return_type: String,
}

enum Toplevel {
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

fn mir() -> Vec<Toplevel> {
    let some_message = b"hello".to_vec();

    vec![
        Toplevel::FunctionDefinition(FunctionDefinition {
            decl: FunctionDeclaration {
                name: "function_with_global".into(),
                params: vec![],
                return_type: "int".into(),
            },
            body: Statement::Return(Expression::Int(IntExpression::Call(FunctionCall {
                func_name: "c_func".into(),
                params: vec![
                    Expression::Pointer(PointerExpression::Global("my_string".into())).into(),
                    Expression::Int(IntExpression::Imm {
                        value: some_message.len() as _,
                        sign_extend: false,
                    })
                    .into(),
                ],
            }))),
        }),
        Toplevel::GlobalDefinition {
            name: "my_string".into(),
            value: some_message,
        },
        Toplevel::FunctionDeclaration(FunctionDeclaration {
            name: "c_func".into(),
            params: vec!["ptr".into(), "int".into()],
            return_type: "int".into(),
        }),
        Toplevel::FunctionDefinition(FunctionDefinition {
            decl: FunctionDeclaration {
                name: "a".into(),
                params: vec![],
                return_type: "int".into(),
            },
            body: Statement::Return(Expression::Int(
                IntExpression::Add(
                    IntExpression::Call(FunctionCall {
                        func_name: "b".into(),
                        params: vec![
                            Expression::Int(IntExpression::Imm {
                                value: 4,
                                sign_extend: false,
                            })
                            .into(),
                        ],
                    })
                    .into(),
                    IntExpression::Imm {
                        value: 1,
                        sign_extend: false,
                    }
                    .into(),
                )
                .into(),
            )),
        }),
        Toplevel::FunctionDefinition(FunctionDefinition {
            decl: FunctionDeclaration {
                name: "b".into(),
                params: vec!["int".into()],
                return_type: "int".into(),
            },
            body: Statement::Return(Expression::Int(IntExpression::Mul(
                IntExpression::Param(0).into(),
                IntExpression::Imm {
                    value: 3,
                    sign_extend: false,
                }
                .into(),
            ))),
        }),
        Toplevel::FunctionDefinition(FunctionDefinition {
            decl: FunctionDeclaration {
                name: "c".into(),
                params: vec!["int".into()],
                return_type: "int".into(),
            },
            body: Statement::Block(vec![
                Statement::If {
                    condition: IntExpression::Sub(
                        IntExpression::Param(0).into(),
                        IntExpression::Imm {
                            value: 5,
                            sign_extend: false,
                        }
                        .into(),
                    ),
                    then_br: vec![Statement::Return(Expression::Int(IntExpression::Imm {
                        value: 1,
                        sign_extend: false,
                    }))],
                    else_br: vec![Statement::Return(Expression::Int(IntExpression::Div(
                        IntExpression::Param(0).into(),
                        IntExpression::Imm {
                            value: 2,
                            sign_extend: false,
                        }
                        .into(),
                    )))],
                    finally: vec![Statement::Standalone(Expression::Unreachable)],
                },
                Statement::Return(Expression::Int(IntExpression::Imm {
                    value: u64::MAX,
                    sign_extend: false,
                })),
            ]),
        }),
        Toplevel::FunctionDeclaration(FunctionDeclaration {
            name: "print_number".into(),
            params: vec!["int".into()],
            return_type: "int".into(),
        }),
        Toplevel::FunctionDefinition(FunctionDefinition {
            decl: FunctionDeclaration {
                name: "main".into(),
                params: vec![],
                return_type: "int".into(),
            },
            body: Statement::Return(Expression::Int(IntExpression::Call(FunctionCall {
                func_name: "print_number".into(),
                params: vec![Rc::from(Expression::Int(
                    IntExpression::Call(FunctionCall {
                        func_name: "c".into(),
                        params: vec![
                            Expression::Int(IntExpression::Imm {
                                value: 5,
                                sign_extend: false,
                            })
                            .into(),
                        ],
                    })
                    .into(),
                ))],
            }))),
        }),
    ]
}

fn main() {
    Target::initialize_native(&InitializationConfig::default()).unwrap();

    let context = Context::create();
    let builder = context.create_builder();

    let module = context.create_module("main");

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

    let mut type_map = HashMap::new();

    type_map.insert(
        "int".to_string(),
        BasicTypeEnum::IntType(context.i64_type()),
    );

    type_map.insert(
        "ptr".to_string(),
        BasicTypeEnum::PointerType(context.ptr_type(AddressSpace::default())),
    );

    module.set_triple(&target_triple);
    module.set_data_layout(&target_machine.get_target_data().get_data_layout());

    let mir = mir();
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
                builder.position_at_end(entry);

                let ctx = ExpressionContext {
                    context: &context,
                    module: &module,
                    builder: &builder,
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
    println!("{}", module.print_to_string().to_string());

    module
        .run_passes("default<O2>", &target_machine, PassBuilderOptions::create())
        .unwrap();

    target_machine
        .write_to_file(&module, FileType::Object, Path::new("main.o"))
        .unwrap();

    let exit_status = Command::new("clang")
        .args(["main.c", "main.o", "-o", "main"])
        .status()
        .unwrap();

    if !exit_status.success() {
        return;
    }

    Command::new("./main").status().unwrap();
}
