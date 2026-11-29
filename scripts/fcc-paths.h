#include <stdlib.h>

/* The packaged compiler must find its tools after extraction into the user's cache. */
#undef BINPATH
#undef LIBPATH
#define BINPATH fcc_path("FUZIX_FCC_BIN", "/opt/fcc/bin")
#define LIBPATH fcc_path("FUZIX_FCC_LIB", "/opt/fcc/lib")

static const char *fcc_path(const char *variable, const char *fallback)
{
    const char *path = getenv(variable);
    return path && *path ? path : fallback;
}
