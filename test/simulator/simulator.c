// SPDX-License-Identifier: Apache-2.0

#include "hww.h"
#include "memory/bitbox02_smarteeprom.h"
#include "ui/event_handler.h"
#include "ui/fonts/regular_fonts.h"
#include "ui/screen_process.h"
#include "ui/screen_stack.h"
#include "usb/usb_packet.h"
#include "usb/usb_processing.h"
#include <fake_memory.h>
#include <fcntl.h>
#include <memory/memory.h>
#include <memory/memory_shared.h>
#include <random.h>
#include <rust/rust.h>
#include <sd.h>
#include <stdio.h>
#include <unistd.h>
#include <version.h>

#include <getopt.h>
#include <netdb.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <sys/socket.h>

static const char* _simulator_version = "1.0.0";

#define BUFFER_SIZE 1024

int data_len;
int commfd;

static volatile sig_atomic_t quitting = false;
static volatile sig_atomic_t hangup = false;
static int sockfd;
static bool quiet;

static void __attribute__((format(printf, 1, 2))) _info(const char* fmt, ...)
{
    if (!quiet) {
        va_list args;
        va_start(args, fmt);
        vfprintf(stderr, fmt, args);
        va_end(args);
    }
}

static int get_usb_message_socket(uint8_t* input)
{
    return read(commfd, input, USB_HID_REPORT_OUT_SIZE);
}

static void send_usb_message_socket(RustUsbReportQueue* hww_queue)
{
    uint8_t data[USB_REPORT_SIZE];
    while (rust_usb_report_queue_pull(hww_queue, data)) {
        data_len = 256 * (int)data[5] + (int)data[6];
        if (!write(commfd, data, USB_HID_REPORT_OUT_SIZE)) {
            perror("ERROR, could not write to socket");
            exit(1);
        }
    }
}

static void _set_pixel(UG_S16 x, UG_S16 y, UG_COLOR color)
{
    (void)x;
    (void)y;
    (void)color;
}

static void _respond_to_prompts(void)
{
    // The C simulator accepts prompts with an empty password. Drive the real
    // controls, bounding the work per report if a screen needs other input.
    for (unsigned i = 0; i < 256 && ui_screen_stack_top() != NULL; i++) {
        const uint8_t bottom = rust_simulator_next_bottom_tap();
        event_t event = {
            .id = EVENT_SHORT_TAP,
            .data = {
                .source = bottom ? bottom_slider : top_slider, .position = bottom ? bottom : 210}};
        emit_event(&event);
        if (!bottom) {
            event.id = EVENT_CONTINUOUS_TAP;
            event.data.position = 255;
            emit_event(&event);
            event.data.source = bottom_slider;
            emit_event(&event);
        }
        screen_process(true);
        rust_async_usb_spin();
    }
    ui_screen_stack_cleanup();
}

static void simulate_firmware_execution(const uint8_t* input)
{
    USB_FRAME frame;
    memcpy(&frame, input, sizeof(frame));
    usb_packet_process(&frame);
    rust_async_usb_spin();
    usb_processing_process(usb_processing_hww());
    _respond_to_prompts();
}

static void _quit_handler(int signum)
{
    (void)signum;
    quitting = true;
}

static void _hup_handler(int signum)
{
    (void)signum;
    hangup = true;
}

