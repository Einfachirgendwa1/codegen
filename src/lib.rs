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
use inkwell::values::{BasicValueEnum, FunctionValue};
use inkwell::{AddressSpace, OptimizationLevel};
use std::cell::{RefCell, RefMut};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ops::{Deref, DerefMut};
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

pub enum Expression<'ctx> {
    /// Similar to Rusts `!` (Never) Type. Causes undefined behavior when reached.
    Unreachable,

    /// Allows you to define arbitrary LLVM Expressions. This is what functions like
    /// [`Expression::int_add`] generate.
    Raw(Box<dyn FnMut(&ExpressionContext<'ctx, '_>) -> Option<BasicValueEnum<'ctx>> + 'ctx>),

    Block(Vec<Box<LazyExpression<'ctx>>>, Box<LazyExpression<'ctx>>),
}

#[derive(Clone)]
pub struct LazyExpression<'ctx> {
    expr: UniqueOrShared<Expression<'ctx>>,
    value: UniqueOrShared<Option<Option<BasicValueEnum<'ctx>>>>,
}

enum BorrowedMut<'a, T> {
    Reference(&'a mut T),
    Ref(RefMut<'a, T>),
}

impl<T> Deref for BorrowedMut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        match self {
            Self::Reference(r) => r,
            Self::Ref(r) => r,
        }
    }
}

impl<T> DerefMut for BorrowedMut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        match self {
            Self::Reference(r) => r,
            Self::Ref(r) => r,
        }
    }
}

enum UniqueOrShared<T> {
    Unique(T),
    Shared(Rc<RefCell<T>>),
}

impl<T> UniqueOrShared<T> {
    fn borrow_mut(&mut self) -> BorrowedMut<'_, T> {
        match self {
            UniqueOrShared::Unique(t) => BorrowedMut::Reference(t),
            UniqueOrShared::Shared(t) => BorrowedMut::Ref(t.borrow_mut()),
        }
    }
}

impl<T> Clone for UniqueOrShared<T> {
    fn clone(&self) -> Self {
        let UniqueOrShared::Shared(data) = self else {
            panic!(
                "A UniqueOrShared can only be cloned in it's shared form. You need to call .share() before cloning Expressions."
            );
        };

        UniqueOrShared::Shared(data.clone())
    }
}

impl<'ctx> LazyExpression<'ctx> {
    pub fn share(self) -> Self {
        let UniqueOrShared::Unique(expr) = self.expr else {
            panic!("Expression is already shared.");
        };

        let UniqueOrShared::Unique(value) = self.value else {
            panic!("Expression is already shared.");
        };

        Self {
            expr: UniqueOrShared::Shared(Rc::new(RefCell::new(expr))),
            value: UniqueOrShared::Shared(Rc::new(RefCell::new(value))),
        }
    }

    fn evaluate(&mut self, ctx: &ExpressionContext<'ctx, '_>) -> Option<BasicValueEnum<'ctx>> {
        if self.value.borrow_mut().is_none() {
            *self.value.borrow_mut() = Some(self.expr.borrow_mut().evaluate(ctx));
        }

        (*self.value.borrow_mut())?
    }
}
impl<'ctx> From<Expression<'ctx>> for LazyExpression<'ctx> {
    fn from(expr: Expression<'ctx>) -> Self {
        Self {
            expr: UniqueOrShared::Unique(expr),
            value: UniqueOrShared::Unique(None),
        }
    }
}

pub struct ExpressionContext<'ctx, 'b> {
    context: &'ctx Context,
    module: &'b Module<'ctx>,
    builder: &'b Builder<'ctx>,
    func: Option<FunctionValue<'ctx>>,
    function_tracker: &'b HashMap<String, FunctionValue<'ctx>>,
    type_map: &'b HashMap<String, BasicTypeEnum<'ctx>>,
}

impl<'ctx> Expression<'ctx> {
    fn evaluate(&mut self, ctx: &ExpressionContext<'ctx, '_>) -> Option<BasicValueEnum<'ctx>> {
        if term(&ctx.builder) {
            return None;
        }

        match self {
            Expression::Raw(raw) => raw(&ctx),

            Expression::Block(stmts, finally) => {
                for stmt in stmts {
                    stmt.evaluate(ctx);
                }

                finally.evaluate(ctx)
            }

            Expression::Unreachable => {
                ctx.builder.build_unreachable().unwrap();
                None
            }
        }
    }
}

pub struct FunctionCall<'ctx> {
    pub func_name: String,
    pub params: Vec<Box<LazyExpression<'ctx>>>,
}

fn term(builder: &Builder) -> bool {
    builder
        .get_insert_block()
        .unwrap()
        .get_terminator()
        .is_some()
}

pub enum Toplevel<'ctx> {
    Function {
        name: String,
        variadic: bool,
        params: Vec<String>,
        return_type: String,
        body: Option<Box<LazyExpression<'ctx>>>,
    },
    Global {
        name: String,
        value: Vec<u8>,
        immutable: bool,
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

impl<'ctx> CompilationContext<'ctx> {
    pub fn create_module(
        &mut self,
        context: &'ctx Context,
        name: String,
        mir: Vec<Toplevel<'ctx>>,
    ) -> Module<'ctx> {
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
                Toplevel::Global { name, value, .. } => {
                    module.add_global(context.i8_type().array_type(value.len() as _), None, name);
                }
            }
        }

        // Define
        for toplevel in mir {
            match toplevel {
                Toplevel::Function {
                    name,
                    body: Some(body),
                    ..
                } => {
                    let func = function_tracker[&name];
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

                    body.ret().evaluate(&ctx);
                }

                Toplevel::Global {
                    name,
                    value,
                    immutable,
                } => {
                    let initializer = context.i8_type().const_array(
                        &value
                            .iter()
                            .map(|num| context.i8_type().const_int(*num as _, false))
                            .collect::<Vec<_>>(),
                    );

                    let global = module.get_global(&name).unwrap();
                    global.set_initializer(&initializer);
                    global.set_constant(immutable);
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

        self.modules.push(module.clone());

        module
    }

    pub fn link_all_modules(&self) -> Option<Module<'ctx>> {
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
