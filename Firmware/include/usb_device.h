#ifndef KVM_USB_DEVICE_H
#define KVM_USB_DEVICE_H

#include "kvm.h"

void kvm_usb_init(void);
void kvm_usb_send_reply(const uint8_t report[KVM_COMMAND_REPORT_SIZE]);
void kvm_usb_send_keyboard(const uint8_t report[KVM_KEYBOARD_REPORT_SIZE]);
void kvm_usb_send_mouse(const uint8_t report[KVM_MOUSE_REPORT_SIZE]);

#endif