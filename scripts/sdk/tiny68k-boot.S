    .text
    .globl _start
    .long 0x1ff000             /* Reset stack pointer */
    .long _start
_start:
    move.w #0x2700,%sr
    move.b #5,0xfff005         /* Enable DUART channel A */
    lea 0xffe000,%a0           /* Tiny68K IDE registers */
    move.b #0xe0,13(%a0)       /* Drive 0, LBA mode */
wait_ready:
    btst #6,15(%a0)
    beq wait_ready
    move.b #1,5(%a0)           /* One sector at LBA 1 */
    move.b #1,7(%a0)
    clr.b 9(%a0)
    clr.b 11(%a0)
    move.b #0x20,15(%a0)       /* Read sectors */
wait_data:
    btst #3,15(%a0)
    beq wait_data
    lea 0x15000,%a1            /* Address expected by the FUZIX disk loader */
    move.w #255,%d0
load_sector:
    move.w (%a0),(%a1)+
    dbra %d0,load_sector
    jmp 0x15000
    .org 4096                  /* Minimum ROM size accepted by EmulatorKit */
