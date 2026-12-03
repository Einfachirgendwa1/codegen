//! TODO: This file should be agnostic to any predefined types/functions.
//! TODO: They should really be injected somewhere else.

pub mod std_ops;

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine, TargetTriple,
};
use inkwell::types::{BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::{BasicMetadataValueEnum, BasicValue, BasicValueEnum, FunctionValue};
use inkwell::{AddressSpace, OptimizationLevel};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::rc::Rc;

#[cfg(windows)]
const EXECUTABLE_EXTENSION: &str = "exe";

#[cfg(not(windows))]
const EXECUTABLE_EXTENSION: &str = "";

pub fn executable(exe_path: &[&str]) -> PathBuf {
    let mut path = PathBuf::new();

    for elem in exe_path {
        path.push(elem);
    }

    path.set_extension(EXECUTABLE_EXTENSION);

    path
}

pub enum Expression {
    /// Similar to Rusts `!` (Never) Type. Causes undefined behavior when reached.
    Unreachable,

    /// Allows you to define arbitrary LLVM Expressions. This is what functions like
    /// `Expression::int_add` generate. See [`std_ops`] for examples.
    Raw(Box<dyn for<'ctx> Fn(&ExpressionContext<'ctx, '_>) -> Option<BasicValueEnum<'ctx>>>),

    ImmInt {
        value: u64,
        sign_extend: bool,
    },
    Call(FunctionCall),
    Param(u32),
    Block(Vec<Statement>, Box<Expression>),
    GlobalPointer(String),
    DerefPointer {
        pointer: Box<Expression>,
        ty: String,
    },
}

impl Expression {
    pub fn imm(value: u64) -> Self {
        Expression::ImmInt {
            value,
            sign_extend: false,
        }
    }
}

pub enum Statement {
    Raw(Box<dyn Fn(&ExpressionContext)>),
    Call(FunctionCall),
    Standalone(Expression),
    Return(Expression),
    Block(Vec<Statement>),
    While {
        condition: Rc<Expression>,
        body: Vec<Statement>,
        finally: Vec<Statement>,
    },
    If {
        condition: Rc<Expression>,
        then_br: Box<Statement>,
        else_br: Box<Statement>,
        finally: Box<Statement>,
    },
}

pub struct ExpressionContext<'ctx, 'b> {
    context: &'ctx Context,
    module: &'b Module<'ctx>,
    builder: &'b Builder<'ctx>,
    func: Option<FunctionValue<'ctx>>,
    function_tracker: &'b HashMap<String, FunctionValue<'ctx>>,
    type_map: &'b HashMap<String, BasicTypeEnum<'ctx>>,
}

impl Expression {
    fn evaluate<'a>(&self, ctx: &ExpressionContext<'a, '_>) -> Option<BasicValueEnum<'a>> {
        match self {
            Expression::Raw(raw) => raw(&ctx),

            Expression::ImmInt { value, sign_extend } => Some(
                ctx.context
                    .i64_type()
                    .const_int(*value, *sign_extend)
                    .into(),
            ),

            Expression::Call(call) => {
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
                        .expect_basic("Function returns basic value"),
                )
            }

            Expression::Param(nth) => Some(
                ctx.func
                    .expect("Parameters may only be used in function bodys")
                    .get_nth_param(*nth)
                    .expect("Frontend only generates valid parameter indices")
                    .as_basic_value_enum(),
            ),

            Expression::Block(stmts, finally) => {
                for stmt in stmts {
                    stmt.build(ctx);
                }

                finally.evaluate(ctx)
            }

            Expression::GlobalPointer(name) => ctx
                .module
                .get_global(name)
                .unwrap()
                .as_basic_value_enum()
                .into(),

            Expression::DerefPointer { pointer, ty } => {
                let ptr = pointer.evaluate(ctx).unwrap().into_pointer_value();
                let basic_type = ctx.type_map[ty];

                ctx.builder
                    .build_load(basic_type, ptr, "load")
                    .unwrap()
                    .into()
            }

            Expression::Unreachable => {
                ctx.builder.build_unreachable().unwrap();
                None
            }
        }
    }
}

pub struct FunctionCall {
    func_name: String,
    params: Vec<Rc<Expression>>,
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
            Statement::Raw(f) => f(ctx),

            Statement::Call(call) => {
                let params: Vec<_> = call
                    .params
                    .iter()
                    .filter_map(|param| param.evaluate(ctx).map(BasicMetadataValueEnum::from))
                    .collect();

                let callee = ctx.function_tracker[&call.func_name];
                ctx.builder.build_call(callee, &params, "call").unwrap();
            }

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

