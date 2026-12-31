// SPDX-License-Identifier: Apache-2.0

#include "demo.h"

#include <screen.h>
#include <ui/fonts/regular_fonts.h>
#include <ui/screen_process.h>
#include <util.h>

#include <stdio.h>
#include <stdlib.h>

#ifndef TESTING
    #include <driver_init.h>
    #include <hpl_rtc_config.h>
    #include <peripheral_clk_config.h>
#endif

#define DEMO_FRAMES (10 * SCREEN_FRAME_RATE)

static int _bend(int frame)
{
    const int t = frame % 150 - 75;
    const int bend = 28 * (75 * 75 - t * t) / (75 * 75);
    return frame % 300 < 150 ? bend : -bend;
}

static void _draw_sky(int frame, int bend)
{
    static const uint8_t peaks[] = {7, 11, 6, 8, 3, 5, 2, 1, 3, 6, 4, 10, 7, 13, 6, 4};
    for (int i = 0; i < 24; i++) {
        int x = (i * 53 + 128 + bend / 3) % 128;
        int y = 2 + (i * i * 7 + i * 3) % 19;
        UG_DrawPixel(x, y, C_WHITE);
        if ((frame + i * 37) % 180 < 12) {
            UG_DrawLine(x - 1, y, x + 1, y, C_WHITE);
            UG_DrawLine(x, y - 1, x, y + 1, C_WHITE);
        }
    }
    int comet = (frame + 40) % 200;
    if (comet < 80) {
        int x = 132 - comet * 2;
        int y = 1 + comet / 4;
        UG_DrawLine(x, y, x + 13, y - 2, C_WHITE);
        UG_DrawPixel(x, y + 1, C_WHITE);
    }
    int sun = 64 + bend / 3;
    int height = 16 + frame * 3 / SCREEN_FRAME_RATE;
    static const uint8_t radius[] = {14, 14, 14, 14, 13, 13, 13, 12, 11, 11, 10, 9, 7, 5, 3};
    for (int y = -14; y <= 14 && height + y < 30; y++) {
        int r = radius[abs(y)];
        UG_COLOR color = y >= -2 && (y + 2) % 3 == 0 ? C_BLACK : C_WHITE;
        UG_DrawLine(sun - r, height + y, sun + r, height + y, color);
    }
    for (int x = 0; x < SCREEN_WIDTH; x++) {
        int u = (x + 128 - bend / 2) % 128;
        int peak = (peaks[u / 8] * (8 - u % 8) + peaks[(u / 8 + 1) % 16] * (u % 8)) / 8;
        int y = 30 - peak;
        UG_DrawLine(x, y - 1, x, 30, C_BLACK);
        UG_DrawPixel(x, y, C_WHITE);
        if (peak > 5 && u % 8 < 4) {
            UG_DrawPixel(x, y + 2 + u % 8, C_WHITE);
        }
    }
    UG_DrawLine(0, 30, 127, 30, C_WHITE);
}

static int _road_center(int bend, int row)
{
    return 64 + bend * (33 - row) * (33 - row) / (33 * 33);
}

static void _draw_road(int frame, int bend)
{
    for (int row = 1; row <= 33; row++) {
        int y = 30 + row;
        int center = _road_center(bend, row);
        int width = 4 + row * 2;
        int depth = 2100 / (row + 2) + frame * 3;
        for (int side = -1; side <= 1; side += 2) {
            int edge = center + side * width;
            UG_DrawLine(edge, y, edge + side, y, C_WHITE);
            if (depth % 36 < 18) {
                UG_DrawLine(edge + 3 * side, y, edge + (3 + row / 6) * side, y, C_WHITE);
            }
            if (depth % 64 < 30) {
                int lane = center + side * (width / 3);
                UG_DrawLine(lane, y, lane + side * (row / 15), y, C_WHITE);
            }
        }
    }
    for (int z = 400 - frame * 3 % 80; z > 0; z -= 80) {
        int row = 2100 / z - 2;
        if (row > 26) {
            continue;
        }
        for (int side = -1; side <= 1; side += 2) {
            int x = _road_center(bend, row) + side * (6 + row * 3);
            UG_DrawLine(x, 30 + row / 2, x, 30 + row, C_WHITE);
            UG_FillFrame(x - row / 8, 30 + row / 4, x + row / 8, 30 + row / 2, C_WHITE);
        }
    }
}

static void _draw_car(int x, int y)
{
    static const char car[][32] = {
        "         #############         ",
        "        ##           ##        ",
        "       ##  #########  ##       ",
        "   ## ##               ## ##   ",
        "   #### ############### ####   ",
        "  ###########################  ",
        " ##                         ## ",
        " # ### ###    ###    ### ### # ",
        " # ### ###           ### ### # ",
        " ##         #######         ## ",
        "  ###########################  ",
        "  ###  ##             ##  ###  ",
        "  ###                     ###  ",
    };
    for (int row = 0; row < 13; row++) {
        for (int col = 0; col < 31; col++) {
            UG_DrawPixel(x + col - 15, y + row, car[row][col] == '#' ? C_WHITE : C_BLACK);
        }
    }
}

