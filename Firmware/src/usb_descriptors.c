/* Descriptors based on Jancgk's firmware, modified from WCH CH583 source.
 * Copyright (c) 2021 Nanjing Qinheng Microelectronics Co., Ltd.
 * This software and its binary are used for microcontrollers manufactured by WCH.
 */
#include "CH58x_common.h"
#include "usb_descriptors.h"

static const uint8_t controller_device[] = {
    0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, USB_EP0_PACKET_SIZE,
    0x3d, 0x41, 0x07, 0x21, 0x01, 0x01, 0x01, 0x02, 0x00, 0x01,
};

/* bcdDevice changes with the topology so Windows re-reads the interface layout. */
#define CONTROLLED_DEVICE(bcd) \
    0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, USB_EP0_PACKET_SIZE, \
    0x3d, 0x41, 0x08, 0x21, (bcd) & 0xff, (bcd) >> 8, 0x01, 0x02, 0x00, 0x01

static const uint8_t controlled_device_dual[] = {
    CONTROLLED_DEVICE(0x0200),
};
static const uint8_t controlled_device_boot[] = {
    CONTROLLED_DEVICE(0x0201),
};
static const uint8_t controlled_device_abs[] = {
    CONTROLLED_DEVICE(0x0202),
};

static const uint8_t controller_report[] = {
    0x06, 0x00, 0xff, 0x09, 0x01, 0xa1, 0x01,
    0x09, 0x02, 0x15, 0x00, 0x26, 0x00, 0xff, 0x75, 0x08, 0x95, 0x0a, 0x81, 0x06,
    0x09, 0x02, 0x15, 0x00, 0x26, 0x00, 0xff, 0x75, 0x08, 0x95, 0x0a, 0x91, 0x06,
    0xc0,
};

static const uint8_t keyboard_report[] = {
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07,
    0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08,
    0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x03, 0x75, 0x01,
    0x05, 0x08, 0x19, 0x01, 0x29, 0x03, 0x91, 0x02, 0x95, 0x05, 0x75, 0x01,
    0x91, 0x01, 0x95, 0x06, 0x75, 0x08, 0x26, 0xff, 0x00, 0x05, 0x07, 0x19,
    0x00, 0x29, 0x91, 0x81, 0x00, 0xc0,
};

/* 0x34: Boot/Report compatible [buttons, dx, dy, wheel], no report id. */
static const uint8_t rel_mouse_report[] = {
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00,
    /* Byte 0: five buttons and three padding bits. */
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01,
    0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x75, 0x03, 0x95, 0x01, 0x81, 0x03,
    /* Bytes 1..3: relative X, Y and wheel. */
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38,
    0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06,
    0xc0, 0xc0,
};

/* 72 bytes (0x48): the report-only absolute pointer interface, unchanged behaviour. */
static const uint8_t abs_mouse_report[] = {
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00,
    /* Five buttons and three padding bits. */
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01,
    0x95, 0x05, 0x75, 0x01, 0x81, 0x02, 0x75, 0x03, 0x95, 0x01, 0x81, 0x03,
    /* Absolute X and Y, each 16-bit. */
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x00, 0x26, 0xff, 0x7f,
    0x35, 0x00, 0x46, 0xff, 0x7f, 0x75, 0x10, 0x95, 0x02, 0x81, 0x02,
    /* Relative wheel. */
    0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x35, 0x81, 0x45, 0x7f,
    0x75, 0x08, 0x95, 0x01, 0x81, 0x06, 0xc0, 0xc0,
};

#define REPORT_LENGTH(report) (sizeof(report) & 0xff), (sizeof(report) >> 8)

static const uint8_t controller_config[] = {
    0x09, 0x02, 0x29, 0x00, 0x01, 0x01, 0x04, 0xa0, 0x64,
    0x09, 0x04, 0x00, 0x00, 0x02, 0x03, 0x00, 0x00, 0x05,
    0x09, 0x21, 0x00, 0x01, 0x00, 0x01, 0x22, REPORT_LENGTH(controller_report),
    0x07, 0x05, 0x81, 0x03, 0x40, 0x00, 0x01,
    0x07, 0x05, 0x01, 0x03, 0x40, 0x00, 0x01,
};

#define CONFIG_HEADER(type, total, interfaces) \
    0x09, (type), (total) & 0xff, (total) >> 8, (interfaces), 0x01, 0x00, 0xe0, 0x19

#define INTERFACE(number, subclass, protocol) \
    0x09, 0x04, (number), 0x00, 0x01, 0x03, (subclass), (protocol), 0x00

#define HID_DESCRIPTOR(report) \
    0x09, 0x21, 0x11, 0x01, 0x00, 0x01, 0x22, REPORT_LENGTH(report)

#define ENDPOINT_IN(address, size, interval) \
    0x07, 0x05, (address), 0x03, (size), 0x00, (interval)

