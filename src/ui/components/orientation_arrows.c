// SPDX-License-Identifier: Apache-2.0

#include "orientation_arrows.h"
#include "button.h"
#include "image.h"
#include "ui_images.h"

#include <hardfault.h>
#include <rust/rust.h>
#include <screen.h>
#include <ui/ui_util.h>
#include <util.h>

#include <string.h>

#if !defined(TESTING)
    #include <qtouch.h>
#else
    #include <fake_qtouch.h>
#endif

#define SCALE 2 // Divide `count` by scale to slow down motion
#define COUNT_CHANGE_DIRECTION (SCREEN_WIDTH / 2 + IMAGE_DEFAULT_ARROW_HEIGHT - 2)
#define COUNT_SHOW_TEXT (COUNT_CHANGE_DIRECTION + SCREEN_HEIGHT / 2 + 24)
#define COUNT_READY (COUNT_SHOW_TEXT + SCALE * 12)

/**
 * The orientation data.
 */
typedef struct {
    bool enable_touch;
    uint16_t screen_count;
    void (*done_callback)(bool, void*);
    void* cb_param;
#ifdef TESTING
    void (*on_ready)(void);
#endif
} orientation_data_t;

/**
 * Calls the done callback with the flip flag enabled.
 */
static void _flip(component_t* component)
{
    orientation_data_t* data = (orientation_data_t*)component->parent->data;
    if (data->enable_touch && data->done_callback) {
        data->done_callback(true, data->cb_param);
        data->done_callback = NULL;
    }
}

/**
 * Calls the done callback with the flip flag disabled.
 */
static void _stay(component_t* component)
{
    orientation_data_t* data = (orientation_data_t*)component->parent->data;
    if (data->enable_touch && data->done_callback) {
        data->done_callback(false, data->cb_param);
        data->done_callback = NULL;
    }
}

static void _render_button(component_t* button, bool rotated)
{
    if (rotated) {
        ui_util_component_render_rotated_180(button);
    } else {
        button->f->render(button);
    }
}

static void _render(component_t* component)
{
    orientation_data_t* data = (orientation_data_t*)component->data;
    int16_t x;
    int16_t y;
    int16_t height = IMAGE_DEFAULT_ARROW_HEIGHT;
    int16_t position = data->screen_count / SCALE;
    if (position < COUNT_CHANGE_DIRECTION) {
        // Horizontal motion
        x = position;
        y = SCREEN_HEIGHT / 2 - height;
        image_arrow(x - height + 2, y, height, ARROW_RIGHT);
        image_arrow(SCREEN_WIDTH - x - 2, y, height, ARROW_LEFT);
    } else if (position < COUNT_SHOW_TEXT) {
        // Vertical motion
        x = SCREEN_WIDTH / 2 - height;
        y = position - COUNT_CHANGE_DIRECTION + SCREEN_HEIGHT / 2;
        image_arrow(x, y, height, ARROW_DOWN);
        image_arrow(x, SCREEN_HEIGHT - y - height, height, ARROW_UP);
    } else if (position < COUNT_READY) {
        // Zoom in to rotate arrow
        uint8_t r;
        r =
            MIN(IMAGE_ROTATE_H / 2,
                MAX(0, (position - COUNT_SHOW_TEXT - (12 - IMAGE_ROTATE_H / 2)) / SCALE));
        UG_DrawCircle(SCREEN_WIDTH / 2, SCREEN_HEIGHT / 2, r, screen_front_color);
        // Raise text
        y = (position - COUNT_SHOW_TEXT) / SCALE; // Slower movement
        for (int i = 0; i < 2; i++) {
            component_t* sc = component->sub_components.sub_components[i];
            sc->position.top =
                i ? MIN(0, y - 12) : SCREEN_HEIGHT - sc->dimension.height - MIN(0, y - 12);
            _render_button(sc, i);
        }
    } else {
        // Render sub-components
        uint8_t bounce = 5;
        int16_t period = 512;
        for (int i = 0; i < 2; i++) {
            // Calculate bounce position
            y = ((data->screen_count - period / 4) % period) - (i ? 0 : period / 2);
            if (y > bounce * SCALE * 4 || y < 0) {
                // No bounce
                y = 0;
            } else if (y > bounce * SCALE * 2) {
                y = bounce * SCALE * 4 - y;
            } else if (y > 0) {
                // y = y;
            }
            y = y / SCALE / 4;
            // Bounce text
            component_t* sc = component->sub_components.sub_components[i];
            sc->position.top = i ? y : SCREEN_HEIGHT - sc->dimension.height - y;
            _render_button(sc, i);
        }
        if ((data->screen_count - period / 4) % period < period / 2) {
            component_t* sc_rotate = component->sub_components.sub_components[2];
            sc_rotate->f->render(sc_rotate);
        } else {
            component_t* sc_rotate = component->sub_components.sub_components[2];
            ui_util_component_render_rotated_180(sc_rotate);
        }
        data->enable_touch = true;
#ifdef TESTING
        if (data->on_ready) {
            data->on_ready();
            data->on_ready = NULL;
        }
#endif
    }
    qtouch_force_calibrate();
    // Sample the roughly 300-step intro over 2.5 seconds at 60 Hz in the simulator.
    data->screen_count += UI_ANIMATION_STEP;
}

/********************************** Component Functions **********************************/

/**
 * Collects all component functions.
 */
static component_functions_t _component_functions = {
    .cleanup = ui_util_component_cleanup,
    .render = _render,
    .on_event = NULL,
};

/********************************** Create Instance **********************************/

component_t* orientation_arrows_create(void (*done_callback)(bool, void*), void* cb_param)
{
    component_t* orientation = malloc(sizeof(component_t));
    if (!orientation) {
        Abort("Error: malloc orientation");
    }
    orientation_data_t* data = malloc(sizeof(orientation_data_t));
    if (!data) {
        Abort("Error: malloc orientation data");
    }
    memset(data, 0, sizeof(orientation_data_t));
    memset(orientation, 0, sizeof(component_t));

    data->done_callback = done_callback;
    data->cb_param = cb_param;
    data->screen_count = 0;
    data->enable_touch = false;

    orientation->data = data;
    orientation->f = &_component_functions;
    orientation->dimension.width = SCREEN_WIDTH;
    orientation->dimension.height = SCREEN_HEIGHT;
    orientation->position.top = 0;
    orientation->position.left = 0;

    char text[32] = {0};
    rust_i18n_translate_copy("Tap this side", text, sizeof(text));
    component_t* button_bottom = button_create_wide(text, bottom_slider, _stay, orientation);
    component_t* button_top = button_create_wide(text, top_slider, _flip, orientation);
    component_t* rotate = image_create(
        IMAGE_ROTATE, sizeof(IMAGE_ROTATE), IMAGE_ROTATE_W, IMAGE_ROTATE_H, CENTER, orientation);

    // Order/presence is important and affects rendering `sc->f->render(sc)`;
    ui_util_add_sub_component(orientation, button_bottom);
    ui_util_add_sub_component(orientation, button_top);
    ui_util_add_sub_component(orientation, rotate);

    return orientation;
}

#ifdef TESTING
void orientation_arrows_configure_simulator(
    component_t* component,
    bool skip_animation,
    void (*on_ready)(void))
{
    orientation_data_t* data = (orientation_data_t*)component->data;
    if (skip_animation) {
        data->screen_count = COUNT_READY * SCALE;
    }
    data->on_ready = on_ready;
}
#endif
