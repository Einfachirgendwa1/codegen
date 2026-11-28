#include <stdio.h>
#include <stdlib.h>

extern int function_with_global();

int print_number(int n) {
    printf("Hello, World! %d\n", n);
    function_with_global();
    return n;
}

int c_func(char* ptr, int size) {
    for (int i = 0; i < size; i++) {
        printf("%c", ptr[i]);
    }

    printf("\n");

    return size;
}