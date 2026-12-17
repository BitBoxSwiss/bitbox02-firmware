// SPDX-License-Identifier: Apache-2.0

#include <setjmp.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <cmocka.h>

#include <touch/gestures.h>
#include <ui/components/confirm.h>
#include <ui/components/confirm_gesture.h>
#include <ui/components/image.h>
#include <ui/components/info_centered.h>
#include <ui/components/keyboard_switch.h>
#include <ui/components/label.h>
#include <ui/components/left_arrow.h>
#include <ui/components/right_arrow.h>
#include <ui/components/screensaver.h>
#include <ui/components/status.h>
#include <ui/fonts/regular_fonts.h>
#include <ui/screen_process.h>
#include <ui/ugui/ugui.h>
#include <ui/ui_util.h>

#include "fake_component.h"
#include "mock_qtouch.h"

static UG_GUI gui;

static void _set_pixel(UG_S16 x, UG_S16 y, UG_COLOR color)
{
    (void)x;
    (void)y;
    (void)color;
}

static int _setup(void** state)
{
    (void)state;
    UG_Init(&gui, _set_pixel, &font_regular_11, 128, 64);
    return 0;
}

static void _cb(void* user_data)
{
    (void)user_data;
}

static void _ks_cb(keyboard_mode_t mode, void* user_data)
{
    (void)mode;
    (void)user_data;
}

static void assert_ui_component_functions(component_t* component)
{
    assert_non_null(component->f->render);
    assert_non_null(component->f->cleanup);
}

static void test_ui_components_label(void** state)
{
    assert_true(label_fits_width("Test", &font_regular_11, 128));
    assert_true(label_fits_width("11111111111111111 BNB", &font_regular_9, 128));
    assert_false(
        label_fits_width("This label is much wider than the screen", &font_regular_9, 128));

    component_t* mock_component = fake_component_create();

    component_t* label = label_create("Test", NULL, CENTER, mock_component);
    assert_non_null(label);
    assert_ui_component_functions(label);
    label->f->cleanup(label);

    mock_component->f->cleanup(mock_component);
}

static void test_ui_components_right_arrow(void** state)
{
    component_t* mock_component = fake_component_create();

    component_t* right_arrow = right_arrow_create(top_slider, mock_component, _cb, NULL);
    assert_non_null(right_arrow);
    assert_ui_component_functions(right_arrow);
    right_arrow->f->cleanup(right_arrow);

    mock_component->f->cleanup(mock_component);
}

static void test_ui_components_left_arrow(void** state)
{
    component_t* mock_component = fake_component_create();

    component_t* left_arrow = left_arrow_create(top_slider, mock_component, _cb, NULL);
    assert_non_null(left_arrow);
    assert_ui_component_functions(left_arrow);
    left_arrow->f->cleanup(left_arrow);

    mock_component->f->cleanup(mock_component);
}

static void test_ui_components_image(void** state)
{
    const unsigned char logo_bytes[] = {
        0x00, 0xc0, 0x3f, 0xff, 0x80, 0x00, 0x60, 0x3f, 0xff, 0xc0, 0x00, 0x78, 0x00, 0x00, 0x60,
        0x00, 0xff, 0x00, 0x00, 0x30, 0x00, 0x7f, 0x80, 0x00, 0x18, 0x00, 0xff, 0xf0, 0x00, 0x0c,
        0x00, 0x7f, 0xf8, 0x00, 0x06, 0x00, 0x7f, 0xfe, 0x00, 0x03, 0x00, 0xff, 0xff, 0xc0, 0x01,
        0x80, 0x7f, 0xff, 0xe0, 0x00, 0xc0, 0x00, 0x30, 0x00, 0x00, 0x60, 0x00, 0x18, 0x00, 0x00,
        0x30, 0x00, 0x0c, 0x00, 0x00, 0x18, 0x00, 0x06, 0x00, 0x00, 0x0c, 0x00, 0x03, 0x00, 0x00,
        0x0e, 0x00, 0x01, 0x80, 0x07, 0xff, 0xff, 0x00, 0xc0, 0x03, 0xff, 0xff, 0x80, 0x60, 0x00,
        0x7f, 0xff, 0x00, 0x30, 0x00, 0x1f, 0xff, 0x00, 0x18, 0x00, 0x07, 0xff, 0x80, 0x0c, 0x00,
        0x01, 0xff, 0x00, 0x06, 0x00, 0x00, 0xff, 0x80, 0x03, 0x00, 0x00, 0x1f, 0x00, 0x01, 0xff,
        0xfc, 0x03, 0x00, 0x00, 0xff, 0xfe, 0x01, 0x80, 0x00};

    component_t* mock_component = fake_component_create();

    component_t* image =
        image_create(logo_bytes, sizeof(logo_bytes), 41, 25, CENTER, mock_component);
    assert_non_null(image);
    assert_ui_component_functions(image);
    image->f->cleanup(image);

    mock_component->f->cleanup(mock_component);
}

