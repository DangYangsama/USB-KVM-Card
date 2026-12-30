/* Based on Jancgk's firmware, modified from WCH CH583 source.
 * Copyright (c) 2021 Nanjing Qinheng Microelectronics Co., Ltd.
 * This software and its binary are used for microcontrollers manufactured by WCH.
 */
#include "CH58x_common.h"
#include "board.h"
#include "usb_descriptors.h"
#include "usb_device.h"

enum {
    EP_CONTROL = 0,
    EP_COMMAND = 1,
    EP_KEYBOARD = 1,
    EP_MOUSE_REL = 2,
    EP_MOUSE = 3,
    EP_LAST_RESET = 3,
    EP_SHARED = 4,
    EP_PACKET_SIZE = USB_EP0_PACKET_SIZE,
    EP0_IDLE = UEP_R_RES_ACK | UEP_T_RES_NAK,
    EP0_SETUP_TOGGLES = RB_UEP_R_TOG | RB_UEP_T_TOG,
    DEF_USB_GET_REPORT = 0x01,
    HID_PROTOCOL_BOOT = 0,
    HID_PROTOCOL_REPORT = 1,
    MAX_REPORT_SIZE = 8,
    CONFIG_FLASH_ADDR = 0x0000,
    CONFIG_FLASH_PAGE = 256,
    CONFIG_MAGIC = 0x4B,
};

typedef struct {
    uint8_t control[3 * EP_PACKET_SIZE]; /* EP0 + EP4 OUT + EP4 IN */
    uint8_t data[3][2 * EP_PACKET_SIZE]; /* EP1–EP3 OUT + IN */
} UsbDma;

_Static_assert(sizeof(USB_SETUP_REQ) == 8, "USB SETUP packet layout");
_Static_assert(sizeof(UsbDma) == 9 * EP_PACKET_SIZE, "USB DMA layout");

typedef struct {
    const uint8_t *descriptor;
    uint16_t remaining;
    uint8_t request;
    uint8_t configuration;
    uint8_t remote_wakeup;
    /* Per-interface HID state: keyboard plus two pointers. */
    uint8_t idle[USB_MAX_INTERFACES];
    uint8_t protocol[USB_MAX_INTERFACES];
    uint8_t last_report[USB_MAX_INTERFACES][MAX_REPORT_SIZE];
} UsbControl;

typedef struct {
    volatile uint8_t *control;
    volatile uint8_t *tx_length;
} UsbEndpoint;

#ifndef KVM_USB_CONTROLLER_PORT
#if KVM_BOARD_REV == 2
#define KVM_USB_CONTROLLER_PORT 2
#else
#define KVM_USB_CONTROLLER_PORT 1
#endif
#endif

#if KVM_USB_CONTROLLER_PORT != 1 && KVM_USB_CONTROLLER_PORT != 2
#error "KVM_USB_CONTROLLER_PORT must be 1 (USB1=controller, USB2=controlled) or 2 (USB2=controller, USB1=controlled)"
#endif

typedef struct {
    volatile uint8_t *ctrl;
    volatile uint8_t *dev_ctrl;
    volatile uint8_t *int_en;
    volatile uint8_t *flags;
    volatile uint8_t *status;
    volatile uint8_t *misc;
    volatile uint8_t *address;
    volatile uint8_t *rx_length;
    uint16_t dp_pu_mask;
    IRQn_Type irq;
    void (*device_init)(void);
    UsbDma *dma;
    UsbControl *setup;
    UsbEndpoint ep[EP_SHARED + 1];
    bool controlled;
} UsbPort;

static UsbDma usb1_dma __attribute__((aligned(4)));
static UsbDma usb2_dma __attribute__((aligned(4)));
static UsbControl usb1_setup;
static UsbControl usb2_setup;