static void _draw_drive(int frame)
{
    int bend = _bend(frame);
    _draw_sky(frame, bend);
    _draw_road(frame, bend);
    _draw_car(64 + _bend(frame + 12) / 2, 46 + (frame % 16 < 3));
    int bars = 32 - 2 * MIN(frame, DEMO_FRAMES - 1 - frame);
    if (bars > 0) {
        UG_FillFrame(0, 0, 127, bars - 1, C_BLACK);
        UG_FillFrame(0, 64 - bars, 127, 63, C_BLACK);
    }
}

static void _draw_text(int frame)
{
    static const char* const lines[] = {
        "21:04  Leaving the city lights",
        "21:19  Across Silver Bridge",
        "21:32  Last fuel for 120 km",
        "21:48  Headlights in the fog",
        "22:01  Tunnel 7, lights on",
        "22:15  Climbing to 2,045 m",
        "22:36  Frost on the roadside",
        "22:43  Summit under stars",
        "22:57  A meteor to the west",
        "23:12  Down the switchbacks",
        "23:29  Radio tuned to 98.6",
        "23:40  A fox crosses the road",
        "00:08  First sight of the sea",
        "00:24  A lighthouse flashes",
        "00:41  Waves below the cliff",
        "00:59  Back to the city lights",
    };
    int height = font_regular_9.line_height;
    int line = frame / height;
    for (int y = 10 - frame % height; y < SCREEN_HEIGHT; y += height) {
        UG_PutStringNoBreak(1, y, lines[line++ % (sizeof(lines) / sizeof(lines[0]))]);
    }
}

static void _draw_stats(const char* stats)
{
    UG_FillFrame(0, 0, SCREEN_WIDTH - 1, 9, C_WHITE);
    UG_SetForecolor(C_BLACK);
    UG_PutStringNoBreakCenter(0, 1, SCREEN_WIDTH, stats[0] ? stats : "--.- FPS    DRAW --.- ms");
    UG_SetForecolor(C_WHITE);
}

bool demo_render(demo_t* data)
{
    const int demo_frame = data->frame;
    if (demo_frame >= 2 * DEMO_FRAMES) {
        return false;
    }
    const bool text = demo_frame >= DEMO_FRAMES;
    const int frame = demo_frame % DEMO_FRAMES;
#ifndef TESTING
    const volatile struct timer_descriptor* timer = &TIMER_0;
    const uint32_t now = timer->time;
    const uint32_t completed = screen_completed_frames();
    const uint32_t tick_cycles = CONF_RTC_COMP_VAL + 1;
    if (frame == 0) {
        *data = (demo_t){
            .frame = demo_frame,
            .start = now,
            .sample_start = now,
            .completed = completed,
        };
    }
    if (text && (now - data->start) * tick_cycles >= 10 * CONF_GCLK_RTC_FREQUENCY) {
        data->frame = 2 * DEMO_FRAMES;
        return false;
    }
    const uint32_t elapsed = (now - data->sample_start) * tick_cycles;
    if (elapsed >= CONF_GCLK_RTC_FREQUENCY) {
        const unsigned fps_tenths =
            ((completed - data->completed) * 10 * CONF_GCLK_RTC_FREQUENCY + elapsed / 2) / elapsed;
        const uint32_t cycles_per_tenth_ms = CONF_CPU_FREQUENCY / 10000;
        const unsigned ms_tenths =
            (data->draw_cycles / data->draws + cycles_per_tenth_ms / 2) / cycles_per_tenth_ms;
        char draw[16] = "--.-";
        if (data->draw_cycles != 0) {
            snprintf(draw, sizeof(draw), "%u.%u", ms_tenths / 10, ms_tenths % 10);
        }
        snprintf(
            data->stats,
            sizeof(data->stats),
            "%u.%u FPS    DRAW %s ms",
            fps_tenths / 10,
            fps_tenths % 10,
            draw);
        util_log("%s demo %s", text ? "Text" : "Drive", data->stats);
        data->sample_start = now;
        data->completed = completed;
        data->draw_cycles = 0;
        data->draws = 0;
    }
    // Sample CPU cycles without resetting a debugger's running counter.
    const uint32_t trace = CoreDebug->DEMCR;
    CoreDebug->DEMCR |= CoreDebug_DEMCR_TRCENA_Msk;
    const uint32_t ctrl = DWT->CTRL;
    DWT->CTRL |= DWT_CTRL_CYCCNTENA_Msk;
    const uint32_t before = DWT->CYCCNT;
#endif
    UG_FontSelect(&font_regular_9);
    UG_FontSetHSpace(0);
    if (text) {
        _draw_text(frame);
    } else {
        _draw_drive(frame);
    }
    _draw_stats(data->stats);
    UG_FontSetHSpace(1);
    UG_FontSelect(&font_regular_11);
#ifndef TESTING
    data->draw_cycles += DWT->CYCCNT - before;
    data->draws++;
    DWT->CTRL = ctrl;
    CoreDebug->DEMCR = trace;
#endif
    data->frame++;
    return true;
}
