// SPDX-License-Identifier: Apache-2.0

#include "confirm_gesture.h"
#include "../event.h"
#include "../event_handler.h"
#include "ui_images.h"

#include <hardfault.h>
#include <platform/platform_config.h>
#include <screen.h>
#include <touch/gestures.h>
#include <ui/ui_util.h>
#include <util.h>

#include <stdbool.h>
#include <stdint.h>
#include <string.h>

// Divide active_count by SCALE to slow down motion.
#ifdef TESTING
    // At 60 Hz the arrows meet after 88 frames (about 1.5 seconds).
    #define SCALE 7
#else
    #define SCALE 6
#endif

typedef struct {
    bool active_top; // Marker is 'active', i.e., touched
    bool active_bottom; // Marker is 'active', i.e., touched
    bool confirmed; // Confirm event occurred
    uint16_t active_count; // Start at an offset to allow movement on first touch
    uint16_t bottom_arrow_slidein; // from zero to arrow height in scaled steps
    void (*callback)(void* user_data);
    void* user_data;
} confirm_data_t;

bool confirm_gesture_is_active(component_t* component)
{
    confirm_data_t* data = (confirm_data_t*)component->data;
    return data->active_top || data->bottom_arrow_slidein != 0;
}

static void _confirm(confirm_data_t* data)
{
    if (!data->confirmed) {
        if (data->callback) {
            data->callback(data->user_data);
        }
        data->confirmed = true;
    }
}

/**
 * Renders a confirm marker.
 * @param[IN] component The confirm component.
 */
static void _render(component_t* component)
{
    uint8_t arrow_height = 6;
    int16_t x, y0, y1;
    confirm_data_t* data = (confirm_data_t*)component->data;

    // Update active_count
    if (data->active_top && data->active_bottom) {
        data->active_count += UI_ANIMATION_STEP;
    } else {
        data->active_count = MAX(SCALE - 1, data->active_count - SCALE);
    }

    // Update bottom arrow slidein
    if (data->active_top) {
        if (data->bottom_arrow_slidein < arrow_height * SCALE) {
            data->bottom_arrow_slidein += UI_ANIMATION_STEP;
        }
    } else if (data->bottom_arrow_slidein > 0) {
        data->bottom_arrow_slidein -= UI_ANIMATION_STEP;
    }

    // Draw the top arrow
    const uint16_t padding = 1;
    x = SCREEN_WIDTH * 15 / 16 - (arrow_height + arrow_height / 2);
    y0 = padding + data->active_count / SCALE;
    image_arrow(x, y0, arrow_height, ARROW_DOWN);

    // Draw the bottom arrow
    y1 = SCREEN_HEIGHT - padding - data->bottom_arrow_slidein / SCALE - data->active_count / SCALE;
    if (data->bottom_arrow_slidein) {
        image_arrow(x, y1, arrow_height, ARROW_UP);
    }

    // The user confirms when the top and bottom arrows touch
    if (y0 + arrow_height > y1) {
        _confirm(data);
    }
}

/**
 * Event handler.
 * @param[IN] event The event to be handled.
 * @param[IN] component The confirm component.
 */
static void _on_event(const event_t* event, component_t* component)
{
    confirm_data_t* data = (confirm_data_t*)component->data;

    switch (event->id) {
#ifdef TESTING
    // The tickless simulator completes a pinch without rendering the arrow animation.
    case EVENT_LONG_TAP:
        if (data->active_top && data->active_bottom) {
            _confirm(data);
        }
        break;
#endif
    case EVENT_SLIDE_RELEASED:
        if (event->data.source == top_slider) {
            data->active_top = false;
        } else {
            data->active_bottom = false;
        }
        break;
    case EVENT_CONTINUOUS_TAP:
        if (event->data.position > SLIDER_POSITION_TWO_THIRD &&
            event->data.position <= MAX_SLIDER_POS) {
            if (event->data.source == top_slider) {
                data->active_top = true;
            } else {
                data->active_bottom = true;
            }
        }
        break;
    case EVENT_SHORT_TAP:
        if (event->data.source == top_slider) {
            data->active_top = false;
        } else {
            data->active_bottom = false;
        }
        break;
    default:
        break;
    }
}

/********************************** Component Functions **********************************/

/**
 * Collects all component functions.
 */
static component_functions_t _component_functions = {
    .cleanup = ui_util_component_cleanup,
    .render = _render,
    .on_event = _on_event,
};

/********************************** Create Instance **********************************/

/**
 * Creates a confirm_gesture component on the top slider.
 */
component_t* confirm_gesture_create(void (*callback)(void*), void* user_data)
{
    confirm_data_t* data = malloc(sizeof(confirm_data_t));
    if (!data) {
        Abort("Error: malloc confirm_gesture data");
    }
    memset(data, 0, sizeof(confirm_data_t));
    data->active_top = false;
    data->active_bottom = false;
    data->confirmed = false;
    data->active_count = SCALE - 1;
    data->bottom_arrow_slidein = 0;
    data->callback = callback;
    data->user_data = user_data;

    component_t* confirm_gesture = malloc(sizeof(component_t));
    if (!confirm_gesture) {
        Abort("Error: malloc confirm_gesture");
    }
    memset(confirm_gesture, 0, sizeof(component_t));
    confirm_gesture->data = data;
    confirm_gesture->f = &_component_functions;

    return confirm_gesture;
}