/* Staged by CMD_MOUSE_CFG from the controller USB ISR. */
static volatile bool topology_pending;
static volatile bool mouse_protocol_dirty;
static volatile uint8_t requested_topology = USB_TOPOLOGY_DUAL;
static volatile uint8_t requested_flags;
static uint8_t mouse_flags;
static bool reconnect_wait;
static uint32_t disconnect_tick;
static volatile bool reenumerating;

typedef struct __attribute__((aligned(4))) {
    uint8_t magic;
    uint8_t topology;
    uint8_t flags;
    uint8_t checksum;
} StoredConfig;

#define ENDPOINT(prefix, n) {&R8_##prefix##n##_CTRL, &R8_##prefix##n##_T_LEN}

static const UsbPort usb1 = {
    .ctrl = &R8_USB_CTRL, .dev_ctrl = &R8_UDEV_CTRL, .int_en = &R8_USB_INT_EN,
    .flags = &R8_USB_INT_FG, .status = &R8_USB_INT_ST, .misc = &R8_USB_MIS_ST,
    .address = &R8_USB_DEV_AD, .rx_length = &R8_USB_RX_LEN,
    .dp_pu_mask = RB_PIN_USB_DP_PU, .irq = USB_IRQn, .device_init = USB_DeviceInit,
    .dma = &usb1_dma, .setup = &usb1_setup,
    .ep = {ENDPOINT(UEP, 0), ENDPOINT(UEP, 1), ENDPOINT(UEP, 2), ENDPOINT(UEP, 3), ENDPOINT(UEP, 4)},
    .controlled = (KVM_USB_CONTROLLER_PORT == 2),
};

static const UsbPort usb2 = {
    .ctrl = &R8_USB2_CTRL, .dev_ctrl = &R8_U2DEV_CTRL, .int_en = &R8_USB2_INT_EN,
    .flags = &R8_USB2_INT_FG, .status = &R8_USB2_INT_ST, .misc = &R8_USB2_MIS_ST,
    .address = &R8_USB2_DEV_AD, .rx_length = &R8_USB2_RX_LEN,
    .dp_pu_mask = RB_PIN_USB2_DP_PU, .irq = USB2_IRQn, .device_init = USB2_DeviceInit,
    .dma = &usb2_dma, .setup = &usb2_setup,
    .ep = {ENDPOINT(U2EP, 0), ENDPOINT(U2EP, 1), ENDPOINT(U2EP, 2), ENDPOINT(U2EP, 3), ENDPOINT(U2EP, 4)},
    .controlled = (KVM_USB_CONTROLLER_PORT == 1),
};

#if KVM_USB_CONTROLLER_PORT == 1
static const UsbPort *const controller_port = &usb1;
static const UsbPort *const controlled_port = &usb2;
#else
static const UsbPort *const controller_port = &usb2;
static const UsbPort *const controlled_port = &usb1;
#endif

static uint8_t *out_buffer(const UsbPort *port, uint8_t endpoint)
{
    return endpoint == EP_SHARED ? port->dma->control + EP_PACKET_SIZE
                                 : port->dma->data[endpoint - 1];
}

static void arm_input(const UsbEndpoint *ep, uint8_t length)
{
    *ep->tx_length = length;
    *ep->control = (*ep->control & ~MASK_UEP_T_RES) | UEP_T_RES_ACK;
}

static void send_input(const UsbPort *port, uint8_t endpoint, const uint8_t *data, uint8_t length)
{
    memcpy(out_buffer(port, endpoint) + EP_PACKET_SIZE, data, length);
    arm_input(&port->ep[endpoint], length);
}

static void cache_report(UsbControl *state, uint8_t interface, const uint8_t *data, uint8_t length)
{
    if (interface >= USB_MAX_INTERFACES || length > MAX_REPORT_SIZE) {
        return;
    }
    memset(state->last_report[interface], 0, MAX_REPORT_SIZE);
    memcpy(state->last_report[interface], data, length);
}

