/* KVM command protocol based on the original firmware by Jancgk. */
#include "CH58x_common.h"
#include "board.h"
#include "kvm.h"
#include "led_fx.h"
#include "usb_descriptors.h"
#include "usb_device.h"
#include "usb_switch.h"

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
static volatile bool keyboard_leds_dirty;

static void send_keyboard_leds(void)
{
    uint8_t reply[KVM_COMMAND_REPORT_SIZE] = {0};

    reply[0] = CMD_KEYBOARD_LEDS;
    reply[KVM_PAYLOAD_OFFSET] = keyboard_leds;
    kvm_usb_send_reply(reply);
}

static void send_mouse_status(void)
{
    uint8_t topology;
    uint8_t flags;
    uint8_t mouse_protocol;
    uint8_t keyboard_protocol;
    bool configured;
    uint8_t reply[KVM_COMMAND_REPORT_SIZE] = {0};

    kvm_usb_get_status(&topology, &flags, &mouse_protocol, &keyboard_protocol, &configured);
    reply[0] = CMD_MOUSE_CFG;
    reply[1] = 0;
    reply[2] = MOUSE_CFG_STATUS;
    reply[3] = topology;
    reply[4] = flags;
    reply[5] = mouse_protocol;
    reply[6] = keyboard_protocol;
    reply[7] = configured ? 1 : 0;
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
    /* Stage only in ISR; main-loop usb_switch_poll() performs GPIO and status push. */
    switch (mode) {
    case USB_SWITCH_DISCONNECTED:
    case USB_SWITCH_CONTROLLER:
    case USB_SWITCH_CONTROLLED:
        usb_switch_request(mode);
        break;
    case USB_SWITCH_QUERY:
        usb_switch_request_query();
        break;
    default:
        /* v2 reserved subcommands (e.g. 4=CONFIG) are ignored in v1. */
        break;
    }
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
        keyboard_leds_dirty = false;
        send_keyboard_leds();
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
    usb_switch_poll();
    /* Both USB interrupts touch the reply endpoint and protocol state. */
    PFIC_DisableIRQ(USB_IRQn);
    PFIC_DisableIRQ(USB2_IRQn);
    if (kvm_usb_reply_ready()) {
        if (kvm_usb_take_protocol_change()) {
            send_mouse_status();
        } else if (keyboard_leds_dirty) {
            keyboard_leds_dirty = false;
            send_keyboard_leds();
        } else {
            uint8_t reply[KVM_COMMAND_REPORT_SIZE] = {0};
            if (usb_switch_take_reply(reply)) {
                kvm_usb_send_reply(reply);
            }
        }
    }
    PFIC_EnableIRQ(USB_IRQn);
    PFIC_EnableIRQ(USB2_IRQn);
}

void kvm_set_keyboard_leds(uint8_t leds)
{
    if ((leds & 0x07U) != (keyboard_leds & 0x07U)) {
        keyboard_leds_dirty = true;
    }
    keyboard_leds = leds;
    led_fx_on_kbd_leds(leds);
    printf("\r\n[%d] ", leds);
    printf("[%s] Num Lock\t", (leds & (1 << 0)) ? "*" : " ");
    printf("[%s] Caps Lock\t", (leds & (1 << 1)) ? "*" : " ");
    printf("[%s] Scroll Lock\r\n", (leds & (1 << 2)) ? "*" : " ");
}
