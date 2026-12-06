#ifndef KVM_USB_DESCRIPTORS_H
#define KVM_USB_DESCRIPTORS_H

#include <stdbool.h>
#include <stdint.h>

enum { USB_EP0_PACKET_SIZE = 64 };

typedef struct {
    const uint8_t *bytes;
    uint16_t length;
} UsbDescriptor;

UsbDescriptor usb_descriptor(bool controlled, uint16_t value, uint16_t index);

#endif