// SPDX-License-Identifier: Apache-2.0

#ifndef _UI_SCREEN_PROCESS_H_
#define _UI_SCREEN_PROCESS_H_

#include "component.h"
#include <stdbool.h>

void ui_screen_render_component(component_t* component);

/*
 * Select which activity we should process next
 * This returns the default screen if there nothing else to process.
 * If the screensaver is active, this returns the screensaver.
 */
component_t* screen_process_get_top_component(void);

/**
 * Wraps `waiting_switch_to_logo()` for the waiting screen.
 */
void screen_process_waiting_switch_to_logo(void);

/**
 * Wraps `waiting_switch_to_lockscreen()` for the waiting screen.
 */
void screen_process_waiting_switch_to_lockscreen(void);

/**
 * Runs the UI once.
 *
 * This function will update the screen (if needed)
 * and process gesture-related events.
 *
 * If `hold_last_frame` is true and there is no active screen component, the waiting screen is not
 * rendered and the existing framebuffer remains visible.
 */
void screen_process(bool hold_last_frame);

#define SCREEN_FRAME_RATE 60

#endif
