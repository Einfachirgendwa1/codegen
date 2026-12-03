use codegen::std_ops::{block, call};
use codegen::{CompilationContext, Toplevel, executable};
use inkwell::context::Context;
use std::os::windows::process::ExitStatusExt;
use std::process::{Command, ExitStatus};

#[test]
pub fn shared_expressions() {
    let context = Context::create();
    let mut compilation = CompilationContext::create(&context, "default<O2>".to_string());

    let mut mir = vec![];

    mir.push(Toplevel::Function {
        name: "inc_counter".to_string(),
        variadic: false,
        params: vec![],
        return_type: "int".to_string(),
        body: None,
    });

    // int main() { int x = inc_test(); return x + x; }
    mir.push(Toplevel::Function {
        name: "main".to_string(),
        variadic: false,
        params: vec![],
        return_type: "int".to_string(),
        body: block(vec![{
            let x = call("inc_counter".to_string(), vec![]).share();
            x.clone().int_add(x).ret().boxed()
        }])
        .boxed()
        .into(),
    });

    let main_module = compilation.create_module(&context, "main".to_string(), mir);
    let program = executable(&["test_output", "shared_expressions"]);
    let exit_status = compilation.run_c_compiler(
        main_module,
        program.clone(),
        "clang",
        &[&"tests/shared_expressions.c"],
    );

    assert!(exit_status.success());

    let status = Command::new(program).status().unwrap();
    assert_eq!(status, ExitStatus::from_raw(2))
}