static void reset_control(UsbControl *state)
{
    state->descriptor = NULL;
    state->remaining = 0;
    state->request = 0;
    state->configuration = 0;
    state->remote_wakeup = 0;
    for (uint8_t interface = 0; interface < USB_MAX_INTERFACES; ++interface) {
        state->idle[interface] = 0;
        state->protocol[interface] = HID_PROTOCOL_REPORT;
        memset(state->last_report[interface], 0, MAX_REPORT_SIZE);
    }
}

/* HID 1.11 §7.2.6: an interface starts in Report protocol after reset/config. */
static void reset_protocols(UsbControl *state)
{
    for (uint8_t interface = 0; interface < USB_MAX_INTERFACES; ++interface) {
        state->protocol[interface] = HID_PROTOCOL_REPORT;
        memset(state->last_report[interface], 0, MAX_REPORT_SIZE);
    }
}

static uint8_t controlled_interface_count(void)
{
    return usb_descriptors_interface_count(true);
}

/* Primary mouse: relative in Dual/BootOnly, absolute in AbsOnly. */
static uint8_t mouse_interface(void)
{
    return USB_IF_MOUSE;
}

static bool is_boot_interface(uint8_t interface)
{
    if (interface >= controlled_interface_count()) {
        return false;
    }
    if (interface == USB_IF_KEYBOARD) {
        return true;
    }
    return interface == USB_IF_MOUSE &&
           usb_descriptors_topology() != USB_TOPOLOGY_ABS_ONLY;
}

static uint8_t interface_report_length(uint8_t interface)
{
    if (interface >= controlled_interface_count()) {
        return 0;
    }
    if (interface == USB_IF_KEYBOARD) {
        return KVM_KEYBOARD_REPORT_SIZE;
    }
    if (interface == USB_IF_MOUSE) {
        return usb_descriptors_topology() == USB_TOPOLOGY_ABS_ONLY
                   ? KVM_MOUSE_REPORT_SIZE
                   : KVM_MOUSE_REL_REPORT_SIZE;
    }
    return KVM_MOUSE_REPORT_SIZE;
}

bool kvm_usb_reply_ready(void)
{
    return controller_port->setup->configuration != 0 &&
           (*controller_port->ep[EP_COMMAND].control & MASK_UEP_T_RES) == UEP_T_RES_NAK;
}

void kvm_usb_send_reply(const uint8_t report[KVM_COMMAND_REPORT_SIZE])
{
    send_input(controller_port, EP_COMMAND, report, KVM_COMMAND_REPORT_SIZE);
}

void kvm_usb_send_keyboard(const uint8_t report[KVM_KEYBOARD_REPORT_SIZE])
{
    send_input(controlled_port, EP_KEYBOARD, report, KVM_KEYBOARD_REPORT_SIZE);
    cache_report(controlled_port->setup, USB_IF_KEYBOARD, report, KVM_KEYBOARD_REPORT_SIZE);
}

void kvm_usb_send_mouse(const uint8_t report[KVM_MOUSE_REPORT_SIZE])
{
    if (usb_descriptors_topology() == USB_TOPOLOGY_BOOT_ONLY) {
        return;
    }
    send_input(controlled_port, EP_MOUSE, report, KVM_MOUSE_REPORT_SIZE);
    cache_report(controlled_port->setup,
                 usb_descriptors_topology() == USB_TOPOLOGY_ABS_ONLY ? USB_IF_MOUSE : USB_IF_ABS_MOUSE,
                 report, KVM_MOUSE_REPORT_SIZE);
}

void kvm_usb_send_mouse_relative(const uint8_t report[KVM_MOUSE_REL_REPORT_SIZE])
{
    if (usb_descriptors_topology() == USB_TOPOLOGY_ABS_ONLY) {
        return;
    }
    uint8_t length = KVM_MOUSE_REL_REPORT_SIZE;
    /* Strict 3-byte report for legacy BIOSes in Boot protocol. */
    if (controlled_port->setup->protocol[mouse_interface()] == HID_PROTOCOL_BOOT &&
        (mouse_flags & USB_MOUSE_FLAG_STRICT_3BYTE) != 0) {
        length = 3;
    }
    send_input(controlled_port, EP_MOUSE_REL, report, length);
    cache_report(controlled_port->setup, USB_IF_MOUSE, report, length);
}

