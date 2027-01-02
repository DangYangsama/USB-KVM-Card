#ifndef KVM_USB_SWITCH_H
#define KVM_USB_SWITCH_H

#include <stdbool.h>
#include <stdint.h>

#include "kvm.h"

/* Hardware revision reported in CMD_USB_SWITCH status byte 6 (HW Rev 2). */
#define USB_SWITCH_HW_REV 2U

typedef enum {
    USB_SWITCH_PHASE_IDLE = 0,
    USB_SWITCH_PHASE_BOOT_WAIT = 1,
    USB_SWITCH_PHASE_DATA_OFF_T1 = 2,
    USB_SWITCH_PHASE_POWER_OFF_T2 = 3,
    USB_SWITCH_PHASE_RESERVED_ORING = 4,
    USB_SWITCH_PHASE_POWER_ON_T3 = 5,
    USB_SWITCH_PHASE_RESERVED_HOT_HOLD = 6,
    USB_SWITCH_PHASE_COOLDOWN_T4 = 7,
} UsbSwitchPhase;

typedef enum {
    USB_SWITCH_ERR_OK = 0,
    USB_SWITCH_ERR_NO_SLAVE_VBUS = 1,
    USB_SWITCH_ERR_BUSY = 2,
    USB_SWITCH_ERR_SLV_VBUS_LOST = 3,
    USB_SWITCH_ERR_INVALID_ARG = 4,
} UsbSwitchError;

enum {
    USB_SWITCH_FLAG_MST_PWR = 1U << 0,
    USB_SWITCH_FLAG_SLV_PWR = 1U << 1,
    USB_SWITCH_FLAG_SLV_VBUS = 1U << 2,
    USB_SWITCH_FLAG_BUSY = 1U << 3,
    USB_SWITCH_FLAG_COOLDOWN = 1U << 4,
    USB_SWITCH_FLAG_HOT_SWAP = 1U << 5,      /* v2 reserved, 0 in v1 */
    USB_SWITCH_FLAG_AUTO_FALLBACK = 1U << 6, /* v2 reserved, 0 in v1 */
};

void usb_switch_init(void);
/* ISR-safe staging calls: never perform GPIO or delays. */
void usb_switch_request(uint8_t mode);
void usb_switch_request_query(void);
/* Main-loop non-blocking FSM and PB4 debounce monitor. */
void usb_switch_poll(void);
/* Atomically consume a pending status/push reply into out_report. */
bool usb_switch_take_reply(uint8_t out_report[KVM_COMMAND_REPORT_SIZE]);

#endif