int main(int argc, char* argv[])
{
    struct sigaction psa;
    memset(&psa, 0, sizeof(struct sigaction));
    psa.sa_handler = _quit_handler;
    sigaction(SIGINT, &psa, NULL);
    sigaction(SIGTERM, &psa, NULL);
    psa.sa_handler = _hup_handler;
    sigaction(SIGHUP, &psa, NULL);
    //  Default port number
    int portno = 15423;

    struct option long_options[] = {
        {"port", required_argument, 0, 'p'},
        {"version", no_argument, 0, 'v'},
        {"quiet", no_argument, 0, 'q'},
        {0, 0, 0, 0}};

    int opt;
    while ((opt = getopt_long(argc, argv, "", long_options, NULL)) != -1) {
        switch (opt) {
        case 'p':
            portno = atoi(optarg);
            break;
        case 'q':
            quiet = true;
            break;
        case 'v':
            printf(
                "bitbox02-multi-%s-simulator%s-linux-amd64\n",
                DIGITAL_BITBOX_VERSION_SHORT,
                _simulator_version);
            return 0;
        default:
            fprintf(stderr, "Usage: %s [--port <port number>] [--quiet] [--version]\n", argv[0]);
            return 1;
        }
    }

    rust_simulator_init_screen_log(quiet);
    UG_GUI gui;
    UG_Init(&gui, _set_pixel, &font_regular_11, SCREEN_WIDTH, SCREEN_HEIGHT);

    // BitBox02 simulation initialization
    RustUsbReportQueue* hww_queue = rust_usb_report_queue_init();
    if (hww_queue == NULL) {
        perror("ERROR, could not allocate HWW queue");
        return 1;
    }
    usb_processing_init(hww_queue);
    _info("USB setup success\n");

    hww_setup();
    _info("HWW setup success\n");

    bool sd_success = sd_format();
    _info("Sd card setup %s\n", sd_success ? "success" : "failed");
    if (!sd_success) {
        perror("ERROR, sd card setup failed");
        return 1;
    }

    fake_memory_factoryreset();
    memory_interface_functions_t ifs = {
        .random_32_bytes = random_32_bytes_mcu,
    };
    bool memory_success = memory_setup(&ifs);
    _info("Memory setup %s\n", memory_success ? "success" : "failed");
    if (!memory_success) {
        perror("ERROR, memory setup failed");
        return 1;
    }
    if (!fake_memory_nova()) {
        fprintf(stderr, "fake_memory_nova failed\n");
        return 1;
    }

    smarteeprom_bb02_config();
    bitbox02_smarteeprom_init();

    // Establish socket connection with client
    sockfd = socket(AF_INET, SOCK_STREAM, 0);
    if (sockfd < 0) {
        perror("ERROR opening socket");
        return 1;
    }
    struct sockaddr_in serv_addr;
    serv_addr.sin_family = AF_INET;
    serv_addr.sin_addr.s_addr = INADDR_ANY;
    serv_addr.sin_port = htons(portno);
    socklen_t serv_addr_len = sizeof(serv_addr);
    if (bind(sockfd, (struct sockaddr*)&serv_addr, serv_addr_len) < 0) {
        perror("ERROR binding socket");
        return 1;
    }
    if (listen(sockfd, 50) < 0) {
        perror("ERROR listening on socket");
        return 1;
    }

    _info("Listening on port %d\n", portno);

    while (1) {
        commfd = accept(sockfd, (struct sockaddr*)&serv_addr, &serv_addr_len);
        if (commfd < 0) {
            if (quitting) {
                _info("\nGot signal, exiting\n");
                break;
            }
            perror("accept");
            break;
        }
        _info("Socket connection setup success\n");

        // BitBox02 firmware loop
        uint8_t input[BUFFER_SIZE];
        int temp_len;
        while (1) {
            // Simulator polls for USB messages from client and then processes them
            if (get_usb_message_socket(input) < 1) {
                if (quitting) {
                    _info("\nGot term/int signal, exiting\n");
                    // Using LINGER we force a TCP RST instead of graceful shutdown. Without this
                    // trick the port keeps being bound for 10s of seconds after the application has
                    // died, hindering future executions.
                    struct linger sol = {.l_onoff = 1, .l_linger = 0};
                    int res = setsockopt(commfd, SOL_SOCKET, SO_LINGER, &sol, sizeof(sol));
                    if (res) {
                        perror("setsockopt");
                    }
                    shutdown(commfd, SHUT_RDWR);
                    uint8_t buf[1024];
                    while (read(commfd, buf, sizeof(buf)) > 0);
                    close(commfd);
                    goto after_main_loop;
                }
                if (hangup) {
                    hangup = false;
                    _info("\nGot hangup signal, disconnecting\n");
                    shutdown(commfd, SHUT_RDWR);
                    uint8_t buf[1024];
                    while (read(commfd, buf, sizeof(buf)) > 0);
                    close(commfd);
                }
                break;
            }
            simulate_firmware_execution(input);

            // If the USB message to be sent from firmware is bigger than one packet,
            // then the simulator sends the message in multiple packets. Packets use
            // HID format, just like the real USB messages.
            temp_len = data_len - (USB_HID_REPORT_OUT_SIZE - 7);
            while (temp_len > 0) {
                // When USB message processing function is called without a new
                // input, then it does not consume any packets but it still calls
                // the send function to send further USB messages
                usb_processing_process(usb_processing_hww());
                send_usb_message_socket(hww_queue);
                temp_len -= (USB_HID_REPORT_OUT_SIZE - 5);
            }
            send_usb_message_socket(hww_queue);
        }
        close(commfd);
        _info("Socket connection closed\n");
        _info("Waiting for new clients, CTRL+C to shut down the simulator\n");
    }
after_main_loop:
    close(sockfd);
    rust_usb_report_queue_free(hww_queue);
    return 0;
}