#define KEYBOARD_INTERFACE \
    INTERFACE(USB_IF_KEYBOARD, 0x01, 0x01), \
    HID_DESCRIPTOR(keyboard_report), \
    ENDPOINT_IN(0x81, 8, 10)

/* Other Speed Configuration differs only in the descriptor type byte. */
#define CONTROLLED_CONFIG_DUAL(type) \
    CONFIG_HEADER(type, 0x54, 3), \
    KEYBOARD_INTERFACE, \
    INTERFACE(USB_IF_MOUSE, 0x01, 0x02), \
    HID_DESCRIPTOR(rel_mouse_report), \
    ENDPOINT_IN(0x82, 4, 1), \
    INTERFACE(USB_IF_ABS_MOUSE, 0x00, 0x00), \
    HID_DESCRIPTOR(abs_mouse_report), \
    ENDPOINT_IN(0x83, 6, 1)

#define CONTROLLED_CONFIG_BOOT(type) \
    CONFIG_HEADER(type, 0x3b, 2), \
    KEYBOARD_INTERFACE, \
    INTERFACE(USB_IF_MOUSE, 0x01, 0x02), \
    HID_DESCRIPTOR(rel_mouse_report), \
    ENDPOINT_IN(0x82, 4, 1)

#define CONTROLLED_CONFIG_ABS(type) \
    CONFIG_HEADER(type, 0x3b, 2), \
    KEYBOARD_INTERFACE, \
    INTERFACE(USB_IF_MOUSE, 0x00, 0x00), \
    HID_DESCRIPTOR(abs_mouse_report), \
    ENDPOINT_IN(0x83, 6, 1)

enum {
    DEVICE_QUALIFIER_TYPE = 0x06,
    OTHER_SPEED_CONFIG_TYPE = 0x07,
    HID_DESCRIPTOR_SIZE = 9,
    FIRST_HID_OFFSET = 9 + 9,
    SECOND_HID_OFFSET = FIRST_HID_OFFSET + HID_DESCRIPTOR_SIZE + 7 + 9,
    THIRD_HID_OFFSET = SECOND_HID_OFFSET + HID_DESCRIPTOR_SIZE + 7 + 9,
};

static const uint8_t controlled_config_dual[] = {CONTROLLED_CONFIG_DUAL(USB_DESCR_TYP_CONFIG)};
static const uint8_t controlled_other_dual[] = {CONTROLLED_CONFIG_DUAL(OTHER_SPEED_CONFIG_TYPE)};
static const uint8_t controlled_config_boot[] = {CONTROLLED_CONFIG_BOOT(USB_DESCR_TYP_CONFIG)};
static const uint8_t controlled_other_boot[] = {CONTROLLED_CONFIG_BOOT(OTHER_SPEED_CONFIG_TYPE)};
static const uint8_t controlled_config_abs[] = {CONTROLLED_CONFIG_ABS(USB_DESCR_TYP_CONFIG)};
static const uint8_t controlled_other_abs[] = {CONTROLLED_CONFIG_ABS(OTHER_SPEED_CONFIG_TYPE)};
static const uint8_t controlled_qualifier[] = {
    0x0a, 0x06, 0x00, 0x02, 0xff, 0x00, 0xff, USB_EP0_PACKET_SIZE, 0x01, 0x00,
};

static const uint8_t language[] = {0x04, 0x03, 0x09, 0x04};
static const uint8_t manufacturer[] = {
    0x30, 0x03, 'M', 0, 'o', 0, 'y', 0, 'u', 0, ' ', 0, 'a', 0, 't', 0, ' ', 0,
    'w', 0, 'o', 0, 'r', 0, 'k', 0, ' ', 0, 'T', 0, 'e', 0, 'c', 0, 'h', 0,
    'n', 0, 'o', 0, 'l', 0, 'o', 0, 'g', 0, 'y', 0,
};
static const uint8_t controller_product[] = {
    0x1a, 0x03, 'U', 0, 'S', 0, 'B', 0, ' ', 0, 'K', 0, 'V', 0, 'M', 0,
    ' ', 0, 'C', 0, 'a', 0, 'r', 0, 'd', 0,
};
static const uint8_t controlled_product[] = {
    0x1e, 0x03, 'K', 0, 'V', 0, 'M', 0, ' ', 0, 'C', 0, 'o', 0, 'n', 0,
    't', 0, 'r', 0, 'o', 0, 'l', 0, 'l', 0, 'e', 0, 'd', 0,
};