uint8_t kvm_usb_mouse_protocol(void)
{
    if (usb_descriptors_topology() == USB_TOPOLOGY_ABS_ONLY) {
        return HID_PROTOCOL_REPORT;
    }
    return controlled_port->setup->protocol[mouse_interface()];
}

KvmUsbState kvm_usb_state(void)
{
    if (controlled_port->setup->configuration == 0) {
        return KVM_USB_UNCONFIGURED;
    }
    if ((*controlled_port->misc & RB_UMS_SUSPEND) != 0) {
        return KVM_USB_SUSPENDED;
    }
    return kvm_usb_mouse_protocol() == HID_PROTOCOL_BOOT ? KVM_USB_BOOT : KVM_USB_REPORT;
}

bool kvm_usb_reenumerating(void)
{
    return reenumerating;
}

static uint8_t active_topology(void)
{
    return topology_pending ? requested_topology : usb_descriptors_topology();
}

static uint8_t active_flags(void)
{
    return (topology_pending ? requested_flags : mouse_flags) & USB_MOUSE_FLAG_STRICT_3BYTE;
}

void kvm_usb_get_status(uint8_t *topology, uint8_t *flags, uint8_t *mouse_protocol,
                        uint8_t *keyboard_protocol, bool *configured)
{
    *topology = active_topology();
    *flags = active_flags();
    *mouse_protocol = kvm_usb_mouse_protocol();
    *keyboard_protocol = controlled_port->setup->protocol[USB_IF_KEYBOARD];
    *configured = controlled_port->setup->configuration != 0 && !topology_pending;
}

bool kvm_usb_take_protocol_change(void)
{
    const bool changed = mouse_protocol_dirty;
    mouse_protocol_dirty = false;
    return changed;
}

static bool stored_config_valid(const StoredConfig *stored)
{
    return stored->magic == CONFIG_MAGIC && stored->topology < USB_TOPOLOGY_COUNT &&
           stored->checksum == (uint8_t)(stored->magic ^ stored->topology ^ stored->flags);
}

static void load_mouse_config(void)
{
    StoredConfig stored;
    memset(&stored, 0, sizeof(stored));
    if (EEPROM_READ(CONFIG_FLASH_ADDR, &stored, sizeof(stored)) == 0 &&
        stored_config_valid(&stored)) {
        usb_descriptors_set_topology(stored.topology);
        mouse_flags = stored.flags & USB_MOUSE_FLAG_STRICT_3BYTE;
    }
}

static void persist_mouse_config(uint8_t topology, uint8_t flags)
{
    StoredConfig stored;
    stored.magic = CONFIG_MAGIC;
    stored.topology = topology;
    stored.flags = flags & USB_MOUSE_FLAG_STRICT_3BYTE;
    stored.checksum = (uint8_t)(stored.magic ^ stored.topology ^ stored.flags);
    EEPROM_ERASE(CONFIG_FLASH_ADDR, CONFIG_FLASH_PAGE);
    EEPROM_WRITE(CONFIG_FLASH_ADDR, &stored, sizeof(stored));
}

void kvm_usb_configure(uint8_t topology, uint8_t flags)
{
    if (topology >= USB_TOPOLOGY_COUNT) {
        return;
    }
    /* Staged here; `kvm_usb_poll` applies it in the main loop. */
    requested_topology = topology;
    requested_flags = flags;
    topology_pending = true;
}

