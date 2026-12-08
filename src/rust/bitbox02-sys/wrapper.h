// SPDX-License-Identifier: Apache-2.0

#include <stdint.h>

#include <da14531/da14531.h>
#include <da14531/da14531_handler.h>
#include <da14531/da14531_protocol.h>
#include <platform/async_i2c.h>
#include <platform/async_timer.h>
#include <flags.h>
#include <hww.h>
#include <memory/bitbox02_smarteeprom.h>
#include <memory/memory.h>
#include <memory/memory_shared.h>
#include <memory/memory_spi.h>
#include <memory/smarteeprom.h>
#include <memory/spi_mem.h>
#include <platform/driver_init.h>
#include <platform/platform_init.h>
#include <random.h>
#include <reset.h>
#include <screen.h>
#include <sd.h>
#include <system.h>
#include <time.h>
#include <u2f.h>
#include <u2f/u2f_packet.h>
#include <uart.h>
#include <ui/components/confirm.h>
#include <ui/components/confirm_swap.h>
#include <ui/components/confirm_transaction.h>
#include <ui/components/empty.h>
#include <ui/components/info_centered.h>
#include <ui/components/label.h>
#include <ui/components/menu.h>
#include <ui/components/orientation_arrows.h>
#include <ui/components/progress.h>
#include <ui/components/sdcard.h>
#include <ui/components/status.h>
#include <ui/components/trinary_choice.h>
#include <ui/components/trinary_input_string.h>
#include <ui/components/unlock_animation.h>
#include <ui/fonts/monogram_16.h>
#include <ui/fonts/password_12.h>
#include <ui/fonts/regular_11.h>
#include <ui/fonts/regular_9.h>
#include <ui/oled/oled.h>
#include <ui/screen_process.h>
#include <ui/screen_saver.h>
#include <ui/screen_stack.h>
#include <ui/ugui/ugui.h>
#include <usb/class/hid/hww/hid_hww.h>
#include <usb/class/hid/u2f/hid_u2f.h>
#include <usb/usb.h>
#include <usb/usb_packet.h>
#include <usb/usb_processing.h>
#include <util.h>
#include <utils_ringbuffer.h>

static const uintptr_t BITBOX02_FLASH_BOOT_START = FLASH_BOOT_START;
static const uintptr_t BITBOX02_FLASH_BOOT_LEN = FLASH_BOOT_LEN;

#if defined(TESTING)
    #include <fake_memory.h>
    #include <touch/gestures.h>
    #include <ui/event.h>
    #include <ui/event_handler.h>
#endif

#if !defined(TESTING)
    #include <hal_delay.h>
#else
void delay_us(const uint16_t us);
void delay_ms(const uint16_t ms);
#endif
