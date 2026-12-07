#ifndef TEST_CH58X_COMMON_H
#define TEST_CH58X_COMMON_H

#include <stdbool.h>
#include <stdint.h>
#include <string.h>

void SYS_DisableAllIrq(uint32_t *state);
void SYS_RecoverIrq(uint32_t state);

#endif
