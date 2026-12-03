use codegen::std_ops::{call, global};
use codegen::*;
use inkwell::context::Context;
use std::os::windows::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Output};

mod addition;
mod c_api;

fn output_contains(output: Output, ex: &[u8]) -> bool {
    output.stdout.windows(ex.len()).any(|x| x == ex)
}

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
                immutable: true,
            },
            Toplevel::Function {
                name: "main".to_string(),
                variadic: false,
                params: vec![],
                return_type: "int".to_string(),
                body: call(
                    "printf".to_string(),
                    vec![global("format_string".to_string()).into()],
                )
                .boxed()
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
