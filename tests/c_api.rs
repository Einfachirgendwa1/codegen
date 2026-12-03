use std::process::Output;

fn output_contains(output: Output, ex: &[u8]) -> bool {
    output.stdout.windows(ex.len()).any(|x| x == ex)
}

// #[test]
// pub fn c_api() {
//     let message = "Hello from the command line!";
//
//     let context = Context::create();
//     let mut compilation = CompilationContext::create(&context, "default<O2>".into());
//
//     let printf = Toplevel::Function {
//         name: "printf".to_string(),
//         variadic: true,
//         params: vec!["ptr".to_string()],
//         return_type: "int".to_string(),
//         body: None,
//     };
//
//     let too_few_params = Toplevel::Global {
//         name: "too_few_params".to_string(),
//         value: b"Too few parameters (expected at least 1, found %d)!\n\0".into(),
//         immutable: true,
//     };
//
//     let format_string = Toplevel::Global {
//         name: "format_string".to_string(),
//         value: b"%s\n\0".into(),
//         immutable: true,
//     };
//
//     let main_function = Toplevel::Function {
//         name: "main".to_string(),
//         variadic: false,
//         params: vec!["int".to_string(), "ptr".to_string()],
//         return_type: "int".to_string(),
//         body: block(vec![Statement::If {
//             condition: Expression::Param(0)
//                 .signed_less_than(Expression::imm(2))
//                 .into(),
//
//             then_br: Statement::Block(vec![
//                 Statement::Call(FunctionCall {
//                     func_name: "printf".to_string(),
//                     params: vec![
//                         Expression::GlobalPointer("too_few_params".to_string()).into(),
//                         Expression::Param(0).int_sub(Expression::imm(1)).into(),
//                     ],
//                 }),
//                 Statement::Return(Expression::imm(1)),
//             ])
//             .into(),
//             else_br: Statement::Block(vec![
//                 Statement::Call(FunctionCall {
//                     func_name: "printf".to_string(),
//                     params: vec![
//                         Expression::GlobalPointer("format_string".to_string()).into(),
//                         Expression::DerefPointer {
//                             pointer: Expression::Param(1)
//                                 .offset_pointer("ptr".to_string(), Expression::imm(1))
//                                 .into(),
//                             ty: "ptr".to_string(),
//                         }
//                         .into(),
//                     ],
//                 }),
//                 Statement::Return(Expression::imm(0)),
//             ])
//             .into(),
//
//             finally: Statement::Standalone(Expression::Unreachable).into(),
//         }])
//         .into(),
//     };
//
//     compilation.create_module(
//         &context,
//         "main".into(),
//         vec![printf, too_few_params, format_string, main_function],
//     );
//
//     let main_module = compilation.link_all_modules().unwrap();
//
//     let path = executable(&["test_output", "c_api"]);
//     let success = compilation
//         .run_c_compiler(main_module, path.clone(), "clang", &[])
//         .success();
//
//     assert!(success);
//
//     let output = Command::new(path).arg(&message).output().unwrap();
//
//     assert!(output.status.success());
//     assert!(output.stderr.is_empty());
//     assert!(output_contains(output, message.as_bytes()));
// }