_Static_assert(sizeof(controller_product) == 0x1a, "controller product string length");
_Static_assert(sizeof(controller_config) == 0x29, "controller config length");
_Static_assert(sizeof(controlled_config_dual) == 0x54, "controlled dual config length");
_Static_assert(sizeof(controlled_config_boot) == 0x3b, "controlled boot-only config length");
_Static_assert(sizeof(controlled_config_abs) == 0x3b, "controlled abs-only config length");
_Static_assert(sizeof(controller_report) == 0x22, "controller report descriptor length");
_Static_assert(sizeof(keyboard_report) == 0x3e, "controlled keyboard descriptor length");
_Static_assert(sizeof(rel_mouse_report) == 0x34, "controlled relative mouse descriptor length");
_Static_assert(sizeof(abs_mouse_report) == 0x48, "controlled absolute mouse descriptor length");
_Static_assert(THIRD_HID_OFFSET + HID_DESCRIPTOR_SIZE + 7 == 0x54, "controlled HID offsets");

/* Written by the main loop before the controlled port re-enumerates and read from its ISR. */
static volatile uint8_t controlled_topology = USB_TOPOLOGY_DUAL;

void usb_descriptors_set_topology(uint8_t topology)
{
    controlled_topology = topology < USB_TOPOLOGY_COUNT ? topology : USB_TOPOLOGY_DUAL;
}

uint8_t usb_descriptors_topology(void)
{
    return controlled_topology;
}

uint8_t usb_descriptors_interface_count(bool controlled)
{
    if (!controlled) {
        return 1;
    }
    return controlled_topology == USB_TOPOLOGY_DUAL ? 3 : 2;
}

#define DESCRIPTOR(array) ((UsbDescriptor){(array), sizeof(array)})

static UsbDescriptor controlled_config_descriptor(bool other_speed)
{
    switch (controlled_topology) {
    case USB_TOPOLOGY_BOOT_ONLY:
        return other_speed ? DESCRIPTOR(controlled_other_boot) : DESCRIPTOR(controlled_config_boot);
    case USB_TOPOLOGY_ABS_ONLY:
        return other_speed ? DESCRIPTOR(controlled_other_abs) : DESCRIPTOR(controlled_config_abs);
    default:
        return other_speed ? DESCRIPTOR(controlled_other_dual) : DESCRIPTOR(controlled_config_dual);
    }
}

static const uint8_t *controlled_config_bytes(bool other_speed)
{
    return controlled_config_descriptor(other_speed).bytes;
}

static const uint8_t *controlled_device_descriptor(void)
{
    switch (controlled_topology) {
    case USB_TOPOLOGY_BOOT_ONLY: return controlled_device_boot;
    case USB_TOPOLOGY_ABS_ONLY: return controlled_device_abs;
    default: return controlled_device_dual;
    }
}

UsbDescriptor usb_descriptor(bool controlled, uint16_t value, uint16_t index)
{
    const uint8_t interface = (uint8_t)index;

    switch (value >> 8) {
    case USB_DESCR_TYP_DEVICE:
        if (!controlled) {
            return DESCRIPTOR(controller_device);
        }
        return (UsbDescriptor){controlled_device_descriptor(), 18};
    case USB_DESCR_TYP_CONFIG:
        return controlled ? controlled_config_descriptor(false) : DESCRIPTOR(controller_config);
    case USB_DESCR_TYP_HID:
        if (interface == 0) {
            const uint8_t *config =
                controlled ? controlled_config_bytes(false) : controller_config;
            return (UsbDescriptor){config + FIRST_HID_OFFSET, HID_DESCRIPTOR_SIZE};
        }
        if (controlled && interface < usb_descriptors_interface_count(true)) {
            const uint16_t hid_offset =
                interface == USB_IF_MOUSE ? SECOND_HID_OFFSET : THIRD_HID_OFFSET;
            return (UsbDescriptor){controlled_config_bytes(false) + hid_offset,
                                   HID_DESCRIPTOR_SIZE};
        }
        break;
    case USB_DESCR_TYP_REPORT:
        if (interface == 0) {
            return controlled ? DESCRIPTOR(keyboard_report) : DESCRIPTOR(controller_report);
        }
        if (controlled && interface == USB_IF_MOUSE) {
            return controlled_topology == USB_TOPOLOGY_ABS_ONLY ? DESCRIPTOR(abs_mouse_report)
                                                                : DESCRIPTOR(rel_mouse_report);
        }
        if (controlled && interface == USB_IF_ABS_MOUSE &&
            controlled_topology == USB_TOPOLOGY_DUAL) {
            return DESCRIPTOR(abs_mouse_report);
        }
        break;
    case USB_DESCR_TYP_STRING:
        switch ((uint8_t)value) {
        case 0: return DESCRIPTOR(language);
        case 1: return DESCRIPTOR(manufacturer);
        case 2: return controlled ? DESCRIPTOR(controlled_product) : DESCRIPTOR(controller_product);
        }
        break;
    case DEVICE_QUALIFIER_TYPE:
        if (controlled) {
            return DESCRIPTOR(controlled_qualifier);
        }
        break;
    case OTHER_SPEED_CONFIG_TYPE:
        if (controlled) {
            return controlled_config_descriptor(true);
        }
        break;
    }
    return (UsbDescriptor){0};
}
