use codegen::{CompilationContext, Expression, Statement, Toplevel, executable};
use inkwell::context::Context;
use std::os::windows::process::ExitStatusExt;
use std::process::{Command, ExitStatus};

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
