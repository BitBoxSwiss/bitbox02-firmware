// SPDX-License-Identifier: Apache-2.0

#ifndef _UI_COMPONENTS_DEMO_H_
#define _UI_COMPONENTS_DEMO_H_

#include <stdbool.h>
#include <stdint.h>

typedef struct {
    uint16_t frame;
    uint32_t start;
    uint32_t sample_start;
    uint32_t completed;
    uint32_t draw_cycles;
    uint32_t draws;
    char stats[40];
} demo_t;

// Start with a zeroed demo. Returns false once both demos have finished.
bool demo_render(demo_t* data);

#endif
