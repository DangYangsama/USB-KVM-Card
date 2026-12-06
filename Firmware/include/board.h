#ifndef KVM_BOARD_H
#define KVM_BOARD_H

#include <stdint.h>

enum {
    USB_SWITCH_DISCONNECTED = 0,
    USB_SWITCH_CONTROLLER = 1,
    USB_SWITCH_CONTROLLED = 2,
    USB_SWITCH_QUERY = 3,
    USB_SWITCH_STATUS_SIZE = 4,
};

void board_init(void);
void board_set_usb_switch(uint8_t mode);
void board_read_usb_switch(uint8_t status[USB_SWITCH_STATUS_SIZE]);
void board_set_pixel(const uint8_t grb[3]);

#endif