static void port_disconnect(const UsbPort *port)
{
    *port->int_en = 0;
    *port->ctrl &= ~RB_UC_DEV_PU_EN;
    *port->dev_ctrl = RB_UD_PD_DIS;
    R16_PIN_ANALOG_IE &= ~port->dp_pu_mask;
    *port->flags = 0xFF;
}

void kvm_usb_poll(void)
{
    if (reconnect_wait) {
        if ((uint32_t)(board_ticks() - disconnect_tick) < 150U * BOARD_TICKS_PER_MS) {
            return;
        }
        PFIC_DisableIRQ(controlled_port->irq);
        controlled_port->device_init();
        reset_control(controlled_port->setup);
        PFIC_EnableIRQ(controlled_port->irq);
        reconnect_wait = false;
        mouse_protocol_dirty = true;
        return;
    }
    if (!topology_pending) {
        return;
    }
    uint32_t irq_state;
    SYS_DisableAllIrq(&irq_state);
    const uint8_t topology = requested_topology;
    const uint8_t flags = requested_flags;
    topology_pending = false;
    SYS_RecoverIrq(irq_state);

    if ((flags & USB_MOUSE_FLAG_PERSIST) != 0) {
        persist_mouse_config(topology, flags);
    }
    mouse_flags = flags & USB_MOUSE_FLAG_STRICT_3BYTE;
    if (topology == usb_descriptors_topology()) {
        /* Same layout: the request only changed the strict report option. */
        return;
    }

    /* Swap descriptors before the target re-enumerates; the controller port stays connected. */
    PFIC_DisableIRQ(controlled_port->irq);
    usb_descriptors_set_topology(topology);
    port_disconnect(controlled_port);
    reset_control(controlled_port->setup);
    disconnect_tick = board_ticks();
    reconnect_wait = true;
    reenumerating = true;
    PFIC_EnableIRQ(controlled_port->irq);
    mouse_protocol_dirty = true;
}

static uint8_t packet_length(uint16_t remaining)
{
    return remaining > USB_EP0_PACKET_SIZE ? USB_EP0_PACKET_SIZE : remaining;
}

static void limit_response(UsbControl *state, uint16_t max_length)
{
    if (state->remaining > max_length) {
        state->remaining = max_length;
    }
}

static void copy_descriptor_packet(const UsbPort *port, uint8_t length)
{
    if (length != 0 && port->setup->descriptor != NULL) {
        memcpy(port->dma->control, port->setup->descriptor, length);
        port->setup->descriptor += length;
    }
}

static bool hid_setup(const UsbPort *port, const USB_SETUP_REQ *request)
{
    UsbControl *state = port->setup;
    uint8_t *buffer = port->dma->control;
    uint8_t interface = (uint8_t)request->wIndex;
    uint8_t interfaces = port->controlled ? controlled_interface_count() : 1;

    /* A stale wIndex (older descriptors, a buggy host) must STALL, not corrupt state. */
    if (interface >= interfaces) {
        return false;
    }

    switch (request->bRequest) {
    case DEF_USB_SET_IDLE:
        /* The original code read USB1's EP0 byte here; wValue's high byte is the duration. */
        state->idle[interface] = (uint8_t)(request->wValue >> 8);
        return true;
    case DEF_USB_SET_REPORT:
        return true;
    case DEF_USB_SET_PROTOCOL: {
        if (request->wValue > HID_PROTOCOL_REPORT || !port->controlled ||
            !is_boot_interface(interface)) {
            return false;
        }
        const uint8_t previous = state->protocol[interface];
        state->protocol[interface] = (uint8_t)request->wValue;
        if (interface == mouse_interface() && previous != (uint8_t)request->wValue) {
            mouse_protocol_dirty = true;
        }
        return true;
    }
    case DEF_USB_GET_IDLE:
        buffer[0] = state->idle[interface];
        limit_response(state, 1);
        return true;
    case DEF_USB_GET_PROTOCOL:
        if (!port->controlled || !is_boot_interface(interface)) {
            return false;
        }
        buffer[0] = state->protocol[interface];
        limit_response(state, 1);
        return true;
    case DEF_USB_GET_REPORT: {
        /* Appendix G makes Get_Report mandatory for boot devices; return the last sent report. */
        if (!port->controlled || (request->wValue >> 8) != 0x01) {
            return false;
        }
        uint8_t length = interface_report_length(interface);
        if (length == 0) {
            return false;
        }
        memcpy(buffer, state->last_report[interface], length);
        limit_response(state, length);
        return true;
    }
    default:
        return false;
    }
}

