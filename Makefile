default:
	@cargo run
	@clang main.c main.o -o main
	@./main 3
