;	Backport of Library/libs/fuzix8070/syscall.s from FUZIX.
;	https://codeberg.org/EtchedPixels/FUZIX/src/commit/049178dc187e2a85f8cc3e42030355cd631ccf41/Library/libs/fuzix8070/syscall.s
	.code
	.export __syscall

__syscall:
	call __text	; The kernel installs the syscall entry at the start of text.
	bnz error	; EA holds errno, P2 holds the result.
	ld ea,p2
	ret

error:
	ld p2,=_errno
	st ea,0,p2
	ld ea,=-1
	ret
