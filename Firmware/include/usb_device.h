#ifndef KVM_USB_DEVICE_H
#define KVM_USB_DEVICE_H

#include <stdbool.h>

#include "kvm.h"

typedef enum {
    KVM_USB_UNCONFIGURED,
    KVM_USB_SUSPENDED,
    KVM_USB_BOOT,
    KVM_USB_REPORT,
} KvmUsbState;

void kvm_usb_init(void);
bool kvm_usb_reply_ready(void);
void kvm_usb_send_reply(const uint8_t report[KVM_COMMAND_REPORT_SIZE]);
void kvm_usb_send_keyboard(const uint8_t report[KVM_KEYBOARD_REPORT_SIZE]);
void kvm_usb_send_mouse(const uint8_t report[KVM_MOUSE_REPORT_SIZE]);
void kvm_usb_send_mouse_relative(const uint8_t report[KVM_MOUSE_REL_REPORT_SIZE]);

uint8_t kvm_usb_mouse_protocol(void);

void kvm_usb_configure(uint8_t topology, uint8_t flags);
void kvm_usb_poll(void);

void kvm_usb_get_status(uint8_t *topology, uint8_t *flags, uint8_t *mouse_protocol,
                        uint8_t *keyboard_protocol, bool *configured);
bool kvm_usb_take_protocol_change(void);
KvmUsbState kvm_usb_state(void);
bool kvm_usb_reenumerating(void);

#endif