static void confirm_callback(bool result, void* param)
{
    (void)param;
    (void)result;
}

static void test_ui_components_confirm(void** state)
{
    const confirm_params_t params = {
        .title = "Is the Code correct?",
        .body = "CODE",
        .font = &font_monogram_16,
    };
    component_t* confirm = confirm_create(&params, confirm_callback, NULL);
    assert_non_null(confirm);
    assert_ui_component_functions(confirm);
    confirm->f->cleanup(confirm);
}

static void test_ui_components_info_centered(void** state)
{
    component_t* info_centered = info_centered_create("Some info", NULL);
    assert_non_null(info_centered);
    assert_ui_component_functions(info_centered);
    info_centered->f->cleanup(info_centered);
}

static void test_ui_components_keyboard_switch(void** state)
{
    component_t* mock_component = fake_component_create();

    component_t* keyboard_switch =
        keyboard_switch_create(true, false, mock_component, _ks_cb, NULL);
    assert_non_null(keyboard_switch);
    assert_ui_component_functions(keyboard_switch);
    keyboard_switch->f->cleanup(keyboard_switch);

    mock_component->f->cleanup(mock_component);
}

static void test_ui_components_status(void** state)
{
    component_t* status = status_create("Password created", true);
    assert_non_null(status);
    assert_ui_component_functions(status);
    status->f->cleanup(status);
}

static void test_screensaver_motion(void** state)
{
    component_t* saver = screensaver_create();
    component_t* image = saver->sub_components.sub_components[0];
    for (int i = 0; i < SCREEN_FRAME_RATE; i++) {
        int left = image->position.left;
        int top = image->position.top;
        saver->f->render(saver);
        int step = i % 2;
        assert_int_equal(image->position.left, left + step);
        assert_true(image->position.top == top + step || image->position.top == top - step);
    }
    assert_int_equal(image->position.left + image->dimension.width, 0);
    saver->f->cleanup(saver);
}

static void _confirm(void* user_data)
{
    unsigned* confirmations = user_data;
    (*confirmations)++;
}

static void test_confirm_gesture(void** state)
{
    unsigned confirmations = 0;
    component_t* gesture = confirm_gesture_create(_confirm, &confirmations);
    event_t tap = {
        .id = EVENT_CONTINUOUS_TAP,
        .data = {.source = top_slider, .position = MAX_SLIDER_POS},
    };
    gesture->f->on_event(&tap, gesture);
    for (int i = 0; i < SCREEN_FRAME_RATE; i++) {
        gesture->f->render(gesture);
    }
    tap.data.source = bottom_slider;
    gesture->f->on_event(&tap, gesture);
    for (int i = 0; i < SCREEN_FRAME_RATE; i++) {
        gesture->f->render(gesture);
    }
    assert_int_equal(confirmations, 0);
    gesture->f->render(gesture);
    gesture->f->render(gesture);
    assert_int_equal(confirmations, 1);
    gesture->f->cleanup(gesture);
}

int main(void)
{
    const struct CMUnitTest tests[] = {
        cmocka_unit_test(test_ui_components_label),
        cmocka_unit_test(test_ui_components_right_arrow),
        cmocka_unit_test(test_ui_components_left_arrow),
        cmocka_unit_test(test_ui_components_image),
        cmocka_unit_test(test_ui_components_info_centered),
        cmocka_unit_test(test_ui_components_keyboard_switch),
        cmocka_unit_test(test_ui_components_status),
        cmocka_unit_test(test_screensaver_motion),
        cmocka_unit_test(test_confirm_gesture),
        cmocka_unit_test(test_ui_components_confirm)};

    return cmocka_run_group_tests(tests, _setup, NULL);
}