                let Some(BasicValueEnum::IntValue(comp)) = condition.evaluate(ctx) else {
                    return;
                };

                ctx.builder
                    .build_conditional_branch(comp, _then, _else)
                    .unwrap();

                for (bb, stmt) in [(_then, then_br), (_else, else_br)] {
                    ctx.builder.position_at_end(bb);

                    stmt.build(ctx);

                    if !term(&ctx.builder) {
                        ctx.builder.build_unconditional_branch(_merge).unwrap();
                    }
                }

                ctx.builder.position_at_end(_merge);

                finally.build(ctx);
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

                let Some(BasicValueEnum::IntValue(condition)) = condition.evaluate(ctx) else {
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

pub enum Toplevel {
    Function {
        name: String,
        variadic: bool,
        params: Vec<String>,
        return_type: String,
        body: Option<Statement>,
    },
    Global {
        name: String,
        value: Vec<u8>,
    },
}

fn fn_type_from_signature<'a>(
    params: &[String],
    variadic: bool,
    return_type: &str,
    type_set: &HashMap<String, BasicTypeEnum<'a>>,
) -> FunctionType<'a> {
    let params: Vec<_> = params.iter().map(|param| type_set[param].into()).collect();

    type_set[return_type].fn_type(&params, variadic)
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
                Toplevel::Function {
                    name,
                    variadic,
                    params,
                    return_type,
                    ..
                } => {
                    let ty = fn_type_from_signature(&params, *variadic, &return_type, &type_map);
                    let func = module.add_function(&name, ty, None);
                    function_tracker.insert(name.clone(), func);
                }
                Toplevel::Global { name, value } => {
                    module.add_global(context.i8_type().array_type(value.len() as _), None, name);
                }
            }
        }

        // Define
        for toplevel in &mir {
            match toplevel {
                Toplevel::Function {
                    name,
                    body: Some(body),
                    ..
                } => {
                    let func = function_tracker[name];
                    let entry = context.append_basic_block(func, "entry");
                    self.builder.position_at_end(entry);

                    let ctx = ExpressionContext {
                        context: &context,
                        module: &module,
                        builder: &self.builder,
                        func: Some(func),
                        type_map: &type_map,
                        function_tracker: &function_tracker,
                    };

                    body.build(&ctx);
                }

                Toplevel::Global { name, value } => {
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

        if let Err(err) = module.verify() {
            eprintln!("==== MODULE \"{name}\" ====");
            module.print_to_stderr();
            eprintln!("==== MODULE END ====");
            panic!("Failed to verify module: {err}");
        }

        module
            .run_passes(
                &self.passes,
                &self.target_machine,
                PassBuilderOptions::create(),
            )
            .unwrap();

        self.modules.push(module);
    }

    pub fn link_all_modules(&self) -> Option<Module<'a>> {
        self.modules.iter().fold(None, |acc, module| match acc {
            None => Some(module.clone()),
            Some(acc) => {
                acc.link_in_module(module.clone()).unwrap();
                Some(acc)
            }
        })
    }

    pub fn run_c_compiler<T: AsRef<OsStr>>(
        &self,
        module: Module,
        program_name: PathBuf,
        compiler: T,
        params: &[&dyn AsRef<OsStr>],
    ) -> ExitStatus {
        let mut object_file = program_name.clone();
        object_file.set_extension("o");

        self.target_machine
            .write_to_file(&module, FileType::Object, Path::new(&object_file))
            .unwrap();

        Command::new(compiler)
            .args(params)
            .arg(&object_file)
            .arg("-o")
            .arg(&program_name)
            .status()
            .unwrap()
    }
}

#[cfg(test)]
mod test {
    use crate::{CompilationContext, Expression, FunctionCall, Statement, Toplevel, executable};
    use inkwell::context::Context;
    use std::os::windows::process::ExitStatusExt;
    use std::process::{Command, ExitStatus, Output};