static volatile uint8_t *feature_endpoint(const UsbPort *port, uint16_t address)
{
    const uint16_t number = address & ~0x80;
    const uint8_t last = port->controlled ? EP_LAST_RESET : EP_COMMAND;

    return (number >= 1 && number <= last) ? port->ep[number].control : NULL;
}

static bool change_feature(const UsbPort *port, const USB_SETUP_REQ *request, bool enable)
{
    switch (request->bRequestType & USB_REQ_RECIP_MASK) {
    case USB_REQ_RECIP_ENDP: {
        const uint16_t address = enable ? request->wIndex : (uint8_t)request->wIndex;
        volatile uint8_t *control = feature_endpoint(port, address);
        if (control == NULL) {
            return false;
        }
        if (address & 0x80) {
            *control = (*control & ~(RB_UEP_T_TOG | MASK_UEP_T_RES)) |
                       (enable ? UEP_T_RES_STALL : UEP_T_RES_NAK);
        } else {
            *control = (*control & ~(RB_UEP_R_TOG | MASK_UEP_R_RES)) |
                       (enable ? UEP_R_RES_STALL : UEP_R_RES_ACK);
        }
        return true;
    }
    case USB_REQ_RECIP_DEVICE:
        if (request->wValue == 1) {
            port->setup->remote_wakeup = enable;
        }
        return true;
    default:
        return false;
    }
}

static void get_status(const UsbPort *port, const USB_SETUP_REQ *request)
{
    uint8_t *buffer = port->dma->control;

    switch (request->bRequestType & USB_REQ_RECIP_MASK) {
    case USB_REQ_RECIP_ENDP: {
        volatile uint8_t *control = feature_endpoint(port, request->wIndex);
        buffer[0] = 0;
        if (control != NULL) {
            if (request->wIndex & 0x80) {
                buffer[0] = (*control & (RB_UEP_T_TOG | MASK_UEP_T_RES)) == UEP_T_RES_STALL;
            } else {
                buffer[0] = (*control & (RB_UEP_R_TOG | MASK_UEP_R_RES)) == UEP_R_RES_STALL;
            }
        }
        break;
    }
    case USB_REQ_RECIP_DEVICE:
        buffer[0] = port->setup->remote_wakeup ? 2 : 0;
        break;
    }
    buffer[1] = 0;
    limit_response(port->setup, 2);
}

static bool standard_setup(const UsbPort *port, const USB_SETUP_REQ *request)
{
    UsbControl *state = port->setup;
    uint8_t *buffer = port->dma->control;

    switch (request->bRequest) {
    case USB_GET_DESCRIPTOR: {
        UsbDescriptor descriptor = usb_descriptor(port->controlled, request->wValue, request->wIndex);
        if (descriptor.bytes == NULL) {
            return false;
        }
        state->descriptor = descriptor.bytes;
        limit_response(state, descriptor.length);
        copy_descriptor_packet(port, packet_length(state->remaining));
        return true;
    }
    case USB_SET_ADDRESS:
        state->remaining = (uint8_t)request->wValue;
        return true;
    case USB_GET_CONFIGURATION:
        buffer[0] = state->configuration;
        limit_response(state, 1);
        return true;
    case USB_SET_CONFIGURATION: {
        const uint8_t previous = state->protocol[mouse_interface()];
        state->configuration = (uint8_t)request->wValue;
        if (port->controlled) {
            reset_protocols(state);
            if (state->configuration != 0) {
                reenumerating = false;
            }
            if (previous != HID_PROTOCOL_REPORT) {
                mouse_protocol_dirty = true;
            }
        }
        return true;
    }
    case USB_CLEAR_FEATURE:
    case USB_SET_FEATURE:
        return change_feature(port, request, request->bRequest == USB_SET_FEATURE);
    case USB_GET_INTERFACE:
        buffer[0] = 0;
        limit_response(state, 1);
        return true;
    case USB_SET_INTERFACE:
        return true;
    case USB_GET_STATUS:
        get_status(port, request);
        return true;
    default:
        return false;
    }
}

