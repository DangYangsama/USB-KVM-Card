/* KVM command protocol based on the original firmware by Jancgk. */
#include "CH58x_common.h"
#include "board.h"
#include "kvm.h"
#include "usb_device.h"

enum {
    CMD_KEYBOARD = 1,
    CMD_MOUSE = 2,
    CMD_KEYBOARD_LEDS = 3,
    CMD_RESET = 4,
    CMD_PIXEL = 5,
    CMD_USB_SWITCH = 6,
};

static volatile uint8_t keyboard_leds;
/* Deliberately retain fields not written by the current command. */
static uint8_t reply[KVM_COMMAND_REPORT_SIZE];

static void handle_usb_switch(uint8_t mode)
{
    printf("USB SWITCH: ");
    switch (mode) {
    case USB_SWITCH_DISCONNECTED:
    case USB_SWITCH_CONTROLLER:
    case USB_SWITCH_CONTROLLED:
        board_set_usb_switch(mode);
        printf("%c", '0' + mode);
        break;
    case USB_SWITCH_QUERY:
        reply[0] = CMD_USB_SWITCH;
        reply[KVM_PAYLOAD_OFFSET] = USB_SWITCH_QUERY;
        board_read_usb_switch(&reply[KVM_PAYLOAD_OFFSET + 1]);
        kvm_usb_send_reply(reply);
        printf("3");
        break;
    }
    printf("\r\n");
}

void kvm_handle_command(const uint8_t report[KVM_COMMAND_REPORT_SIZE])
{
    const uint8_t *payload = report + KVM_PAYLOAD_OFFSET;

    switch (report[0]) {
    case CMD_KEYBOARD:
        kvm_usb_send_keyboard(payload);
        break;
    case CMD_MOUSE:
        kvm_usb_send_mouse(payload);
        break;
    case CMD_KEYBOARD_LEDS:
        printf("HIDKeyLightsCode: ");
        reply[0] = CMD_KEYBOARD_LEDS;
        reply[KVM_PAYLOAD_OFFSET] = keyboard_leds;
        kvm_usb_send_reply(reply);
        break;
    case CMD_RESET:
        printf("SYS_ResetExecute: ");
        SYS_ResetExecute();
        break;
    case CMD_PIXEL:
        printf("SET WS2812B: ");
        board_set_pixel(payload);
        break;
    case CMD_USB_SWITCH:
        handle_usb_switch(payload[0]);
        break;
    }
}

void kvm_set_keyboard_leds(uint8_t leds)
{
    keyboard_leds = leds;
    printf("\r\n[%d] ", leds);
    printf("[%s] Num Lock\t", (leds & (1 << 0)) ? "*" : " ");
    printf("[%s] Caps Lock\t", (leds & (1 << 1)) ? "*" : " ");
    printf("[%s] Scroll Lock\r\n", (leds & (1 << 2)) ? "*" : " ");
}