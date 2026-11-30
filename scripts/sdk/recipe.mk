SHELL := /bin/bash
ROOT := $(FUZIX_ROOT)
export ROOT FUZIX_ROOT USERCPU TARGET

ifeq ($(FUZIX_SDK_MODE),fcc-v04)
CC = fcc -m$(USERCPU)
CFLAGS = -Os -D__STDC__ -I$(ROOT)/Library/include -I$(ROOT)/Library/include/8080
else ifeq ($(FUZIX_SDK_MODE),sdcc-z80)
CC = sdcc
CFLAGS = -O2
FUZIX_SDK_CC = $(ROOT)/Library/tools/fcc-sdcc -mz80
else
FUZIX_SDK_RULES ?= $(ROOT)/rules.mk
include $(FUZIX_SDK_RULES)
endif

FUZIX_SDK_CC ?= $(CC)

.PHONY: sdk-compile sdk-link sdk-compiler
sdk-compiler:
	@printf 'FUZIX_CC=%s\n' '$(firstword $(CC))'

sdk-compile:
	@source "$$FUZIX_SDK_COMPILE_OPTIONS"; \
	case "$$FUZIX_SDK_PHASE" in \
	    -E) $(FUZIX_SDK_CC) $(filter-out -c,$(CFLAGS)) -I"$$FUZIX_SDK_INCLUDE" "$${options[@]}" -E "$$FUZIX_SDK_INPUT" > preprocessed ;; \
	    -S) $(FUZIX_SDK_CC) $(filter-out -c,$(CFLAGS)) -I"$$FUZIX_SDK_INCLUDE" "$${options[@]}" -S "$$FUZIX_SDK_INPUT" ;; \
	    *) $(FUZIX_SDK_CC) $(filter-out -c,$(CFLAGS)) -I"$$FUZIX_SDK_INCLUDE" "$${options[@]}" -c "$$FUZIX_SDK_INPUT" -o "$$FUZIX_SDK_OBJECT" ;; \
	esac

sdk-link:
ifeq ($(FUZIX_SDK_MODE),fcc-v04)
	@set -e; source "$$FUZIX_SDK_LINK_OPTIONS"; \
	if [[ "$(USERCPU)" == z80 ]]; then \
	    fcc -mz80 -tfuzixrel1 -s $(CRT_8080) $$FUZIX_SDK_OBJECTS -o program.raw "$${options[@]}" $(LIB_8080); \
	    dd if=program.raw of=program bs=256 skip=1 2>/dev/null; \
	    printf '\002' | dd of=program bs=1 seek=3 conv=notrunc 2>/dev/null; \
	else \
	    fcc -m8080 -s $(CRT_8080) $$FUZIX_SDK_OBJECTS -o program "$${options[@]}" $(LIB_8080); \
	fi; \
	"$(ROOT)/Library/tools/binman85" program
else ifeq ($(FUZIX_SDK_MODE),sdcc-z80)
	@source "$$FUZIX_SDK_LINK_OPTIONS"; \
	$(FUZIX_SDK_CC) -r $$FUZIX_SDK_OBJECTS -o program "$${options[@]}"
else ifneq ($(strip $(ELF2FUZIX)),)
	@set -e; source "$$FUZIX_SDK_LINK_OPTIONS"; \
	$(LINKER) $(CRT0) $$FUZIX_SDK_OBJECTS -o program.elf $(LINKER_OPT) "$${options[@]}" $(LINKER_TAIL); \
	$(ELF2FUZIX) -o program program.elf
else
	@source "$$FUZIX_SDK_LINK_OPTIONS"; \
	$(LINKER) $(CRT0) $$FUZIX_SDK_OBJECTS -o program $(LINKER_OPT) "$${options[@]}" $(LINKER_TAIL)
endif

CRT_8080 = $(ROOT)/Library/libs/crt0_8080.o
LIB_8080 = -L$(ROOT)/Library/libs -lc8080 -lc8080
