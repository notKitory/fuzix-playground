/* FUZIX exec32 places argc, argv and the environment vector on the stack. */
    .text
    .balign 4
    .globl _start
    .type _start, @function
_start:
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop
    mv s0, sp
    andi sp, sp, -16
    lw t0, 4(s0)
    sw t0, __argv, t1
    addi t0, s0, 8
    sw t0, environ, t1
#ifndef NOSTDIO
    call __stdio_init_vars
#endif
    lw a0, 0(s0)
    lw a1, 4(s0)
    addi a2, s0, 8
    call main
    tail exit
    .size _start, .-_start
    .comm environ, 4, 4
