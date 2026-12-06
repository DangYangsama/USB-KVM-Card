#ifndef KVM_USB_DESCRIPTORS_H
#define KVM_USB_DESCRIPTORS_H

#include <stdbool.h>
#include <stdint.h>

enum { USB_EP0_PACKET_SIZE = 64 };

/* Interface numbers of the controlled (USB2) composite device. */
enum {
    USB_IF_KEYBOARD = 0,
    /* Relative mouse in Dual/BootOnly, absolute in AbsOnly. */
    USB_IF_MOUSE = 1,
    USB_IF_ABS_MOUSE = 2,
    USB_MAX_INTERFACES = 3,
};

enum {
    USB_TOPOLOGY_DUAL = 0,
    USB_TOPOLOGY_BOOT_ONLY = 1,
    USB_TOPOLOGY_ABS_ONLY = 2,
    USB_TOPOLOGY_COUNT = 3,
};

enum {
    USB_MOUSE_FLAG_STRICT_3BYTE = 1 << 0,
    USB_MOUSE_FLAG_PERSIST = 1 << 1,
};

typedef struct {
    const uint8_t *bytes;
    uint16_t length;
} UsbDescriptor;

void usb_descriptors_set_topology(uint8_t topology);
uint8_t usb_descriptors_topology(void);
uint8_t usb_descriptors_interface_count(bool controlled);

UsbDescriptor usb_descriptor(bool controlled, uint16_t value, uint16_t index);

#endif