static void handle_setup(const UsbPort *port)
{
    const UsbEndpoint *ep0 = &port->ep[EP_CONTROL];
    UsbControl *state = port->setup;
    USB_SETUP_REQ request;

    *ep0->control = EP0_SETUP_TOGGLES | EP0_IDLE;
    memcpy(&request, port->dma->control, sizeof(request));
    state->remaining = request.wLength;
    state->request = request.bRequest;

    bool supported = true;
    switch (request.bRequestType & USB_REQ_TYP_MASK) {
    case USB_REQ_TYP_STANDARD:
        supported = standard_setup(port, &request);
        break;
    case USB_REQ_TYP_CLASS:
        supported = hid_setup(port, &request);
        break;
    default: /* Vendor and reserved requests were acknowledged without action. */
        break;
    }

    if (!supported) {
        *ep0->control = EP0_SETUP_TOGGLES | UEP_R_RES_STALL | UEP_T_RES_STALL;
        if (!port->controlled) {
            printf("Ready_Stall = %d\n", 1);
        }
        return;
    }

    uint8_t length = 0;
    if (request.bRequestType & USB_REQ_TYP_IN) {
        length = packet_length(state->remaining);
        state->remaining -= length;
    }
    *ep0->tx_length = length;
    *ep0->control = EP0_SETUP_TOGGLES | UEP_R_RES_ACK | UEP_T_RES_ACK;
}

static void handle_control_in(const UsbPort *port)
{
    const UsbEndpoint *ep0 = &port->ep[EP_CONTROL];
    UsbControl *state = port->setup;

    switch (state->request) {
    case USB_GET_DESCRIPTOR: {
        uint8_t length = packet_length(state->remaining);
        copy_descriptor_packet(port, length);
        state->remaining -= length;
        *ep0->tx_length = length;
        *ep0->control ^= RB_UEP_T_TOG;
        break;
    }
    case USB_SET_ADDRESS:
        *port->address = (*port->address & RB_UDA_GP_BIT) | state->remaining;
        *ep0->control = EP0_IDLE;
        break;
    case USB_SET_FEATURE:
        break;
    default:
        *ep0->tx_length = 0;
        *ep0->control = EP0_IDLE;
        if (!port->controlled) {
            printf("Ready_STATUS = %d\n", 1);
        }
        break;
    }
}

static void handle_data_out(const UsbPort *port, uint8_t endpoint)
{
    if (!(*port->status & RB_UIS_TOG_OK)) {
        return;
    }

    const UsbEndpoint *ep = &port->ep[endpoint];
    uint8_t *out = out_buffer(port, endpoint);
    *ep->control ^= RB_UEP_R_TOG;
    uint8_t length = *port->rx_length;
    if (!port->controlled) {
        /* The existing protocol snapshots the first ten bytes regardless of RX_LEN. */
        uint8_t command[KVM_COMMAND_REPORT_SIZE];
        memcpy(command, out, sizeof(command));
        kvm_handle_command(command);
        return;
    }

    /* Legacy controlled-port loopback for OUT endpoints not advertised by its descriptors. */
    uint8_t *in = out + EP_PACKET_SIZE;
    for (uint8_t i = 0; i < length; ++i) {
        in[i] = ~out[i];
    }
    arm_input(ep, length);
}