    #[test]
    pub fn hello_world() {
        let context = Context::create();
        let mut compilation = CompilationContext::create(&context, "default<O2>".into());

        compilation.create_module(
            &context,
            "main".into(),
            vec![
                Toplevel::Function {
                    name: "printf".to_string(),
                    variadic: true,
                    params: vec!["ptr".to_string()],
                    return_type: "int".to_string(),
                    body: None,
                },
                Toplevel::Global {
                    name: "format_string".to_string(),
                    value: "Hello, World!\n\0".as_bytes().into(),
                },
                Toplevel::Function {
                    name: "main".to_string(),
                    variadic: false,
                    params: vec![],
                    return_type: "int".to_string(),
                    body: Statement::Return(Expression::Call(FunctionCall {
                        func_name: "printf".to_string(),
                        params: vec![Expression::GlobalPointer("format_string".into()).into()],
                    }))
                    .into(),
                },
            ],
        );

        let main = compilation.link_all_modules().unwrap();

        let path = executable(&["test_output", "hello_world"]);
        let success = compilation
            .run_c_compiler(main, path.clone(), "clang", &[])
            .success();

        assert!(success);

        let output = Command::new(path).output().unwrap();

        assert_eq!(output.status, ExitStatus::from_raw(14));
        assert!(output.stderr.is_empty());

        let ex = b"Hello, World!";
        assert!(output_contains(output, ex));
    }

    fn output_contains(output: Output, ex: &[u8]) -> bool {
        output.stdout.windows(ex.len()).any(|x| x == ex)
    }

    #[test]
    pub fn addition() {
        let a = 10;
        let b = 20;

        let expected = a + b;

        let context = Context::create();
        let mut compilation = CompilationContext::create(&context, "default<O2>".into());

        let main_function = Toplevel::Function {
            name: "main".to_string(),
            variadic: false,
            params: vec![],
            return_type: "int".to_string(),
            body: Statement::Return(Expression::imm(a).int_add(Expression::imm(b))).into(),
        };

        compilation.create_module(&context, "main".into(), vec![main_function]);

        let main_module = compilation.link_all_modules().unwrap();

        let path = executable(&["test_output", "addition"]);
        let success = compilation
            .run_c_compiler(main_module, path.clone(), "clang", &[])
            .success();

        assert!(success);

        let output = Command::new(path).status().unwrap();
        assert_eq!(output, ExitStatus::from_raw(expected as u32));
    }

    #[test]
    pub fn c_api() {
        let message = "Hello from the command line!";

        let context = Context::create();
        let mut compilation = CompilationContext::create(&context, "default<O2>".into());

        let printf = Toplevel::Function {
            name: "printf".to_string(),
            variadic: true,
            params: vec!["ptr".to_string()],
            return_type: "int".to_string(),
            body: None,
        };

        let too_few_params = Toplevel::Global {
            name: "too_few_params".to_string(),
            value: b"Too few parameters (expected at least 1, found %d)!\n\0".into(),
        };

        let format_string = Toplevel::Global {
            name: "format_string".to_string(),
            value: b"%s\n\0".into(),
        };

        let main_function = Toplevel::Function {
            name: "main".to_string(),
            variadic: false,
            params: vec!["int".to_string(), "ptr".to_string()],
            return_type: "int".to_string(),
            body: Statement::Block(vec![Statement::If {
                condition: Expression::Param(0)
                    .signed_less_than(Expression::imm(2))
                    .into(),

                then_br: Statement::Block(vec![
                    Statement::Call(FunctionCall {
                        func_name: "printf".to_string(),
                        params: vec![
                            Expression::GlobalPointer("too_few_params".to_string()).into(),
                            Expression::Param(0).int_sub(Expression::imm(1)).into(),
                        ],
                    }),
                    Statement::Return(Expression::imm(1)),
                ])
                .into(),
                else_br: Statement::Block(vec![
                    Statement::Call(FunctionCall {
                        func_name: "printf".to_string(),
                        params: vec![
                            Expression::GlobalPointer("format_string".to_string()).into(),
                            Expression::DerefPointer {
                                pointer: Expression::Param(1)
                                    .offset_pointer("ptr".to_string(), Expression::imm(1))
                                    .into(),
                                ty: "ptr".to_string(),
                            }
                            .into(),
                        ],
                    }),
                    Statement::Return(Expression::imm(0)),
                ])
                .into(),

                finally: Statement::Standalone(Expression::Unreachable).into(),
            }])
            .into(),
        };

        compilation.create_module(
            &context,
            "main".into(),
            vec![printf, too_few_params, format_string, main_function],
        );

        let main_module = compilation.link_all_modules().unwrap();

        let path = executable(&["test_output", "c_api"]);
        let success = compilation
            .run_c_compiler(main_module, path.clone(), "clang", &[])
            .success();

        assert!(success);

        let output = Command::new(path).arg(&message).output().unwrap();

        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(output_contains(output, message.as_bytes()));
    }
}
