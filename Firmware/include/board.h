#ifndef KVM_BOARD_H
#define KVM_BOARD_H

#include <stdbool.h>
#include <stdint.h>

#define BOARD_TICKS_PER_MS 60000U

enum {
    USB_SWITCH_DISCONNECTED = 0,
    USB_SWITCH_CONTROLLER = 1,
    USB_SWITCH_CONTROLLED = 2,
    USB_SWITCH_QUERY = 3,
};

void board_init(void);
uint32_t board_ticks(void);
bool board_try_set_pixel(const uint8_t grb[3]);

void board_per_usb_set_mst_pwr(bool on);
void board_per_usb_set_slv_pwr(bool on);
void board_per_usb_set_data_sel(bool slave);
void board_per_usb_set_data_oe(bool enable);
bool board_per_usb_slv_vbus_raw(void);

#endif