static void handle_token(const UsbPort *port, uint8_t token, uint8_t endpoint)
{
    if (endpoint == EP_CONTROL) {
        if (token == UIS_TOKEN_IN) {
            handle_control_in(port);
        } else if (token == UIS_TOKEN_OUT) {
            (void)*port->rx_length;
            if (port->controlled && port->setup->request == DEF_USB_SET_REPORT) {
                kvm_set_keyboard_leds(port->dma->control[0]);
            }
        }
        return;
    }

    if (endpoint > (port->controlled ? EP_SHARED : EP_COMMAND)) {
        return;
    }
    if (token == UIS_TOKEN_OUT) {
        handle_data_out(port, endpoint);
    } else if (token == UIS_TOKEN_IN) {
        volatile uint8_t *control = port->ep[endpoint].control;
        *control ^= RB_UEP_T_TOG;
        *control = (*control & ~MASK_UEP_T_RES) | UEP_T_RES_NAK;
        if (!port->controlled) {
            printf("Ready_IN_EP1 = %d\n", 1);
        }
    }
}

static void handle_interrupt(const UsbPort *port)
{
    uint8_t flags = *port->flags;

    if (flags & RB_UIF_TRANSFER) {
        if ((*port->status & MASK_UIS_TOKEN) != MASK_UIS_TOKEN) {
            uint8_t status = *port->status;
            handle_token(port, status & MASK_UIS_TOKEN, status & MASK_UIS_ENDP);
            *port->flags = RB_UIF_TRANSFER;
        }
        if (*port->status & RB_UIS_SETUP_ACT) {
            handle_setup(port);
            *port->flags = RB_UIF_TRANSFER;
        }
    } else if (flags & RB_UIF_BUS_RST) {
        const uint8_t previous_protocol = port->setup->protocol[mouse_interface()];
        *port->address = 0;
        for (uint8_t i = 0; i <= EP_LAST_RESET; ++i) {
            *port->ep[i].control = EP0_IDLE;
        }
        reset_control(port->setup);
        if (port->controlled && previous_protocol != HID_PROTOCOL_REPORT) {
            mouse_protocol_dirty = true;
        }
        *port->flags = RB_UIF_BUS_RST;
    } else if (flags & RB_UIF_SUSPEND) {
        const bool suspended = (*port->misc & RB_UMS_SUSPEND) != 0;
        if (!port->controlled) {
            if (suspended) {
                printf("Ready_Sleep = %d\n", 0);
            } else {
                printf("Ready_WeakUp = %d\n", 1);
            }
        }
        *port->flags = RB_UIF_SUSPEND;
    } else {
        *port->flags = flags;
    }
}

void kvm_usb_init(void)
{
    load_mouse_config();
    reset_control(&usb1_setup);
    reset_control(&usb2_setup);

    pEP0_RAM_Addr = usb1_dma.control;
    pEP1_RAM_Addr = usb1_dma.data[0];
    pEP2_RAM_Addr = usb1_dma.data[1];
    pEP3_RAM_Addr = usb1_dma.data[2];
    pU2EP0_RAM_Addr = usb2_dma.control;
    pU2EP1_RAM_Addr = usb2_dma.data[0];
    pU2EP2_RAM_Addr = usb2_dma.data[1];
    pU2EP3_RAM_Addr = usb2_dma.data[2];

    USB_DeviceInit();
    USB2_DeviceInit();
    PFIC_EnableIRQ(USB_IRQn);
    PFIC_EnableIRQ(USB2_IRQn);
}

__INTERRUPT
__HIGH_CODE
void USB_IRQHandler(void)
{
    handle_interrupt(&usb1);
}

__INTERRUPT
__HIGH_CODE
void USB2_IRQHandler(void)
{
    handle_interrupt(&usb2);
}
