/* KVM command protocol based on the original firmware by Jancgk. */
#include "CH58x_common.h"
#include "board.h"
#include "kvm.h"
#include "led_fx.h"
#include "usb_descriptors.h"
#include "usb_device.h"

enum {
    CMD_KEYBOARD = 1,
    CMD_MOUSE = 2,
    CMD_KEYBOARD_LEDS = 3,
    CMD_RESET = 4,
    CMD_PIXEL = 5,
    CMD_USB_SWITCH = 6,
    CMD_MOUSE_REL = 7,
    CMD_MOUSE_CFG = 8,
};

enum {
    MOUSE_CFG_QUERY = 0x00,
    MOUSE_CFG_SET = 0x01,
    MOUSE_CFG_STATUS = 0x80,
};

static volatile uint8_t keyboard_leds;
/* Deliberately retain fields not written by the current command. */
static uint8_t reply[KVM_COMMAND_REPORT_SIZE];

static void send_mouse_status(void)
{
    uint8_t topology;
    uint8_t flags;
    uint8_t mouse_protocol;
    uint8_t keyboard_protocol;
    bool configured;

    kvm_usb_get_status(&topology, &flags, &mouse_protocol, &keyboard_protocol, &configured);
    reply[0] = CMD_MOUSE_CFG;
    reply[1] = 0;
    reply[2] = MOUSE_CFG_STATUS;
    reply[3] = topology;
    reply[4] = flags;
    reply[5] = mouse_protocol;
    reply[6] = keyboard_protocol;
    reply[7] = configured ? 1 : 0;
    reply[8] = 0;
    reply[9] = 0;
    kvm_usb_send_reply(reply);
}

static void handle_mouse_config(const uint8_t *payload)
{
    switch (payload[0]) {
    case MOUSE_CFG_QUERY:
        send_mouse_status();
        break;
    case MOUSE_CFG_SET:
        kvm_usb_configure(payload[1], payload[2]);
        send_mouse_status();
        printf("MOUSE CFG: topology=%d flags=%d\r\n", payload[1], payload[2]);
        break;
    default:
        break;
    }
}

static void handle_usb_switch(uint8_t mode)
{
    printf("USB SWITCH: ");
    switch (mode) {
    case USB_SWITCH_DISCONNECTED:
    case USB_SWITCH_CONTROLLER:
    case USB_SWITCH_CONTROLLED:
        board_set_usb_switch(mode);
        led_fx_on_usb_switch(mode);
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
        led_fx_on_keyboard(payload);
        break;
    case CMD_MOUSE:
        kvm_usb_send_mouse(payload);
        led_fx_on_mouse_abs(payload);
        break;
    case CMD_MOUSE_REL:
        /* payload = [buttons, dx, dy, wheel, pan, ...]; the firmware sends the first four. */
        kvm_usb_send_mouse_relative(payload);
        led_fx_on_mouse_rel(payload);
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
        led_fx_on_pixel_cmd(payload);
        break;
    case CMD_USB_SWITCH:
        handle_usb_switch(payload[0]);
        break;
    case CMD_MOUSE_CFG:
        handle_mouse_config(payload);
        break;
    }
}

void kvm_poll(void)
{
    kvm_usb_poll();
    /* Both USB interrupts touch the reply endpoint and protocol state. */
    PFIC_DisableIRQ(USB_IRQn);
    PFIC_DisableIRQ(USB2_IRQn);
    const bool protocol_changed = kvm_usb_take_protocol_change();
    if (protocol_changed) {
        send_mouse_status();
    }
    PFIC_EnableIRQ(USB_IRQn);
    PFIC_EnableIRQ(USB2_IRQn);
}

void kvm_set_keyboard_leds(uint8_t leds)
{
    keyboard_leds = leds;
    led_fx_on_kbd_leds(leds);
    printf("\r\n[%d] ", leds);
    printf("[%s] Num Lock\t", (leds & (1 << 0)) ? "*" : " ");
    printf("[%s] Caps Lock\t", (leds & (1 << 1)) ? "*" : " ");
    printf("[%s] Scroll Lock\r\n", (leds & (1 << 2)) ? "*" : " ");
}
