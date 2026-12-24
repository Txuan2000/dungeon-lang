#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#define NOEXCEPT noexcept
#else
#define NOEXCEPT
#endif

typedef struct Words Words;

Words *words_new(void) NOEXCEPT;
void words_free(Words *w) NOEXCEPT;
int32_t words_add(Words *w, const char *word) NOEXCEPT;
int32_t words_count(const Words *w, const char *word) NOEXCEPT;
const char *words_joined(Words *w) NOEXCEPT;
uint32_t checksum(const char *text) NOEXCEPT;

#ifdef __cplusplus
}
#endif
