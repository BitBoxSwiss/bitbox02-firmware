// SPDX-License-Identifier: Apache-2.0

#include "screen_process.h"
#include "screen_stack.h"
#include <hardfault.h>
#include <screen.h>
#include <touch/gestures.h>
#include <ui/components/waiting.h>
#include <ui/screen_saver.h>
#ifndef TESTING
    #include "frame_clock.h"
    #include <driver_init.h>
#endif

void ui_screen_render_component(component_t* component)
{
    screen_clear();
    component->position.left = 0;
    component->position.top = 0;
    component->f->render(component);
}

static component_t* _get_waiting_screen(void)
{
    static component_t* waiting_screen = NULL;
    if (waiting_screen == NULL) {
        waiting_screen = waiting_create();
        if (waiting_screen == NULL) {
            Abort("Could not create\nwaiting screen");
        }
    }
    return waiting_screen;
}

void screen_process_waiting_switch_to_logo(void)
{
    waiting_switch_to_logo(_get_waiting_screen());
}

void screen_process_waiting_switch_to_lockscreen(void)
{
    waiting_switch_to_lockscreen(_get_waiting_screen());
}

component_t* screen_process_get_top_component(void)
{
    component_t* saver = screen_saver_get();
    if (saver != NULL) {
        return saver;
    }

    component_t* result = ui_screen_stack_top();
    if (!result) {
        return _get_waiting_screen();
    }
    return result;
}

#ifndef TESTING
/**
 * Detects if the screen component being displayed has changed
 * since the last time this function was called.
 * This stores the last observed component into a global.
 *
 * @param[in] current_component Current on-screen component.
 */
static bool _screen_has_changed(const component_t* current_component)
{
    static const component_t* last_observed_comp = NULL;
    if (last_observed_comp != current_component) {
        last_observed_comp = current_component;
        return true;
    }
    return false;
}
#endif

void screen_process(bool hold_last_frame)
{
#ifdef TESTING
    // The simulator calls screen_process once per frame.
    bool draw = true;
#else
    static uint32_t last_frame = UINT32_MAX;
    const volatile struct timer_descriptor* timer = &TIMER_0;
    bool draw = screen_frame_due(&last_frame, timer->time);
#endif
    if (draw) {
        screen_saver_process();
    }

    if (hold_last_frame && screen_saver_get() == NULL && ui_screen_stack_top() == NULL) {
#ifndef TESTING
        // The previous component may be cleaned up and its address reused for the next component.
        // Forget it so gesture detection is reset when the next component appears.
        (void)_screen_has_changed(NULL);
#endif
        ui_screen_stack_cleanup();
        return;
    }

    component_t* component = screen_process_get_top_component();
    if (draw) {
        ui_screen_render_component(component);
        (void)screen_present();
    }

#ifndef TESTING
    /*
     * If we have changed activity, the gestures
     * detection must start over.
     */
    bool screen_new = _screen_has_changed(component);
    gestures_detect(screen_new, component->emit_without_release);
#endif

    ui_screen_stack_cleanup();
}
